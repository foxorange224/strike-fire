pub mod snapshot;

use self::snapshot::{SnapshotBuffer, SnapshotSample};
use sf_common::consts::{INPUT_HISTORY, PROTOCOL_VERSION};
use sf_common::protocol::{ClientMsg, ServerMsg};
use sf_common::seq::is_newer;
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Fragmento de voz recibido: `(jugador, secuencia, PCM)`.
type VoiceFrame = (u32, u32, Vec<u8>);

/// Solo se aceptan datagramas del servidor al que se pidió conectar. Sin esto
/// cualquier equipo de la LAN podría inyectar snapshots, chat o un apagado.
fn is_expected_server(from: SocketAddr, server: SocketAddr) -> bool {
    from == server
}

/// Identidad de esta instancia del cliente. El puerto UDP puede reutilizarse
/// tras reiniciar el proceso; el servidor usa este valor para reiniciar la
/// secuencia de inputs sin confundirla con la sesión anterior.
fn new_session_id(socket: &UdpSocket) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    let port = socket
        .local_addr()
        .map(|addr| u64::from(addr.port()))
        .unwrap_or(0);
    let id = nanos ^ pid.rotate_left(32) ^ port.rotate_left(17) ^ nanos.rotate_left(29);
    if id == 0 { 1 } else { id }
}

/// Descarta del historial los inputs ya confirmados y devuelve el RTT del más
/// reciente. La cola está ordenada por envío y solo crece cuando `send_input`
/// avanza la secuencia.
fn take_acked_rtt(
    history: &mut VecDeque<(u32, Instant)>,
    acked: u32,
    now: Instant,
) -> Option<Duration> {
    let mut rtt = None;
    while let Some(&(seq, sent)) = history.front() {
        if seq == acked || is_newer(acked, seq) {
            rtt = Some(now.saturating_duration_since(sent));
            history.pop_front();
        } else {
            break;
        }
    }
    rtt
}

/// Media exponencial para que un pico de RTT no haga oscilar el ping de TAB.
fn smooth_rtt(current: f32, sample: f32) -> f32 {
    if current <= 0.0 {
        sample
    } else {
        current * 0.75 + sample * 0.25
    }
}

pub struct NetClient {
    pub socket: UdpSocket,
    pub server: SocketAddr,
    pub latest: Arc<Mutex<Option<sf_common::protocol::Snapshot>>>,
    /// Ventana de snapshots para interpolar a 30 Hz.
    snapshots: Arc<Mutex<SnapshotBuffer>>,
    /// Inputs enviados y todavía no confirmados, para medir el RTT por ack.
    input_history: Arc<Mutex<VecDeque<(u32, Instant)>>>,
    next_input_seq: AtomicU32,
    pub id: Arc<Mutex<Option<u32>>>,
    /// Nombre definitivo asignado por el servidor; puede llevar sufijo si el
    /// elegido ya estaba en uso.
    welcome_name: Arc<Mutex<Option<String>>>,
    /// Revisión del mundo que anunció el último `Welcome`. 0 significa mapa
    /// base: en ese caso el servidor no enviará `WorldState` y la etapa
    /// «Cargando mapa…» de la unión no tiene nada que esperar.
    welcome_world_revision: Arc<Mutex<u32>>,
    /// Eventos no periódicos (impactos, granadas, entradas/salidas). Los
    /// snapshots van aparte porque solo interesa el último; estos se conservan.
    events: Arc<Mutex<Vec<ServerMsg>>>,
    /// Voz entrante en su propia cola: a 50 paquetes/s llenaría la cola de
    /// eventos y desplazaría avisos importantes. Se guardan los últimos
    /// fragmentos y se descarta lo viejo si el hilo de audio va por detrás.
    voice: Arc<Mutex<Vec<VoiceFrame>>>,
    ping_ms: Arc<AtomicU32>,
    /// Sube con cada Welcome. Permite al cliente detectar un reinicio del
    /// servidor aunque vuelva a asignarle el mismo id.
    generation: Arc<AtomicU32>,
    /// Hellos enviados desde el último Welcome. Alimenta el aviso
    /// «Reconectando... (Intento N)».
    attempts: Arc<AtomicU32>,
    /// `true` tras el primer Welcome. Distingue la conexión inicial de una
    /// reconexión tras perder el servidor.
    was_connected: Arc<AtomicBool>,
    /// Al soltar el cliente se detiene el hilo de red; si no, seguiría
    /// enviando Hello/Ping y mantendría viva la sesión del servidor.
    stop: Arc<AtomicBool>,
    /// Motivo de rechazo del servidor (aforo completo...). El cliente deja de
    /// insistir y el menú lo muestra.
    reject: Arc<Mutex<Option<String>>>,
    /// Momento de creación; permite distinguir "conectando" de "sin conexión".
    started: Instant,
}

