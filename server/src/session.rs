use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use sf_common::protocol::{DeathInfo, Team};
use sf_common::seq::is_newer;

/// Sin paquetes durante este tiempo, la sesión se considera desconectada.
/// El cliente envía un `Ping` cada 2 s como keepalive.
pub const SESSION_TIMEOUT: Duration = Duration::from_secs(10);

/// Cadencia máxima de granadas aceptada por el servidor. El melee usa
/// `tuning::MELEE_COOLDOWN_SECS`, compartido con el cliente.
pub const GRENADE_COOLDOWN: Duration = Duration::from_millis(800);

/// Tiempo mínimo desde la muerte antes de aceptar un respawn manual. Evita
/// que un cliente pueda morir y reaparecer en el mismo tick.
pub const MANUAL_RESPAWN_DELAY: Duration = Duration::from_millis(500);

/// Respawn automático autoritativo. El cliente muestra una cuenta atrás de 3 s
/// y no revive por su cuenta: espera a que el servidor le devuelva vida.
pub const AUTO_RESPAWN_DELAY: Duration = Duration::from_secs(3);

/// Límites de paquetes por sesión. El cliente envía como máximo un input por
/// tick de simulación (60 Hz); el servidor acepta 120/s para cubrir el
/// catch-up sin descartar intención legítima, pero corta una inundación.
pub const INPUT_RATE_PER_SEC: f32 = 120.0;
pub const INPUT_BURST: f32 = 30.0;

/// El chat es humano: 3 mensajes/s con ráfaga de 5.
pub const CHAT_RATE_PER_SEC: f32 = 3.0;
pub const CHAT_BURST: f32 = 5.0;

/// Los Hello se repiten mientras se espera el Welcome. El límite es por IP,
/// no por sesión, para que no se puedan crear sesiones en bucle.
pub const HELLO_RATE_PER_SEC: f32 = 2.0;
pub const HELLO_BURST: f32 = 5.0;

/// Ping y ReportPing: el cliente legítimo manda uno cada 2 s. El Pong es una
/// respuesta, así que un límite generoso pero fijo evita usarlo de amplificador.
pub const AUX_RATE_PER_SEC: f32 = 10.0;
pub const AUX_BURST: f32 = 20.0;

/// Cubo de fichas simple para limitar paquetes por segundo. La ráfaga inicial
/// permite recuperar unos pocos paquetes perdidos sin penalizar al cliente.
#[derive(Clone, Debug)]
pub struct TokenBucket {
    tokens: f32,
    last: Instant,
    rate: f32,
    burst: f32,
}

impl TokenBucket {
    pub fn new(rate: f32, burst: f32) -> Self {
        let burst = burst.max(1.0);
        Self {
            tokens: burst,
            last: Instant::now(),
            rate: rate.max(0.0),
            burst,
        }
    }

