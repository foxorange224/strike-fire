use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use sf_common::protocol::DeathInfo;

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

#[derive(Clone, Debug)]
pub struct Session {
    pub id: u32,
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
    /// Fichas de voz: se rellenan a 50 paquetes/s y la ráfaga inicial permite
    /// recuperar el retardo de unos pocos paquetes perdidos.
    pub voice_tokens: f32,
    pub voice_last: Instant,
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
                voice_tokens: sf_common::voice::VOICE_BURST_PACKETS,
                voice_last: Instant::now(),
            },
        );
        (id, true)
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