impl NetClient {
    pub fn connect(server: SocketAddr, player_name: &str) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        let latest = Arc::new(Mutex::new(None));
        let snapshots = Arc::new(Mutex::new(SnapshotBuffer::new()));
        let input_history = Arc::new(Mutex::new(VecDeque::new()));
        let session_id = new_session_id(&socket);
        let id = Arc::new(Mutex::new(None));
        let welcome_name = Arc::new(Mutex::new(None));
        let welcome_world_revision = Arc::new(Mutex::new(0u32));
        let events = Arc::new(Mutex::new(Vec::new()));
        let voice = Arc::new(Mutex::new(Vec::new()));
        let ping_ms = Arc::new(AtomicU32::new(0));
        let generation = Arc::new(AtomicU32::new(0));
        let attempts = Arc::new(AtomicU32::new(0));
        let was_connected = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let reject = Arc::new(Mutex::new(None));
        let started = Instant::now();
        let sock = socket.try_clone()?;
        let latest2 = latest.clone();
        let snapshots2 = snapshots.clone();
        let input_history2 = input_history.clone();
        let id2 = id.clone();
        let welcome_name2 = welcome_name.clone();
        let welcome_world_revision2 = welcome_world_revision.clone();
        let events2 = events.clone();
        let voice2 = voice.clone();
        let ping_ms2 = ping_ms.clone();
        let generation2 = generation.clone();
        let attempts2 = attempts.clone();
        let was_connected2 = was_connected.clone();
        let stop2 = stop.clone();
        let reject2 = reject.clone();
        let hello_name = sf_common::nickname::sanitize_nickname(player_name, "Jugador");
        std::thread::spawn(move || {
            // El Hello se repite hasta recibir Welcome: un datagrama UDP puede
            // perderse y antes el cliente se quedaba sin sesión para siempre.
            let hello = ClientMsg::Hello {
                name: hello_name,
                version: PROTOCOL_VERSION,
                session: session_id,
            };
            let hello_bytes = postcard::to_allocvec(&hello).unwrap_or_default();
            let start = started;
            let mut last_hello = start - Duration::from_secs(1);
            let mut last_ping = start;
            let mut last_snapshot = start;
            let mut last_snapshot_seq: u32 = 0;
            let mut rtt_ema_ms: f32 = 0.0;
            let mut welcomed = false;
            let mut last_welcome_tick: u64 = 0;
            let mut last_welcome_at: Option<Instant> = None;
            let mut buf = [0u8; 65535];
            while !stop2.load(Ordering::Relaxed) {
                if reject2.lock().map(|r| r.is_some()).unwrap_or(false) {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                // Si el servidor deja de mandar estado (reinicio, sesión
                // expirada), se olvida el id y vuelve el Hello periódico.
                let has_welcome = id2.lock().map(|id| id.is_some()).unwrap_or(false);
                if has_welcome
                    && last_snapshot.elapsed() >= Duration::from_secs(3)
                    && let Ok(mut id) = id2.lock()
                {
                    *id = None;
                }
                if last_hello.elapsed() >= Duration::from_secs(1)
                    && id2.lock().map(|id| id.is_none()).unwrap_or(false)
                {
                    let _ = sock.send_to(&hello_bytes, server);
                    attempts2.fetch_add(1, Ordering::Relaxed);
                    last_hello = Instant::now();
                }
                // Keepalive: mantiene viva la sesión del servidor aunque el
                // jugador esté en pausa o en un menú (donde no se envía input).
                if last_ping.elapsed() >= Duration::from_secs(2) {
                    let ping = ClientMsg::Ping {
                        t: start.elapsed().as_millis() as u64,
                    };
                    if let Ok(bytes) = postcard::to_allocvec(&ping) {
                        let _ = sock.send_to(&bytes, server);
                    }
                    last_ping = Instant::now();
                }
                match sock.recv_from(&mut buf) {
                    Ok((n, from)) => {
                        if !is_expected_server(from, server) {
                            continue;
                        }
                        if let Ok(msg) = postcard::from_bytes::<ServerMsg>(&buf[..n]) {
                            match &msg {
                                ServerMsg::Welcome {
                                    id: wid,
                                    name,
                                    tick: welcome_tick,
                                    world_revision,
                                } => {
                                    // La revisión se publica antes que el id:
                                    // quien ve `id()` ya debe poder saber si
                                    // el servidor mandará `WorldState`.
                                    if let Ok(mut revision) = welcome_world_revision2.lock() {
                                        *revision = *world_revision;
                                    }
                                    if let Ok(mut assigned) = welcome_name2.lock() {
                                        *assigned = Some(name.clone());
                                    }
                                    if let Ok(mut id) = id2.lock() {
                                        *id = Some(*wid);
                                    }
                                    // Un Hello repetido (Welcome perdido) no
                                    // debe reiniciar la interpolación ni la
                                    // secuencia de inputs. Solo se considera
                                    // sesión nueva el primer Welcome, uno con
                                    // el tick hacia atrás (servidor reiniciado)
                                    // o una reconexión tras un silencio largo.
                                    let restarted = !welcomed
                                        || *welcome_tick < last_welcome_tick
                                        || last_welcome_at.is_some_and(|at| {
                                            at.elapsed() >= Duration::from_secs(3)
                                        });
                                    welcomed = true;
                                    last_welcome_tick = *welcome_tick;
                                    last_welcome_at = Some(Instant::now());
                                    if restarted {
                                        last_snapshot_seq = 0;
                                        if let Ok(mut buffer) = snapshots2.lock() {
                                            buffer.reset();
                                        }
                                        if let Ok(mut history) = input_history2.lock() {
                                            history.clear();
                                        }
                                        // El último snapshot puede ser del
                                        // servidor anterior; no debe usarse
                                        // para alinear al jugador en la
                                        // sesión nueva.
                                        if let Ok(mut latest) = latest2.lock() {
                                            *latest = None;
                                        }
                                        rtt_ema_ms = 0.0;
                                        generation2.fetch_add(1, Ordering::Relaxed);
                                    }
                                    attempts2.store(0, Ordering::Relaxed);
                                    was_connected2.store(true, Ordering::Relaxed);
                                }
                                ServerMsg::Snapshot(s) => {
                                    // Los snapshots son estado, no eventos: se
                                    // guarda el último y se descarta el resto.
                                    // La secuencia (no el tick) decide qué es
                                    // nuevo, con wrap de u32.
                                    if is_newer(s.seq, last_snapshot_seq) {
                                        last_snapshot_seq = s.seq;
                                        let now = Instant::now();
                                        if let Ok(mut buffer) = snapshots2.lock() {
                                            buffer.push(s.clone(), start.elapsed().as_secs_f64());
                                        }
                                        if let Ok(mut history) = input_history2.lock()
                                            && let Some(rtt) =
                                                take_acked_rtt(&mut history, s.acked_input, now)
                                        {
                                            rtt_ema_ms =
                                                smooth_rtt(rtt_ema_ms, rtt.as_secs_f32() * 1000.0);
                                            ping_ms2.store(
                                                rtt_ema_ms.round().clamp(0.0, 999.0) as u32,
                                                Ordering::Relaxed,
                                            );
                                        }
                                        if let Ok(mut latest) = latest2.lock() {
                                            *latest = Some(s.clone());
                                        }
                                        last_snapshot = now;
                                    }
                                }
                                ServerMsg::Pong { t } => {
                                    let now = start.elapsed().as_millis() as u64;
                                    let rtt = now.saturating_sub(*t).min(u32::MAX as u64);
                                    rtt_ema_ms = smooth_rtt(rtt_ema_ms, rtt as f32);
                                    ping_ms2.store(
                                        rtt_ema_ms.round().clamp(0.0, 999.0) as u32,
                                        Ordering::Relaxed,
                                    );
                                    // El servidor no puede medir el RTT por sí
                                    // solo con UDP; se lo devolvemos para que lo
                                    // reparta en el snapshot y TAB lo muestre.
                                    let report = ClientMsg::ReportPing {
                                        ping_ms: rtt.min(999) as u16,
                                    };
                                    if let Ok(bytes) = postcard::to_allocvec(&report) {
                                        let _ = sock.send_to(&bytes, server);
                                    }
                                }
                                ServerMsg::Reject { reason } => {
                                    if let Ok(mut reject) = reject2.lock() {
                                        *reject = Some(reason.clone());
                                    }
                                    if let Ok(mut id) = id2.lock() {
                                        *id = None;
                                    }
                                }
                                ServerMsg::Voice { from, seq, data } => {
                                    if let Ok(mut q) = voice2.lock() {
                                        if q.len() >= 12 {
                                            q.remove(0);
                                        }
                                        q.push((*from, *seq, data.clone()));
                                    }
                                }
                                other => {
                                    // Impactos y granadas: se conservan todos
                                    // (con un tope defensivo) para que el
                                    // renderer vea lo que hizo el resto.
                                    if let Ok(mut q) = events2.lock() {
                                        if q.len() >= 256 {
                                            q.remove(0);
                                        }
                                        q.push(other.clone());
                                    }
                                }
                            }
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        });
        Ok(Self {
            socket,
            server,
            latest,
            snapshots,
            input_history,
            next_input_seq: AtomicU32::new(0),
            id,
            welcome_name,
            welcome_world_revision,
            events,
            voice,
            ping_ms,
            generation,
            attempts,
            was_connected,
            stop,
            reject,
            started,
        })
    }

    /// Motivo de rechazo, consumiéndolo una sola vez.
    pub fn take_reject(&self) -> Option<String> {
        self.reject.lock().ok().and_then(|mut r| r.take())
    }

    /// Tiempo desde que se creó la conexión. El menú lo usa para no mostrar
    /// "sin conexión" durante el primer intento de Hello.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Envía una intención de movimiento con el siguiente número de secuencia.
    /// El llamador debe invocarlo como máximo una vez por tick de simulación.
    pub fn send_input(&self, cmd: &sf_common::physics::input::InputCommand) {
        let seq = self
            .next_input_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let msg = ClientMsg::Input { seq, command: *cmd };
        if let Ok(b) = postcard::to_allocvec(&msg)
            && self.socket.send_to(&b, self.server).is_ok()
            && let Ok(mut history) = self.input_history.lock()
        {
            if history.len() >= INPUT_HISTORY {
                history.pop_front();
            }
            history.push_back((seq, Instant::now()));
        }
    }

    /// Pide al servidor el mundo completo tras detectar un hueco de revisión.
    pub fn request_world(&self, known_revision: u32) {
        let msg = ClientMsg::RequestWorld { known_revision };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    /// Estado remoto interpolado en el instante de render actual.
    pub fn sample_snapshot(&self) -> Option<SnapshotSample> {
        self.snapshots
            .lock()
            .ok()
            .and_then(|buffer| buffer.sample(self.started.elapsed().as_secs_f64()))
    }

    pub fn send_melee(&self, origin: glam::Vec3, dir: glam::Vec3) {
        let msg = ClientMsg::MeleeAttack { origin, dir };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    pub fn send_grenade(&self, origin: glam::Vec3, dir: glam::Vec3) {
        let msg = ClientMsg::ThrowGrenade { origin, dir };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    pub fn send_respawn(&self) {
        if let Ok(b) = postcard::to_allocvec(&ClientMsg::Respawn) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    pub fn send_kill(&self) {
        if let Ok(b) = postcard::to_allocvec(&ClientMsg::Kill) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    /// Envía un mensaje de chat. El servidor lo vuelve a sanear y decide si es
    /// texto normal o un comando autoritativo.
    pub fn send_chat(&self, text: &str) {
        let Some(text) = sf_common::chat::sanitize_chat(text) else {
            return;
        };
        let msg = ClientMsg::Chat { text };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    /// Pide al servidor reiniciar o apagarse. Solo el host lo aceptará.
    pub fn send_server_command(&self, action: sf_common::chat::ServerAction) {
        let msg = ClientMsg::ServerCommand { action };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    /// Fragmento de voz ya empaquetado (PCM 16 kHz mono).
    pub fn send_voice(&self, seq: u32, data: &[u8]) {
        if data.is_empty() || data.len() > sf_common::voice::MAX_VOICE_BYTES {
            return;
        }
        let msg = ClientMsg::Voice {
            seq,
            data: data.to_vec(),
        };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    /// Vacía la cola de voz entrante: `(from, seq, pcm)`.
    pub fn drain_voice(&self) -> Vec<VoiceFrame> {
        self.voice
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub fn latest_snapshot(&self) -> Option<sf_common::protocol::Snapshot> {
        self.latest
            .lock()
            .ok()
            .and_then(|snapshot| snapshot.clone())
    }

    pub fn id(&self) -> Option<u32> {
        self.id.lock().ok().and_then(|id| *id)
    }

    /// Nombre que asignó el servidor (saneado y sin duplicados).
    pub fn welcome_name(&self) -> Option<String> {
        self.welcome_name.lock().ok().and_then(|n| n.clone())
    }

    /// Revisión del mundo que anunció el último `Welcome`. 0 (o todavía sin
    /// `Welcome`) significa mapa base: el servidor no enviará `WorldState`.
    pub fn welcome_world_revision(&self) -> u32 {
        self.welcome_world_revision
            .lock()
            .ok()
            .map(|rev| *rev)
            .unwrap_or(0)
    }

    /// Vacía la cola de eventos no periódicos. El render llama a esto una vez
    /// por frame.
    pub fn drain_events(&self) -> Vec<ServerMsg> {
        self.events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    /// Último RTT medido con el keepalive, en milisegundos (0 = sin dato).
    pub fn ping_ms(&self) -> u32 {
        self.ping_ms.load(Ordering::Relaxed)
    }

    /// Número de Welcome recibidos en esta conexión.
    pub fn generation(&self) -> u32 {
        self.generation.load(Ordering::Relaxed)
    }

    /// Hellos enviados desde el último Welcome.
    pub fn attempts(&self) -> u32 {
        self.attempts.load(Ordering::Relaxed)
    }

    /// Si esta conexión llegó a recibir un Welcome alguna vez.
    pub fn was_connected(&self) -> bool {
        self.was_connected.load(Ordering::Relaxed)
    }

    /// Envía la desconexión limpia al servidor y detiene el hilo de red.
    pub fn disconnect(&self) {
        if let Ok(bytes) = postcard::to_allocvec(&ClientMsg::Disconnect) {
            let _ = self.socket.send_to(&bytes, self.server);
        }
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for NetClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

pub const DISCOVERY_PORT: u16 = 27016;

/// Servidor anunciado por la LAN. Incluye los metadatos que el servidor
/// publica en su broadcast: mapa, modo, jugadores y aforo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanServer {
    pub name: String,
    pub addr: SocketAddr,
    pub map: String,
    pub mode: String,
    pub players: u32,
    pub max_players: u32,
}

impl LanServer {
    /// Texto compacto de metadatos para la segunda línea de la lista.
    pub fn meta(&self) -> String {
        format!(
            "{}/{}  -  {}  -  {}",
            self.players, self.max_players, self.mode, self.map
        )
    }
}

/// Lee el anuncio del servidor. Formato actual (separado por tabuladores para
/// que el nombre pueda llevar espacios):
/// `STRIKEFIRE_SERVER\t2\tpuerto\tjugadores\taforo\tmodo\tmapa\tnombre`
/// También acepta el formato antiguo `STRIKEFIRE_SERVER nombre puerto`.
fn parse_announcement(text: &str, from: std::net::SocketAddr) -> Option<LanServer> {
    let text = text.trim_end_matches(['\0', '\n', '\r']);
    if let Some(rest) = text.strip_prefix("STRIKEFIRE_SERVER\t") {
        let fields: Vec<&str> = rest.split('\t').collect();
        if fields.len() >= 7 && fields[0] == "2" {
            let port = fields[1].parse::<u16>().ok()?;
            return Some(LanServer {
                name: fields[6].to_string(),
                addr: SocketAddr::new(from.ip(), port),
                map: fields[5].to_string(),
                mode: fields[4].to_string(),
                players: fields[2].parse::<u32>().unwrap_or(0),
                max_players: fields[3].parse::<u32>().unwrap_or(0),
            });
        }
    }
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() >= 3 && parts[0] == "STRIKEFIRE_SERVER" {
        let port = parts[parts.len() - 1].parse::<u16>().ok()?;
        return Some(LanServer {
            name: parts[1..parts.len() - 1].join(" "),
            addr: SocketAddr::new(from.ip(), port),
            map: "?".to_string(),
            mode: "?".to_string(),
            players: 0,
            max_players: 0,
        });
    }
    None
}

pub fn discover_lan(timeout_ms: u64) -> Vec<LanServer> {
    let mut out: Vec<LanServer> = Vec::new();
    let sock = match std::net::UdpSocket::bind(format!("0.0.0.0:{}", DISCOVERY_PORT)) {
        Ok(s) => s,
        Err(err) => {
            log::warn!("descubrimiento LAN: no se pudo enlazar {DISCOVERY_PORT}: {err}");
            return out;
        }
    };
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)));
    let mut buf = [0u8; 1024];
    let mut received = 0u32;
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(timeout_ms) {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
                received += 1;
                let text = String::from_utf8_lossy(&buf[..n]);
                if let Some(server) = parse_announcement(&text, from)
                    && !out.iter().any(|s| s.addr == server.addr)
                {
                    out.push(server);
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => {
                log::warn!("descubrimiento LAN: recv falló: {err}");
                break;
            }
        }
    }
    log::info!(
        "descubrimiento LAN: {received} datagrama(s), {} servidor(es) en {timeout_ms} ms",
        out.len()
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from() -> SocketAddr {
        "192.168.1.20:1234".parse().unwrap()
    }

    #[test]
    fn lee_el_anuncio_con_metadatos() {
        let text = "STRIKEFIRE_SERVER\t2\t27015\t3\t10\tffa\tprobe_map\tMi Servidor\n";
        let server = parse_announcement(text, from()).expect("anuncio válido");
        assert_eq!(server.name, "Mi Servidor");
        assert_eq!(server.addr, "192.168.1.20:27015".parse().unwrap());
        assert_eq!(server.players, 3);
        assert_eq!(server.max_players, 10);
        assert_eq!(server.mode, "ffa");
        assert_eq!(server.map, "probe_map");
    }

    #[test]
    fn sigue_aceptando_el_formato_antiguo() {
        let server = parse_announcement("STRIKEFIRE_SERVER Servidor Viejo 27015", from()).unwrap();
        assert_eq!(server.name, "Servidor Viejo");
        assert_eq!(server.addr, "192.168.1.20:27015".parse().unwrap());
        assert_eq!(server.map, "?");
    }

    #[test]
    fn ignora_mensajes_ajenos() {
        assert!(parse_announcement("OTRA_COSA 27015", from()).is_none());
        assert!(parse_announcement("STRIKEFIRE_SERVER\t2\tno-es-puerto", from()).is_none());
    }

    #[test]
    fn el_ack_descarta_los_inputs_confirmados_y_mide_el_rtt() {
        let base = Instant::now();
        let mut history = VecDeque::from([
            (1, base),
            (2, base + Duration::from_millis(10)),
            (3, base + Duration::from_millis(20)),
        ]);
        let now = base + Duration::from_millis(50);
        let rtt = take_acked_rtt(&mut history, 2, now).expect("ack de 2");
        assert_eq!(rtt, Duration::from_millis(40));
        assert_eq!(history.len(), 1, "solo queda el input 3");
        assert!(take_acked_rtt(&mut history, 0, now).is_none());
        assert!(take_acked_rtt(&mut history, 2, now).is_none());
    }

    #[test]
    fn el_ack_funciona_al_dar_la_vuelta_la_secuencia() {
        let base = Instant::now();
        let mut history = VecDeque::from([(u32::MAX - 1, base), (u32::MAX, base)]);
        let rtt = take_acked_rtt(&mut history, 0, base + Duration::from_millis(5));
        assert_eq!(rtt, Some(Duration::from_millis(5)));
        assert!(history.is_empty());
    }

    #[test]
    fn la_identidad_de_sesion_no_es_cero() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_ne!(new_session_id(&socket), 0);
    }

    #[test]
    fn la_media_de_rtt_suaviza_los_picos() {
        let smoothed = smooth_rtt(20.0, 100.0);
        assert!(smoothed > 20.0 && smoothed < 100.0, "{smoothed}");
        assert_eq!(smooth_rtt(0.0, 42.0), 42.0);
    }

    #[test]
    fn solo_acepta_el_socket_del_servidor() {
        let server: SocketAddr = "192.168.1.20:27015".parse().unwrap();
        assert!(is_expected_server(server, server));
        assert!(!is_expected_server(
            "192.168.1.20:27016".parse().unwrap(),
            server
        ));
        assert!(!is_expected_server(
            "192.168.1.21:27015".parse().unwrap(),
            server
        ));
    }
}
