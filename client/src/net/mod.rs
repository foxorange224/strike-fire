use sf_common::consts::PROTOCOL_VERSION;
use sf_common::protocol::{ClientMsg, ServerMsg};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Fragmento de voz recibido: `(jugador, secuencia, PCM)`.
type VoiceFrame = (u32, u32, Vec<u8>);

/// Solo se aceptan datagramas del servidor al que se pidió conectar. Sin esto
/// cualquier equipo de la LAN podría inyectar snapshots, chat o un apagado.
fn is_expected_server(from: SocketAddr, server: SocketAddr) -> bool {
    from == server
}

/// Un snapshot solo avanza el estado si su tick es estrictamente mayor. Así un
/// datagrama viejo o duplicado no puede hacer retroceder vida, posición ni
/// muerte. El Welcome reinicia el contador porque un servidor reiniciado puede
/// empezar otra vez en un tick bajo.
fn should_accept_snapshot(last_tick: u64, incoming_tick: u64) -> bool {
    incoming_tick > last_tick
}

pub struct NetClient {
    pub socket: UdpSocket,
    pub server: SocketAddr,
    pub latest: Arc<Mutex<Option<sf_common::protocol::Snapshot>>>,
    pub id: Arc<Mutex<Option<u32>>>,
    /// Nombre definitivo asignado por el servidor; puede llevar sufijo si el
    /// elegido ya estaba en uso.
    welcome_name: Arc<Mutex<Option<String>>>,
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
        let id = Arc::new(Mutex::new(None));
        let welcome_name = Arc::new(Mutex::new(None));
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
        let id2 = id.clone();
        let welcome_name2 = welcome_name.clone();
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
            };
            let hello_bytes = postcard::to_allocvec(&hello).unwrap_or_default();
            let start = Instant::now();
            let mut last_hello = start - Duration::from_secs(1);
            let mut last_ping = start;
            let mut last_snapshot = start;
            let mut last_snapshot_tick: u64 = 0;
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
                                ServerMsg::Welcome { id: wid, name, .. } => {
                                    if let Ok(mut id) = id2.lock() {
                                        *id = Some(*wid);
                                    }
                                    if let Ok(mut assigned) = welcome_name2.lock() {
                                        *assigned = Some(name.clone());
                                    }
                                    // Un servidor reiniciado vuelve a empezar en
                                    // un tick bajo; el Welcome es la señal para
                                    // aceptar de nuevo su numeración.
                                    last_snapshot_tick = 0;
                                    generation2.fetch_add(1, Ordering::Relaxed);
                                    attempts2.store(0, Ordering::Relaxed);
                                    was_connected2.store(true, Ordering::Relaxed);
                                }
                                ServerMsg::Snapshot(s) => {
                                    // Los snapshots son estado, no eventos: se
                                    // guarda el último y se descarta el resto.
                                    // Además se ignoran ticks viejos o
                                    // duplicados para que el estado no retroceda.
                                    if should_accept_snapshot(last_snapshot_tick, s.tick) {
                                        if let Ok(mut latest) = latest2.lock() {
                                            *latest = Some(s.clone());
                                        }
                                        last_snapshot_tick = s.tick;
                                        last_snapshot = Instant::now();
                                    }
                                }
                                ServerMsg::Pong { t } => {
                                    let now = start.elapsed().as_millis() as u64;
                                    let rtt = now.saturating_sub(*t).min(u32::MAX as u64);
                                    ping_ms2.store(rtt as u32, Ordering::Relaxed);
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
            id,
            welcome_name,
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

    pub fn send_input(&self, cmd: &sf_common::physics::input::InputCommand) {
        let msg = ClientMsg::Input(*cmd);
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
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
        Err(_) => return out,
    };
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)));
    let mut buf = [0u8; 1024];
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(timeout_ms) {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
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
            Err(_) => break,
        }
    }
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
    fn descarta_snapshots_viejos_o_duplicados() {
        assert!(should_accept_snapshot(10, 11));
        assert!(!should_accept_snapshot(10, 10));
        assert!(!should_accept_snapshot(10, 9));
        assert!(should_accept_snapshot(0, 1));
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