    /// Consume una ficha si hay. La recarga se calcula con tiempo real y se
    /// recorta a la ráfaga para que una sesión inactiva no acumule crédito
    /// indefinidamente.
    pub fn try_consume(&mut self, now: Instant) -> bool {
        let dt = now
            .saturating_duration_since(self.last)
            .as_secs_f32()
            .clamp(0.0, 1.0);
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Último uso, para podar el mapa de límites por IP.
    pub fn last_activity(&self) -> Instant {
        self.last
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: u32,
    /// Instancia del cliente que abrió esta sesión. Cambia si el puerto UDP
    /// se reutiliza con un proceso nuevo.
    pub session: u64,
    /// Último `Input.seq` aceptado. `None` antes del primer input.
    pub input_seq: Option<u32>,
    pub name: String,
    pub last_seen: Instant,
    pub dead_since: Option<Instant>,
    /// Zona e impulso de la última muerte; viaja en el snapshot para que el
    /// cliente arranque el ragdoll en el sitio correcto. Se limpia al revivir.
    pub death_info: Option<DeathInfo>,
    pub state: sf_common::physics::PlayerState,
    pub input: sf_common::physics::input::InputCommand,
    pub last_melee: Option<Instant>,
    pub last_grenade: Option<Instant>,
    /// Latencia reportada por el cliente con `ReportPing`; 0 si aún no hay dato.
    pub ping_ms: u32,
    pub kills: u32,
    pub deaths: u32,
    /// Equipo asignado al entrar en partida. En FFA es `Team::None`.
    pub team: Team,
    /// Fichas de voz: se rellenan a 50 paquetes/s y la ráfaga inicial permite
    /// recuperar el retardo de unos pocos paquetes perdidos.
    pub voice_tokens: f32,
    pub voice_last: Instant,
    /// Límites de paquetes para que un cliente modificado no sature el bucle.
    pub input_bucket: TokenBucket,
    pub chat_bucket: TokenBucket,
    pub aux_bucket: TokenBucket,
}

/// Punto de aparición determinista y repartido alrededor del spawn del mapa.
pub fn spawn_for(world: &sf_common::world::World, id: u32) -> glam::Vec3 {
    let base = world.spawn();
    let angle = id as f32 * 2.399_963;
    let radius = 1.0 + (id % 4) as f32 * 0.35;
    glam::Vec3::new(
        base.x + angle.cos() * radius,
        base.y + 0.05,
        base.z + angle.sin() * radius,
    )
}

impl Session {
    pub fn is_dead(&self) -> bool {
        self.state.health <= 0.0
    }

    /// Registra la instancia del cliente. Devuelve `true` si cambió y por
    /// tanto hay que reiniciar la secuencia de inputs (Welcome nuevo).
    pub fn set_client_session(&mut self, session: u64) -> bool {
        if self.session == session {
            return false;
        }
        self.session = session;
        self.input_seq = None;
        true
    }

    /// `true` si el input puede aplicarse según la secuencia. No consume
    /// fichas de rate limit: los duplicados se descartan antes.
    pub fn input_is_newer(&self, seq: u32) -> bool {
        self.input_seq.is_none_or(|last| is_newer(seq, last))
    }

    /// Acepta un input secuenciado y lo sanea. Devuelve `false` si es viejo o
    /// duplicado.
    pub fn accept_input(
        &mut self,
        seq: u32,
        command: &sf_common::physics::input::InputCommand,
    ) -> bool {
        if !self.input_is_newer(seq) {
            return false;
        }
        self.input_seq = Some(seq);
        self.input = command.sanitized();
        true
    }

    /// Marca la muerte una sola vez. Si ya estaba muerto no reinicia el reloj
    /// de respawn: repetir K no debe alargar la espera ni contar otra muerte.
    /// Se comprueba `dead_since`, no la vida: varios caminos (melee, granada,
    /// caída) dejan la vida a 0 antes de llamar aquí.
    pub fn mark_dead(&mut self, info: DeathInfo) {
        if self.dead_since.is_some() {
            return;
        }
        self.state.health = 0.0;
        self.dead_since = Some(Instant::now());
        self.death_info = Some(info);
        self.deaths = self.deaths.saturating_add(1);
        // Se detiene el movimiento, pero se conserva la orientación para que
        // el ragdoll de los demás clientes nazca mirando hacia donde miraba.
        self.input = sf_common::physics::InputCommand {
            yaw: self.input.yaw,
            pitch: self.input.pitch,
            ..Default::default()
        };
    }

    pub fn respawn(&mut self, world: &sf_common::world::World) {
        self.state = sf_common::physics::PlayerState::new(spawn_for(world, self.id));
        self.dead_since = None;
        self.death_info = None;
        self.input = sf_common::physics::InputCommand::default();
    }

    /// Control de cadencia de voz. Devuelve `true` si se puede retransmitir
    /// este paquete; un cliente modificado no puede inundar el servidor.
    pub fn allow_voice(&mut self) -> bool {
        let now = Instant::now();
        let dt = now
            .duration_since(self.voice_last)
            .as_secs_f32()
            .clamp(0.0, 0.5);
        self.voice_last = now;
        self.voice_tokens = (self.voice_tokens + dt * sf_common::voice::VOICE_PACKETS_PER_SEC)
            .min(sf_common::voice::VOICE_BURST_PACKETS);
        if self.voice_tokens >= 1.0 {
            self.voice_tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

pub struct SessionTable {
    pub sessions: HashMap<SocketAddr, Session>,
    pub next_id: u32,
}

impl Default for SessionTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionTable {
    pub fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            next_id: 1,
        }
    }

    /// Devuelve `(id, es_nueva)`. El flag permite no volver a anunciar a un
    /// jugador que repite el Hello porque se perdió el Welcome.
    pub fn get_or_create(
        &mut self,
        addr: SocketAddr,
        world: &sf_common::world::World,
    ) -> (u32, bool) {
        if let Some(s) = self.sessions.get_mut(&addr) {
            s.last_seen = Instant::now();
            return (s.id, false);
        }
        let id = self.next_id;
        self.next_id += 1;
        // Reparto determinista alrededor del spawn real. Antes era
        // `id * 2` en Z: a partir del jugador 9 caía fuera del mapa.
        let st = sf_common::physics::PlayerState::new(spawn_for(world, id));
        self.sessions.insert(
            addr,
            Session {
                id,
                session: 0,
                input_seq: None,
                name: format!("p{}", id),
                last_seen: Instant::now(),
                dead_since: None,
                death_info: None,
                state: st,
                input: sf_common::physics::input::InputCommand::default(),
                last_melee: None,
                last_grenade: None,
                ping_ms: 0,
                kills: 0,
                deaths: 0,
                team: Team::None,
                voice_tokens: sf_common::voice::VOICE_BURST_PACKETS,
                voice_last: Instant::now(),
                input_bucket: TokenBucket::new(INPUT_RATE_PER_SEC, INPUT_BURST),
                chat_bucket: TokenBucket::new(CHAT_RATE_PER_SEC, CHAT_BURST),
                aux_bucket: TokenBucket::new(AUX_RATE_PER_SEC, AUX_BURST),
            },
        );
        (id, true)
    }

    /// Asocia una instancia de cliente a la sesión existente en `addr`.
    /// Devuelve `true` si era distinta y se reinició la secuencia de inputs.
    pub fn set_client_session(&mut self, addr: SocketAddr, session: u64) -> bool {
        self.sessions
            .get_mut(&addr)
            .is_some_and(|s| s.set_client_session(session))
    }

    /// Asigna equipo a una sesión nueva equilibrando los tamaños. Los
    /// jugadores que ya tienen equipo lo conservan. En empate se usa el id
    /// como desempate determinista para no meter siempre al primero en Rojo.
    pub fn assign_team(&mut self, addr: SocketAddr, teams: bool) -> Team {
        let Some((id, current)) = self.sessions.get(&addr).map(|s| (s.id, s.team)) else {
            return Team::None;
        };
        if !teams {
            if let Some(session) = self.sessions.get_mut(&addr) {
                session.team = Team::None;
            }
            return Team::None;
        }
        if current != Team::None {
            return current;
        }
        let mut red = 0usize;
        let mut blue = 0usize;
        for session in self.sessions.values().filter(|s| s.id != id) {
            match session.team {
                Team::Red => red += 1,
                Team::Blue => blue += 1,
                Team::None => {}
            }
        }
        let team = match red.cmp(&blue) {
            std::cmp::Ordering::Less => Team::Red,
            std::cmp::Ordering::Greater => Team::Blue,
            std::cmp::Ordering::Equal => Team::for_player(id, true),
        };
        if let Some(session) = self.sessions.get_mut(&addr) {
            session.team = team;
        }
        team
    }

    /// Nombre libre para una sesión nueva. Compara sin mayúsculas con todos los
    /// jugadores actuales y añade un sufijo si hace falta.
    pub fn unique_name(&self, desired: &str, own_id: u32) -> String {
        sf_common::nickname::unique_nickname(
            desired,
            self.sessions
                .values()
                .filter(|s| s.id != own_id)
                .map(|s| s.name.clone()),
        )
    }

    /// Marca actividad sin crear sesión (Input, Ping, Melee, granadas).
    pub fn touch(&mut self, addr: SocketAddr) {
        if let Some(s) = self.sessions.get_mut(&addr) {
            s.last_seen = Instant::now();
        }
    }

    /// Elimina sesiones inactivas y devuelve una copia de las borradas. El
    /// llamador necesita el id y el nombre para difundir `PlayerLeft`.
    pub fn remove_stale(&mut self) -> Vec<Session> {
        let stale: Vec<SocketAddr> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.last_seen.elapsed() > SESSION_TIMEOUT)
            .map(|(addr, _)| *addr)
            .collect();
        stale
            .into_iter()
            .filter_map(|addr| self.sessions.remove(&addr))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_cubo_permite_la_rafaga_y_recarga_con_el_tiempo() {
        let now = Instant::now();
        let mut bucket = TokenBucket::new(2.0, 2.0);

        assert!(bucket.try_consume(now));
        assert!(bucket.try_consume(now));
        assert!(!bucket.try_consume(now), "la ráfaga no debe superarse");

        bucket.last -= Duration::from_millis(500);
        assert!(bucket.try_consume(now), "medio segundo recarga una ficha");

        bucket.last -= Duration::from_secs(10);
        assert!(bucket.try_consume(now));
        assert!(bucket.try_consume(now));
        assert!(
            !bucket.try_consume(now),
            "la recarga debe quedar limitada a la ráfaga"
        );
    }

    #[test]
    fn los_equipos_se_equilibran_al_entrar_y_se_conservan() {
        let world = sf_common::world::World::test_map();
        let mut table = SessionTable::new();
        let addr = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));
        let mut teams = Vec::new();
        for port in 1..=4 {
            table.get_or_create(addr(port), &world);
            teams.push(table.assign_team(addr(port), true));
        }

        let red = teams.iter().filter(|team| **team == Team::Red).count();
        let blue = teams.iter().filter(|team| **team == Team::Blue).count();
        assert_eq!(red, 2, "reparto: {teams:?}");
        assert_eq!(blue, 2, "reparto: {teams:?}");

        // Repetir la asignación (Hello duplicado) no mueve al jugador.
        for (port, team) in (1..=4).zip(teams.iter()) {
            assert_eq!(table.assign_team(addr(port), true), *team);
        }
    }

    #[test]
    fn los_inputs_se_aceptan_solo_si_son_nuevos() {
        let world = sf_common::world::World::test_map();
        let mut table = SessionTable::new();
        let addr = SocketAddr::from(([127, 0, 0, 1], 20));
        table.get_or_create(addr, &world);
        let session = table.sessions.get_mut(&addr).unwrap();
        let mut cmd = sf_common::physics::input::InputCommand::default();

        assert!(session.accept_input(1, &cmd));
        cmd.forward = 1.0;
        assert!(session.accept_input(2, &cmd));
        cmd.forward = 0.5;
        assert!(session.accept_input(5, &cmd));
        assert!(!session.accept_input(4, &cmd), "un input viejo se descarta");
        let stale = sf_common::physics::input::InputCommand {
            forward: -1.0,
            ..Default::default()
        };
        assert!(!session.accept_input(2, &stale), "un duplicado se descarta");
        assert_eq!(
            session.input.forward, 0.5,
            "un duplicado no pisa la intención más reciente"
        );
        assert!(!session.accept_input(1, &stale));
        assert_eq!(session.input_seq, Some(5));

        // Wrap: tras el máximo, 0 es el siguiente.
        session.input_seq = Some(u32::MAX);
        assert!(session.accept_input(0, &cmd));
        assert_eq!(session.input_seq, Some(0));
    }

    #[test]
    fn una_instancia_nueva_de_cliente_reinicia_los_inputs() {
        let world = sf_common::world::World::test_map();
        let mut table = SessionTable::new();
        let addr = SocketAddr::from(([127, 0, 0, 1], 21));
        table.get_or_create(addr, &world);
        assert!(table.set_client_session(addr, 7));
        let cmd = sf_common::physics::input::InputCommand::default();
        let session = table.sessions.get_mut(&addr).unwrap();
        assert!(session.accept_input(90, &cmd));

        assert!(!table.set_client_session(addr, 7), "repetir no reinicia");
        assert_eq!(table.sessions[&addr].input_seq, Some(90));
        assert!(table.set_client_session(addr, 8));
        assert_eq!(table.sessions[&addr].input_seq, None);
        assert!(
            table.sessions.get_mut(&addr).unwrap().accept_input(1, &cmd),
            "la secuencia empieza de cero en la instancia nueva"
        );
    }

    #[test]
    fn en_ffa_no_hay_equipos() {
        let world = sf_common::world::World::test_map();
        let mut table = SessionTable::new();
        let addr = SocketAddr::from(([127, 0, 0, 1], 10));
        table.get_or_create(addr, &world);
        assert_eq!(table.assign_team(addr, false), Team::None);
        assert_eq!(table.sessions[&addr].team, Team::None);
    }
}
