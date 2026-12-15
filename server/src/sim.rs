use crate::net::{NetEvent, bind, send_bytes, send_msg};
use crate::session::{
    AUTO_RESPAWN_DELAY, GRENADE_COOLDOWN, HELLO_BURST, HELLO_RATE_PER_SEC, MANUAL_RESPAWN_DELAY,
    SessionTable, TokenBucket,
};
use glam::Vec3;
use sf_common::chat::{ChatCommand, ChatLine, ServerAction, parse_command, sanitize_chat};
use sf_common::combat::{HitZone, closest_zone, melee_damage, raycast_player};
use sf_common::consts::{
    PROTOCOL_VERSION, SNAPSHOT_EVERY_TICKS, TICK_HZ, WORLD_STATE_MAX_BYTES,
    WORLD_STATE_TARGET_BYTES,
};
use sf_common::grenade::Grenade;
use sf_common::lua::{LuaModMeta, ModAction, ModHost, ModRuntime, ModState};
use sf_common::math::look_dir;
use sf_common::nickname::sanitize_nickname;
use sf_common::physics::MovementFlags;
use sf_common::physics::input::InputCommand;
use sf_common::physics::player::resolve_player_contacts;
use sf_common::protocol::{
    ClientMsg, DeathInfo, NetBlock, NetFloor, NetHole, PlayerState as NetPlayerState, ServerMsg,
    Snapshot, Team, WorldStateChunk,
};
use sf_common::script::ScriptLog;
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::tuning::{
    MELEE_COOLDOWN_SECS, MELEE_KNOCKBACK_LIFT, MELEE_KNOCKBACK_SPEED, MELEE_RANGE,
};
use sf_common::world::{Block, Material, World};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Cómo termina el bucle principal. `Restart` hace que `main` vuelva a
/// ejecutar el mismo binario con los mismos argumentos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Shutdown,
    Restart,
}

/// Control externo del bucle del servidor.
///
/// En escritorio el servidor es un proceso aparte que se mata con `kill`, así
/// que no hace falta. En Android el cliente lo empaqueta como librería y lo
/// corre en un hilo: para apagarlo (al salir de "Crear servidor" o al cerrar
/// el juego) se levanta esta bandera y el bucle termina solo.
#[derive(Clone, Default)]
pub struct ServerControl {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Carpeta de mods a usar además de las habituales (`SF_MODS_DIR`, junto
    /// al ejecutable y el directorio de trabajo). En Android apunta a la
    /// carpeta compartida `Strike Fire/mods`.
    extra_mods_dir: Option<PathBuf>,
}

impl ServerControl {
    /// Control que nunca se detiene solo (escritorio) ni aporta mods.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pide al bucle que termine en el siguiente tick.
    pub fn request_stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// ¿Se ha pedido parar?
    pub fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Añade una carpeta de mods adicional.
    pub fn with_mods_dir(mut self, dir: PathBuf) -> Self {
        self.extra_mods_dir = Some(dir);
        self
    }
}

/// Granadas simultáneas como máximo; evita que un cliente spammee el bucle.
const MAX_GRENADES: usize = 64;

/// Tope de paquetes procesados por frame. Si se supera, el resto espera al
/// siguiente: un flood no puede impedir que avance la simulación.
const MAX_EVENTS_PER_FRAME: usize = 512;

/// Dirección de mira autoritativa del jugador. El cliente puede mentir en
/// `dir`, pero no en el yaw/pitch que el servidor ya usa para el movimiento.
fn aim_dir(input: &InputCommand) -> Vec3 {
    look_dir(input.yaw, input.pitch)
}

/// Estado mínimo de un posible objetivo de melee. Se pasa a `melee_target`
/// para poder probar la oclusión sin construir sesiones completas.
#[derive(Clone, Copy, Debug)]
struct TargetState {
    id: u32,
    feet: Vec3,
    yaw: f32,
    eye_height: f32,
}

/// Busca el primer objetivo alcanzado por el rayo, descartando los que quedan
/// detrás de una pared o del piso. Devuelve `(id, zona, distancia)`.
fn melee_target(
    world: &World,
    origin: Vec3,
    dir: Vec3,
    candidates: &[TargetState],
) -> Option<(u32, HitZone, f32)> {
    let wall = world.raycast(origin, dir, MELEE_RANGE);
    let mut best: Option<(u32, HitZone, f32)> = None;
    for target in candidates {
        let Some(hit) = raycast_player(
            target.feet,
            target.yaw,
            target.eye_height,
            origin,
            dir,
            MELEE_RANGE,
        ) else {
            continue;
        };
        if wall.is_some_and(|distance| distance <= hit.distance) {
            continue;
        }
        if best.map(|b| hit.distance < b.2).unwrap_or(true) {
            best = Some((target.id, hit.zone, hit.distance));
        }
    }
    best
}

/// Envía un mensaje a todas las sesiones serializándolo una sola vez. Antes se
/// volvía a serializar por destinatario en cada tick.
fn broadcast(socket: &UdpSocket, sessions: &SessionTable, msg: &ServerMsg) {
    let Ok(bytes) = postcard::to_allocvec(msg) else {
        return;
    };
    for addr in sessions.sessions.keys() {
        send_bytes(socket, *addr, &bytes);
    }
}

/// Difunde una línea de chat a todos los conectados.
fn broadcast_chat(socket: &UdpSocket, sessions: &SessionTable, line: ChatLine) {
    broadcast(socket, sessions, &ServerMsg::Chat { line });
}

/// Responde solo al remitente, sin difundir el error al resto.
fn send_chat(socket: &UdpSocket, addr: SocketAddr, line: ChatLine) {
    send_msg(socket, addr, &ServerMsg::Chat { line });
}

/// Busca `mods/` junto al ejecutable o en el directorio de trabajo, igual que
/// el cliente: así el servidor lanzado desde el repo encuentra los mismos mods.
/// `SF_MODS_DIR` permite apuntar a otra carpeta sin mover archivos.
fn find_mods_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SF_MODS_DIR") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
        log::warn!(
            "SF_MODS_DIR={} no es una carpeta; se busca mods/ junto al ejecutable",
            path.display()
        );
    }
    let exe_mods = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("mods")));
    let cwd_mods = std::env::current_dir().ok().map(|p| p.join("mods"));
    exe_mods.into_iter().chain(cwd_mods).find(|p| p.is_dir())
}

/// Carga los mods que declaran `server = true` con `ModHost::Server`. Un mod de
/// solo cliente se ignora en silencio; los manifiestos rotos se devuelven como
/// logs para mostrarlos en el chat de los clientes.
fn load_server_mods(extra_dir: Option<&PathBuf>) -> (Vec<ModRuntime>, Vec<ScriptLog>) {
    let mut runtimes = Vec::new();
    let mut logs = Vec::new();
    // Carpeta habitual (SF_MODS_DIR, junto al ejecutable o el cwd) más la
    // adicional que aporte el control (en Android, la compartida).
    let mut dirs: Vec<PathBuf> = find_mods_dir().into_iter().collect();
    if let Some(extra) = extra_dir
        && extra.is_dir()
        && !dirs.contains(extra)
    {
        dirs.push(extra.clone());
    }
    if dirs.is_empty() {
        return (runtimes, logs);
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for dir in &dirs {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            logs.push(ScriptLog::error(
                "mod.lua",
                format!("no se pudo leer {}", dir.display()),
            ));
            continue;
        };
        paths.extend(
            read_dir
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.is_dir() && path.join(sf_common::lua::MOD_FILE).is_file()),
        );
    }
    paths.sort();
    paths.dedup();
    for path in paths {
        let meta = match LuaModMeta::read(&path) {
            Ok(meta) => meta,
            Err(error) => {
                logs.push(ScriptLog::error(
                    path.display().to_string(),
                    format!("mod.lua inválido: {error}"),
                ));
                continue;
            }
        };
        if !meta.server {
            continue;
        }
        match ModRuntime::load(&path, ModHost::Server) {
            Ok(runtime) => {
                log::info!("mod de servidor cargado: {}", runtime.meta.name);
                runtimes.push(runtime);
            }
            Err(error) => {
                log::warn!("mod '{}' no cargado: {error}", meta.name);
                logs.push(ScriptLog::error(
                    path.join(sf_common::lua::MOD_FILE).display().to_string(),
                    error,
                ));
            }
        }
    }
    (runtimes, logs)
}

/// Construye el estado que ven los hooks de servidor para cada jugador vivo.
fn mod_state_for(session: &crate::session::Session, tick: u64, player_count: u32) -> ModState {
    ModState {
        time: tick as f64 / TICK_HZ as f64,
        dt: 1.0 / TICK_HZ as f32,
        id: session.id,
        name: session.name.clone(),
        position: session.state.position,
        velocity: session.state.velocity,
        yaw: session.input.yaw,
        pitch: session.input.pitch,
        health: session.state.health,
        on_ground: session.state.on_ground,
        walk: (session.state.horizontal_speed() / sf_common::tuning::WALK_SPEED).clamp(0.0, 1.35),
        crouch: if session.state.sneaking { 1.0 } else { 0.0 },
        slide: if session.state.sliding { 1.0 } else { 0.0 },
        player_count,
        blocks: Vec::new(),
    }
}

/// Aplica las acciones que un mod autoritativo emitió en un tick. El servidor
/// valida rangos y materiales antes de tocar el mundo o mover a nadie.
fn apply_mod_actions(
    socket: &UdpSocket,
    sessions: &mut SessionTable,
    world: &mut World,
    world_revision: &mut u32,
    mod_name: &str,
    actions: Vec<ModAction>,
    owner: u32,
) {
    for action in actions {
        match action {
            ModAction::Chat(text) => {
                broadcast_chat(
                    socket,
                    sessions,
                    ChatLine::system(format!("[{mod_name}] {text}")),
                );
            }
            ModAction::SetBlock { min, max, material } => {
                let size = max - min;
                let valid = min.is_finite()
                    && max.is_finite()
                    && size.x > 0.0
                    && size.y > 0.0
                    && size.z > 0.0
                    && size.max_element() <= 32.0
                    && min.length_squared() < 512.0 * 512.0;
                let Some(material) = Material::from_name(&material) else {
                    log::warn!("mod '{mod_name}': material de bloque desconocido");
                    continue;
                };
                if !valid || world.blocks.len() >= 4096 {
                    log::warn!("mod '{mod_name}': cambio de bloque rechazado");
                    continue;
                }
                let block = Block::new(min, max, material);
                world.blocks.push(block);
                // Una revisión por cada cambio aceptado. El evento y el
                // snapshot comparten la misma numeración.
                *world_revision = world_revision.wrapping_add(1);
                broadcast(
                    socket,
                    sessions,
                    &ServerMsg::BlockChanged {
                        revision: *world_revision,
                        min,
                        max,
                        material: material.name().to_string(),
                    },
                );
            }
            ModAction::TeleportPlayer { pos } => {
                if !pos.is_finite() || pos.y < -64.0 || pos.y > 256.0 {
                    continue;
                }
                let Some(session) = sessions.sessions.values_mut().find(|s| s.id == owner) else {
                    continue;
                };
                session.state.position = pos;
                session.state.velocity = Vec3::ZERO;
                broadcast(socket, sessions, &ServerMsg::Teleport { id: owner, pos });
            }
        }
    }
}

/// Serializa un fragmento tal como viajará dentro de `ServerMsg`.
fn chunk_wire_len(chunk: &WorldStateChunk) -> usize {
    postcard::to_allocvec(&ServerMsg::WorldState(chunk.clone()))
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

/// Reparte el mundo completo en fragmentos que quepan en un datagrama. El
/// suelo (y los primeros huecos/bloques) van en el fragmento 0; nunca se parte
/// una entrada entre dos fragmentos.
fn build_world_state_chunks(world: &World, revision: u32) -> Vec<WorldStateChunk> {
    let floor = NetFloor {
        min: world.floor.min,
        max: world.floor.max,
    };
    let holes: Vec<NetHole> = world
        .floor
        .holes
        .iter()
        .map(|hole| NetHole {
            min: hole.min,
            max: hole.max,
        })
        .collect();
    let blocks: Vec<NetBlock> = world.blocks.iter().map(NetBlock::from).collect();

    let mut chunks: Vec<WorldStateChunk> = Vec::new();
    let mut current = WorldStateChunk {
        revision,
        part: 0,
        parts: 1,
        floor: Some(floor),
        holes: Vec::new(),
        blocks: Vec::new(),
    };

    for hole in holes {
        let mut candidate = current.clone();
        candidate.holes.push(hole);
        let has_entries = !current.holes.is_empty() || !current.blocks.is_empty();
        if chunk_wire_len(&candidate) > WORLD_STATE_TARGET_BYTES && has_entries {
            chunks.push(std::mem::replace(
                &mut current,
                WorldStateChunk {
                    revision,
                    part: 0,
                    parts: 1,
                    floor: None,
                    holes: Vec::new(),
                    blocks: Vec::new(),
                },
            ));
            current.holes.push(hole);
        } else {
            current = candidate;
        }
    }

    for block in blocks {
        let mut candidate = current.clone();
        candidate.blocks.push(block.clone());
        let has_entries = !current.holes.is_empty() || !current.blocks.is_empty();
        if chunk_wire_len(&candidate) > WORLD_STATE_TARGET_BYTES && has_entries {
            chunks.push(std::mem::replace(
                &mut current,
                WorldStateChunk {
                    revision,
                    part: 0,
                    parts: 1,
                    floor: None,
                    holes: Vec::new(),
                    blocks: Vec::new(),
                },
            ));
            current.blocks.push(block);
        } else {
            current = candidate;
        }
    }
    chunks.push(current);

    let parts = chunks.len() as u16;
    for (index, chunk) in chunks.iter_mut().enumerate() {
        chunk.part = index as u16;
        chunk.parts = parts;
    }
    for chunk in &chunks {
        let len = chunk_wire_len(chunk);
        if len > WORLD_STATE_MAX_BYTES {
            log::warn!(
                "WorldState: fragmento {}/{} de {} bytes supera el tope del datagrama",
                chunk.part + 1,
                chunk.parts,
                len
            );
        }
    }
    chunks
}

/// Envía el mundo completo a un cliente concreto, troceado para UDP.
fn send_world_state(socket: &UdpSocket, addr: SocketAddr, world: &World, world_revision: u32) {
    for chunk in build_world_state_chunks(world, world_revision) {
        send_msg(socket, addr, &ServerMsg::WorldState(chunk));
    }
}

pub fn run(
    bind_addr: SocketAddr,
    name: String,
    map: String,
    mode: String,
    max_players: u32,
    dedicated: bool,
) -> RunOutcome {
    run_with_control(
        bind_addr,
        name,
        map,
        mode,
        max_players,
        dedicated,
        &ServerControl::new(),
    )
}

/// Igual que [`run`] pero con un [`ServerControl`] externo (parada y mods
/// adicionales). Es la entrada que usa el cliente cuando corre el servidor
/// embebido en un hilo.
pub fn run_with_control(
    bind_addr: SocketAddr,
    name: String,
    map: String,
    mode: String,
    max_players: u32,
    dedicated: bool,
    control: &ServerControl,
) -> RunOutcome {
    let stop = control.clone();
    let handle = match bind(bind_addr) {
        Ok(h) => h,
        Err(e) => {
            log::error!("bind failed: {}", e);
            return RunOutcome::Shutdown;
        }
    };
    let mut world = World::test_map();
    // Revisión autoritativa del mundo. Sube una vez por cada `SetBlock`
    // aceptado; los clientes aplican los cambios contiguos y piden un
    // `WorldState` completo si detectan un hueco.
    let mut world_revision: u32 = 0;
    let teams = mode.eq_ignore_ascii_case("teams");
    if dedicated {
        log::info!("modo dedicado: el servidor sigue activo al salir cualquier jugador");
    } else {
        log::info!("host & play: el servidor se apagará al salir el host");
    }
    let mut sessions = SessionTable::new();
    // Límite de Hello por IP, no por sesión: un cliente sin Welcome no puede
    // crear sesiones en bucle ni inundar el servidor.
    let mut hello_buckets: HashMap<IpAddr, TokenBucket> = HashMap::new();
    let mut last_hello_prune = Instant::now();
    // En host & play el primer jugador conectado es el host y el único que
    // puede reiniciar o apagar el servidor. Si se va, el servidor se apaga.
    // En dedicado no hay host de partida: el proceso se gestiona por consola.
    let mut host_id: Option<u32> = None;
    // Cada granada recuerda quién la lanzó y su equipo para acreditar la baja
    // y no dañar a los compañeros.
    let mut grenades: Vec<(Grenade, u32, Team)> = Vec::new();
    // Los scripts `.lua` del directorio `scripts/` se cargan al arrancar y
    // sus logs se entregan a los clientes al conectarse (o al estar ya
    // conectados). Un error de sintaxis o excepción no tumba el servidor.
    let mut pending_script_logs: Vec<ScriptLog> = Vec::new();
    if let Ok(logs) = sf_common::lua::ScriptRuntime::new().load_dir(std::path::Path::new("scripts"))
    {
        pending_script_logs = logs;
    }
    let (mut mod_runtimes, mod_logs) = load_server_mods(control.extra_mods_dir.as_ref());
    pending_script_logs.extend(mod_logs);
    // `on_server_start` se ejecuta una vez con un estado vacío. Sus acciones
    // (por ejemplo, construir una arena) se aplican antes de aceptar clientes.
    let start_state = ModState::default();
    for runtime in &mut mod_runtimes {
        if let Err(error) = runtime.server_start(&start_state) {
            log::error!("{error}");
        }
        let name = runtime.meta.name.clone();
        let actions = runtime.take_actions();
        for log in runtime.take_logs() {
            match log.level {
                sf_common::script::ScriptLogLevel::Error => {
                    log::error!("[{name}] {}", log.message);
                }
                sf_common::script::ScriptLogLevel::Warn => {
                    log::warn!("[{name}] {}", log.message);
                }
                sf_common::script::ScriptLogLevel::Info => {
                    log::info!("[{name}] {}", log.message);
                }
            }
            pending_script_logs.push(log);
        }
        apply_mod_actions(
            &handle.socket,
            &mut sessions,
            &mut world,
            &mut world_revision,
            &name,
            actions,
            0,
        );
    }
    let mut next_grenade_id: u32 = 1;
    let mut stepper = FixedStepper::new(TICK_HZ, 5);
    let mut last = Instant::now();
    let mut tick: u64 = 0;
    let mut last_snapshot_tick: u64 = 0;
    let mut snapshot_seq: u32 = 0;
    let mut last_broadcast = Instant::now() - Duration::from_secs(10);
    log::info!("servidor UDP escuchando en {bind_addr}");
    loop {
        // Parada pedida desde fuera (servidor embebido en el cliente). Se
        // avisa a los conectados como en un apagado normal.
        if stop.stopped() {
            log::info!("parada solicitada por el cliente; apagando el servidor");
            broadcast(
                &handle.socket,
                &sessions,
                &ServerMsg::ServerShutdown { restart: false },
            );
            return RunOutcome::Shutdown;
        }
        let now = Instant::now();
        let frame_dt = (now - last).as_secs_f64().min(1.0);
        last = now;
        let info: StepInfo = stepper.advance(frame_dt);

        // Poda periódica de los límites por IP para que un servidor con muchas
        // conexiones no acumule entradas para siempre.
        if last_hello_prune.elapsed() >= Duration::from_secs(30) {
            last_hello_prune = Instant::now();
            hello_buckets
                .retain(|_, bucket| bucket.last_activity().elapsed() < Duration::from_secs(60));
        }

        // Drenar como máximo un número fijo de eventos: si llega un flood, el
        // resto se queda en la cola y la simulación sigue avanzando.
        for _ in 0..MAX_EVENTS_PER_FRAME {
            let Ok(ev) = handle.rx.try_recv() else {
                break;
            };
            match ev {
                NetEvent::Packet { from, msg } => match msg {
                    ClientMsg::Hello {
                        name,
                        version,
                        session: client_session,
                    } => {
                        let bucket = hello_buckets
                            .entry(from.ip())
                            .or_insert_with(|| TokenBucket::new(HELLO_RATE_PER_SEC, HELLO_BURST));
                        if !bucket.try_consume(Instant::now()) {
                            continue;
                        }
                        if version != PROTOCOL_VERSION {
                            let reject = ServerMsg::Reject {
                                reason: format!(
                                    "Versión incompatible: servidor {PROTOCOL_VERSION}, cliente {version}."
                                ),
                            };
                            send_msg(&handle.socket, from, &reject);
                            continue;
                        }
                        if !sessions.sessions.contains_key(&from)
                            && sessions.sessions.len() >= max_players as usize
                        {
                            let reject = ServerMsg::Reject {
                                reason: format!("Servidor lleno ({max_players} jugadores)"),
                            };
                            send_msg(&handle.socket, from, &reject);
                            continue;
                        }
                        let (id, is_new) = sessions.get_or_create(from, &world);
                        // Un puerto UDP reutilizado por otro proceso llega con
                        // otra instancia: la secuencia de inputs empieza de cero.
                        let session_changed = sessions.set_client_session(from, client_session);
                        // Solo el servidor decide el nombre final: sanea el que
                        // llega y resuelve duplicados contra las sesiones vivas.
                        let assigned = if is_new {
                            let desired = sanitize_nickname(&name, "Jugador");
                            let assigned = sessions.unique_name(&desired, id);
                            if let Some(s) = sessions.sessions.get_mut(&from) {
                                s.name = assigned.clone();
                                s.last_seen = Instant::now();
                            }
                            assigned
                        } else {
                            sessions
                                .sessions
                                .get(&from)
                                .map(|s| s.name.clone())
                                .unwrap_or_else(|| format!("Jugador{id}"))
                        };
                        let welcome = ServerMsg::Welcome {
                            id,
                            tick,
                            name: assigned.clone(),
                            world_revision,
                        };
                        send_msg(&handle.socket, from, &welcome);
                        if is_new || session_changed {
                            if world_revision > 0 {
                                send_world_state(&handle.socket, from, &world, world_revision);
                            }
                            for log in &pending_script_logs {
                                send_msg(
                                    &handle.socket,
                                    from,
                                    &ServerMsg::ScriptLog { log: log.clone() },
                                );
                            }
                        }
                        if is_new {
                            let team = sessions.assign_team(from, teams);
                            let joined = ServerMsg::PlayerJoined {
                                id,
                                name: assigned.clone(),
                                team,
                            };
                            broadcast(&handle.socket, &sessions, &joined);
                            if !dedicated && host_id.is_none() {
                                host_id = Some(id);
                                broadcast_chat(
                                    &handle.socket,
                                    &sessions,
                                    ChatLine::system(format!(
                                        "{assigned} es el host del servidor."
                                    )),
                                );
                            }
                            log::info!("jugador {id} conectado desde {from}");
                        }
                    }
                    ClientMsg::Input { seq, command } => {
                        let now = Instant::now();
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        // Los duplicados y paquetes viejos se descartan antes
                        // de consumir el rate limit: repetir un input no debe
                        // gastar fichas ni pisar la intención más reciente.
                        if !session.input_is_newer(seq) {
                            continue;
                        }
                        if !session.input_bucket.try_consume(now) {
                            continue;
                        }
                        session.accept_input(seq, &command);
                    }
                    ClientMsg::Ping { t } => {
                        let now = Instant::now();
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        if !session.aux_bucket.try_consume(now) {
                            continue;
                        }
                        send_msg(&handle.socket, from, &ServerMsg::Pong { t });
                    }
                    ClientMsg::ReportPing { ping_ms } => {
                        let now = Instant::now();
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        if !session.aux_bucket.try_consume(now) {
                            continue;
                        }
                        session.ping_ms = u32::from(ping_ms.min(999));
                    }
                    ClientMsg::RequestWorld { known_revision } => {
                        let now = Instant::now();
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        if !session.aux_bucket.try_consume(now) {
                            continue;
                        }
                        log::debug!(
                            "jugador {} pide resync del mundo (revisión conocida {known_revision}, actual {world_revision})",
                            session.id
                        );
                        send_world_state(&handle.socket, from, &world, world_revision);
                    }
                    ClientMsg::Chat { text } => {
                        let now = Instant::now();
                        let Some(session) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        if !session.chat_bucket.try_consume(now) {
                            continue;
                        }
                        session.last_seen = now;
                        let sender_id = session.id;
                        let sender_name = session.name.clone();
                        let Some(clean) = sanitize_chat(&text) else {
                            continue;
                        };
                        match parse_command(&clean) {
                            Some(ChatCommand::Server(action)) => {
                                if dedicated {
                                    send_chat(
                                        &handle.socket,
                                        from,
                                        ChatLine::error(
                                            "",
                                            "El servidor es dedicado; no hay host que reinicie o apague el proceso desde el juego.",
                                        ),
                                    );
                                    continue;
                                }
                                if Some(sender_id) != host_id {
                                    send_chat(
                                        &handle.socket,
                                        from,
                                        ChatLine::error(
                                            "",
                                            "Solo el host puede reiniciar o apagar el servidor.",
                                        ),
                                    );
                                    continue;
                                }
                                let restart = action == ServerAction::Restart;
                                let verb = if restart { "reiniciará" } else { "apagará" };
                                log::info!(
                                    "host {sender_id} ({sender_name}) pidió {} el servidor",
                                    action.label()
                                );
                                broadcast_chat(
                                    &handle.socket,
                                    &sessions,
                                    ChatLine::command(format!(
                                        "{sender_name} ha solicitado {verb} el servidor."
                                    )),
                                );
                                broadcast(
                                    &handle.socket,
                                    &sessions,
                                    &ServerMsg::ServerShutdown { restart },
                                );
                                return if restart {
                                    RunOutcome::Restart
                                } else {
                                    RunOutcome::Shutdown
                                };
                            }
                            Some(ChatCommand::Help) => {
                                for spec in sf_common::chat::COMMANDS {
                                    send_chat(
                                        &handle.socket,
                                        from,
                                        ChatLine::system(format!(
                                            "{} {} — {}",
                                            spec.name, spec.args, spec.description
                                        )),
                                    );
                                }
                            }
                            Some(ChatCommand::Connect(_)) | Some(ChatCommand::Disconnect) => {
                                send_chat(
                                    &handle.socket,
                                    from,
                                    ChatLine::error(
                                        "",
                                        "Ese comando se ejecuta en el cliente y no viaja al servidor.",
                                    ),
                                );
                            }
                            Some(ChatCommand::Unknown(name)) => {
                                send_chat(
                                    &handle.socket,
                                    from,
                                    ChatLine::error(
                                        "",
                                        format!("Comando desconocido: /{name} (prueba /help)"),
                                    ),
                                );
                            }
                            None => {
                                broadcast_chat(
                                    &handle.socket,
                                    &sessions,
                                    ChatLine::player(sender_name, clean),
                                );
                            }
                        }
                    }
                    ClientMsg::ServerCommand { action } => {
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get(&from) else {
                            continue;
                        };
                        let sender_id = session.id;
                        let sender_name = session.name.clone();
                        if dedicated {
                            send_chat(
                                &handle.socket,
                                from,
                                ChatLine::error(
                                    "",
                                    "El servidor es dedicado; no hay host que reinicie o apague el proceso desde el juego.",
                                ),
                            );
                            continue;
                        }
                        if Some(sender_id) != host_id {
                            send_chat(
                                &handle.socket,
                                from,
                                ChatLine::error(
                                    "",
                                    "Solo el host puede reiniciar o apagar el servidor.",
                                ),
                            );
                            continue;
                        }
                        let restart = action == ServerAction::Restart;
                        let verb = if restart { "reiniciará" } else { "apagará" };
                        log::info!(
                            "host {sender_id} ({sender_name}) pidió {} el servidor",
                            action.label()
                        );
                        broadcast_chat(
                            &handle.socket,
                            &sessions,
                            ChatLine::command(format!(
                                "{sender_name} ha solicitado {verb} el servidor."
                            )),
                        );
                        broadcast(
                            &handle.socket,
                            &sessions,
                            &ServerMsg::ServerShutdown { restart },
                        );
                        return if restart {
                            RunOutcome::Restart
                        } else {
                            RunOutcome::Shutdown
                        };
                    }
                    ClientMsg::Disconnect => {
                        let Some(session) = sessions.sessions.remove(&from) else {
                            continue;
                        };
                        log::info!(
                            "jugador {} desconectado limpiamente ({})",
                            session.id,
                            session.name
                        );
                        broadcast(
                            &handle.socket,
                            &sessions,
                            &ServerMsg::PlayerLeft {
                                id: session.id,
                                name: session.name,
                            },
                        );
                        if !dedicated && host_id == Some(session.id) {
                            // En host & play, si el host se ha ido el servidor
                            // se apaga entero. En dedicado sigue funcionando.
                            broadcast(
                                &handle.socket,
                                &sessions,
                                &ServerMsg::ServerShutdown { restart: false },
                            );
                            return RunOutcome::Shutdown;
                        }
                    }
                    ClientMsg::Voice { seq, data } => {
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        if session.is_dead()
                            || !sf_common::voice::valid_voice_payload(&data)
                            || !session.allow_voice()
                        {
                            continue;
                        }
                        let from_id = session.id;
                        let msg = ServerMsg::Voice {
                            from: from_id,
                            seq,
                            data,
                        };
                        if let Ok(bytes) = postcard::to_allocvec(&msg) {
                            for (addr, other) in &sessions.sessions {
                                if other.id != from_id {
                                    send_bytes(&handle.socket, *addr, &bytes);
                                }
                            }
                        }
                    }
                    ClientMsg::Respawn => {
                        sessions.touch(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            // Solo un muerto puede reaparecer: así el mensaje
                            // no se puede usar para teleportarse.
                            let ready = s
                                .dead_since
                                .map(|t| t.elapsed() >= MANUAL_RESPAWN_DELAY)
                                .unwrap_or(false);
                            if s.is_dead() && ready {
                                s.respawn(&world);
                            }
                        }
                    }
                    ClientMsg::Kill => {
                        sessions.touch(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            s.mark_dead(DeathInfo {
                                zone: HitZone::Torso,
                                impulse: Vec3::new(0.0, -1.5, 0.0),
                            });
                        }
                    }
                    ClientMsg::MeleeAttack { .. } => {
                        sessions.touch(from);
                        // Origen y dirección autoritativos: se ignoran los
                        // campos del paquete y se usa el ojo y la mirada que el
                        // servidor ya conoce de este jugador.
                        let now = Instant::now();
                        let (attacker_id, origin, dir, airborne, attacker_team) = {
                            let Some(attacker) = sessions.sessions.get_mut(&from) else {
                                continue;
                            };
                            if attacker.state.health <= 0.0 {
                                continue;
                            }
                            if attacker
                                .last_melee
                                .map(|t| now.duration_since(t).as_secs_f32() < MELEE_COOLDOWN_SECS)
                                .unwrap_or(false)
                            {
                                continue;
                            }
                            attacker.last_melee = Some(now);
                            (
                                attacker.id,
                                attacker.state.eye_position(),
                                aim_dir(&attacker.input),
                                !attacker.state.on_ground,
                                attacker.team,
                            )
                        };

                        // La animación se difunde siempre, incluso si el golpe
                        // no alcanza a nadie: los demás deben ver el brazo.
                        broadcast(
                            &handle.socket,
                            &sessions,
                            &ServerMsg::MeleeSwing {
                                attacker: attacker_id,
                            },
                        );

                        // Objetivo y zona más cercanos al rayo, solo entre
                        // vivos y enemigos. En TDM los compañeros no son
                        // dañables; `melee_target` descarta lo que queda detrás
                        // de una pared o del piso.
                        let candidates: Vec<TargetState> = sessions
                            .sessions
                            .values()
                            .filter(|s| {
                                s.id != attacker_id
                                    && s.state.health > 0.0
                                    && !s.team.is_friendly(attacker_team)
                            })
                            .map(|s| TargetState {
                                id: s.id,
                                feet: s.state.position,
                                yaw: s.input.yaw,
                                eye_height: s.state.eye_height,
                            })
                            .collect();
                        if let Some((target, zone, _)) =
                            melee_target(&world, origin, dir, &candidates)
                        {
                            let dmg = melee_damage(airborne);
                            let impulse = dir * 7.0 + Vec3::Y * 2.0;
                            // El retroceso es una velocidad que decae en el
                            // step del jugador, no un desplazamiento
                            // instantáneo. Se ve suave en todos los clientes y
                            // levanta los pies ~0.2 bloques.
                            let push_dir = Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
                            let knockback =
                                push_dir * MELEE_KNOCKBACK_SPEED + Vec3::Y * MELEE_KNOCKBACK_LIFT;
                            let mut killed = false;
                            if let Some(s) = sessions.sessions.values_mut().find(|s| s.id == target)
                            {
                                let was_alive = s.state.health > 0.0;
                                s.state.apply_knockback(knockback);
                                s.state.health = (s.state.health - dmg).max(0.0);
                                if was_alive && s.state.health <= 0.0 {
                                    s.mark_dead(DeathInfo { zone, impulse });
                                    killed = true;
                                }
                            }
                            if killed
                                && let Some(attacker) =
                                    sessions.sessions.values_mut().find(|s| s.id == attacker_id)
                            {
                                attacker.kills = attacker.kills.saturating_add(1);
                            }
                            let hit = ServerMsg::MeleeHit {
                                attacker: attacker_id,
                                target,
                                dmg,
                                zone,
                                knockback,
                            };
                            broadcast(&handle.socket, &sessions, &hit);
                        }
                    }
                    ClientMsg::ThrowGrenade { .. } => {
                        sessions.touch(from);
                        let Some(thrower) = sessions.sessions.get_mut(&from) else {
                            continue;
                        };
                        if thrower.state.health <= 0.0 {
                            continue;
                        }
                        let now = Instant::now();
                        if thrower
                            .last_grenade
                            .map(|t| now.duration_since(t) < GRENADE_COOLDOWN)
                            .unwrap_or(false)
                        {
                            continue;
                        }
                        thrower.last_grenade = Some(now);
                        // También autoritativo: nace en el ojo y sale hacia
                        // donde mira el jugador, no donde diga el paquete.
                        let dir = aim_dir(&thrower.input);
                        let origin = thrower.state.eye_position() + dir * 0.3;
                        let owner = thrower.id;
                        let owner_team = thrower.team;

                        let id = next_grenade_id;
                        next_grenade_id += 1;
                        let g = Grenade::new(id, origin, dir);
                        if grenades.len() >= MAX_GRENADES {
                            grenades.remove(0);
                        }
                        grenades.push((g, owner, owner_team));
                        let spawn = ServerMsg::GrenadeSpawn { id, origin, dir };
                        broadcast(&handle.socket, &sessions, &spawn);
                    }
                },
            }
        }

        // Limpiar clientes que dejaron de enviar keepalive/input y avisar al
        // resto. La lista del snapshot también lo refleja, pero el evento
        // permite mostrar el mensaje de salida al instante.
        let mut host_left = false;
        for session in sessions.remove_stale() {
            log::info!("jugador {} desconectado ({})", session.id, session.name);
            let left = ServerMsg::PlayerLeft {
                id: session.id,
                name: session.name.clone(),
            };
            broadcast(&handle.socket, &sessions, &left);
            if !dedicated && host_id == Some(session.id) {
                host_left = true;
            }
        }
        // En host & play el host no se hereda: si desaparece, el servidor se
        // apaga. En dedicado no hay host que apague el proceso.
        if host_left {
            log::info!("el host se ha desconectado; apagando el servidor");
            broadcast(
                &handle.socket,
                &sessions,
                &ServerMsg::ServerShutdown { restart: false },
            );
            return RunOutcome::Shutdown;
        }

        for _ in 0..info.steps {
            tick += 1;
            // Simular cada sesión. La muerte y el respawn son autoridad del
            // servidor: el cliente solo dibuja lo que llega en el snapshot.
            for s in sessions.sessions.values_mut() {
                if s.is_dead() {
                    let since = *s.dead_since.get_or_insert(Instant::now());
                    if since.elapsed() >= AUTO_RESPAWN_DELAY {
                        s.respawn(&world);
                    } else {
                        continue;
                    }
                }
                let events = s.state.step(&world, &s.input, 1.0 / TICK_HZ as f32);
                if events.fell_out {
                    s.mark_dead(DeathInfo {
                        zone: HitZone::Torso,
                        impulse: Vec3::NEG_Y * 2.0,
                    });
                    continue;
                }
                let fall = sf_common::tuning::fall_damage(events.fall_distance);
                if fall > 0.0 {
                    s.state.health = (s.state.health - fall).max(0.0);
                    if s.state.health <= 0.0 {
                        s.mark_dead(DeathInfo {
                            zone: HitZone::Torso,
                            impulse: Vec3::NEG_Y * 2.5,
                        });
                    }
                }
            }

            // Contactos entre jugadores: se resuelven después de mover a todos
            // para que el empuje use las posiciones de este mismo tick. Solo el
            // que avanza imprime velocidad al otro; las posiciones se mueven en
            // los ticks siguientes, nunca de golpe.
            let contacts: Vec<(u32, sf_common::physics::PlayerState, Vec3)> = sessions
                .sessions
                .values()
                .filter(|s| !s.is_dead())
                .map(|s| (s.id, s.state.clone(), s.input.wish_dir()))
                .collect();
            if contacts.len() >= 2 {
                let wishes: Vec<Vec3> = contacts.iter().map(|(_, _, wish)| *wish).collect();
                let mut states: Vec<sf_common::physics::PlayerState> =
                    contacts.iter().map(|(_, state, _)| state.clone()).collect();
                resolve_player_contacts(&world, &mut states, &wishes, 1.0 / TICK_HZ as f32);
                for (index, (id, _, _)) in contacts.iter().enumerate() {
                    if let Some(session) = sessions.sessions.values_mut().find(|s| s.id == *id) {
                        session.state.push_vel = states[index].push_vel;
                    }
                }
            }

            // Simular granadas y aplicar daño solo a jugadores vivos.
            let mut exploded = Vec::new();
            for (g, owner, owner_team) in grenades.iter_mut() {
                if g.step(&world, 1.0 / TICK_HZ as f32) {
                    exploded.push((g.id, g.pos));
                    let mut credited_kills = 0u32;
                    for s in sessions.sessions.values_mut() {
                        if s.is_dead() {
                            continue;
                        }
                        // El lanzador puede dañarse a sí mismo, pero nunca a un
                        // compañero de equipo. En FFA no hay equipos reales.
                        if s.id != *owner && s.team.is_friendly(*owner_team) {
                            continue;
                        }
                        let center = s.state.position + Vec3::Y * 0.9;
                        let dist = (center - g.pos).length();
                        if dist <= Grenade::EXPLOSION_RADIUS {
                            let (zone, _) = closest_zone(
                                s.state.position,
                                s.input.yaw,
                                s.state.eye_height,
                                g.pos,
                            );
                            let dmg = 60.0 * (1.0 - dist / Grenade::EXPLOSION_RADIUS);
                            s.state.health = (s.state.health - dmg).max(0.0);
                            if s.state.health <= 0.0 {
                                let radial = (center - g.pos).normalize_or_zero();
                                let strength = 6.0 + 8.0 * (1.0 - dist / Grenade::EXPLOSION_RADIUS);
                                s.mark_dead(DeathInfo {
                                    zone,
                                    impulse: radial * strength + Vec3::Y * 3.0,
                                });
                                // Un suicidio no acredita una baja al lanzador.
                                if s.id != *owner {
                                    credited_kills = credited_kills.saturating_add(1);
                                }
                            }
                        }
                    }
                    if credited_kills > 0
                        && let Some(thrower) =
                            sessions.sessions.values_mut().find(|s| s.id == *owner)
                    {
                        thrower.kills = thrower.kills.saturating_add(credited_kills);
                    }
                }
            }
            for (id, pos) in exploded {
                broadcast(
                    &handle.socket,
                    &sessions,
                    &ServerMsg::GrenadeExplode { id, pos },
                );
            }
            grenades.retain(|(g, _, _)| !g.exploded);

            // Mods autoritativos: cada runtime recibe el estado de todos los
            // jugadores y sus acciones se aplican antes del snapshot para que
            // el cliente vea el resultado en el mismo tick.
            let player_count = sessions.sessions.len() as u32;
            let states: Vec<ModState> = sessions
                .sessions
                .values()
                .map(|session| mod_state_for(session, tick, player_count))
                .collect();
            for runtime in &mut mod_runtimes {
                let name = runtime.meta.name.clone();
                for state in &states {
                    if let Err(error) = runtime.server_tick(state) {
                        log::error!("{error}");
                    }
                    let actions = runtime.take_actions();
                    apply_mod_actions(
                        &handle.socket,
                        &mut sessions,
                        &mut world,
                        &mut world_revision,
                        &name,
                        actions,
                        state.id,
                    );
                }
                for log in runtime.take_logs() {
                    match log.level {
                        sf_common::script::ScriptLogLevel::Error => {
                            log::error!("[{name}] {}", log.message);
                        }
                        sf_common::script::ScriptLogLevel::Warn => {
                            log::warn!("[{name}] {}", log.message);
                        }
                        sf_common::script::ScriptLogLevel::Info => {
                            log::info!("[{name}] {}", log.message);
                        }
                    }
                    broadcast(&handle.socket, &sessions, &ServerMsg::ScriptLog { log });
                }
            }
        }

        // Un solo snapshot por frame, después de todos los ticks de catch-up,
        // y solo cada `SNAPSHOT_EVERY_TICKS` ticks (30 Hz). El `seq` es global;
        // cada cliente recibe además su propio `acked_input`.
        if info.steps > 0
            && tick - last_snapshot_tick >= SNAPSHOT_EVERY_TICKS
            && !sessions.sessions.is_empty()
        {
            last_snapshot_tick = tick;
            snapshot_seq = snapshot_seq.wrapping_add(1);
            let players: Vec<NetPlayerState> = sessions
                .sessions
                .values()
                .map(|s| {
                    let wish = s.input.wish_dir();
                    NetPlayerState {
                        id: s.id,
                        name: s.name.clone(),
                        pos: s.state.position,
                        vel: s.state.velocity,
                        yaw: s.input.yaw,
                        pitch: s.input.pitch,
                        movement: MovementFlags::from_input(
                            &s.input,
                            s.state.sneaking,
                            s.state.sliding,
                            s.state.on_ground,
                            s.state.velocity.y,
                        ),
                        move_dir: glam::Vec2::new(wish.x, wish.z),
                        knockback: s.state.knockback,
                        push_vel: s.state.push_vel,
                        eye_height: s.state.eye_height,
                        health: s.state.health,
                        death: s.death_info,
                        ping_ms: s.ping_ms,
                        kills: s.kills,
                        deaths: s.deaths,
                        team: s.team,
                    }
                })
                .collect();
            for (addr, session) in &sessions.sessions {
                let snapshot = Snapshot {
                    seq: snapshot_seq,
                    tick,
                    server_time: tick as f64 / TICK_HZ as f64,
                    acked_input: session.input_seq.unwrap_or(0),
                    world_revision,
                    players: players.clone(),
                };
                send_msg(&handle.socket, *addr, &ServerMsg::Snapshot(snapshot));
            }
        }

        // broadcast de descubrimiento LAN cada 2s
        if last_broadcast.elapsed() >= Duration::from_secs(2) {
            last_broadcast = Instant::now();
            let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
            let msg = format!(
                "STRIKEFIRE_SERVER\t2\t{}\t{}\t{}\t{}\t{}\t{}",
                bind_addr.port(),
                sessions.sessions.len(),
                max_players,
                clean(&mode),
                clean(&map),
                clean(&name)
            );
            let _ = handle
                .socket
                .send_to(msg.as_bytes(), "255.255.255.255:27016");
        }

        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(id: u32, feet: Vec3) -> TargetState {
        TargetState {
            id,
            feet,
            yaw: 0.0,
            eye_height: 1.62,
        }
    }

    #[test]
    fn la_granada_sigue_la_mirada_del_input() {
        let down = aim_dir(&InputCommand {
            yaw: 0.0,
            pitch: -90.0,
            ..Default::default()
        });
        assert!(down.y < -0.999, "debe apuntar al suelo: {down:?}");
        assert!(down.x.abs() < 1e-4 && down.z.abs() < 1e-4);

        let left = aim_dir(&InputCommand {
            yaw: 90.0,
            pitch: 0.0,
            ..Default::default()
        });
        assert!(left.x < -0.999, "yaw 90 debe mirar a -X: {left:?}");
    }

    #[test]
    fn el_world_state_se_trocea_sin_superar_el_datagrama() {
        let mut world = World::test_map();
        // Suficientes bloques para forzar varios fragmentos.
        for index in 0..900 {
            let x = (index % 30) as f32;
            let z = (index / 30) as f32;
            world.blocks.push(Block::new(
                Vec3::new(x, 1.0, z),
                Vec3::new(x + 0.5, 1.5, z + 0.5),
                Material::Stone,
            ));
        }
        let chunks = build_world_state_chunks(&world, 7);
        assert!(chunks.len() > 1, "debe haber varios fragmentos");
        assert!(chunks[0].floor.is_some(), "el suelo va en el fragmento 0");
        assert!(
            chunks.iter().all(|c| c.has_valid_shape()),
            "todos los fragmentos deben tener forma válida"
        );
        let blocks: usize = chunks.iter().map(|c| c.blocks.len()).sum();
        assert_eq!(blocks, world.blocks.len(), "no se pierde ningún bloque");
        for chunk in &chunks {
            let len = chunk_wire_len(chunk);
            assert!(
                len <= WORLD_STATE_MAX_BYTES,
                "fragmento de {len} bytes supera el tope"
            );
        }
    }

    #[test]
    fn una_pared_entre_el_rayo_y_el_objetivo_bloquea_el_golpe() {
        let mut world = World::test_map();
        world.blocks.clear();
        let origin = Vec3::new(0.0, 1.62, 3.0);
        let dir = Vec3::NEG_Z;
        let candidates = [target(2, Vec3::ZERO)];

        assert!(
            melee_target(&world, origin, dir, &candidates).is_some(),
            "sin obstáculos el rayo debe alcanzar al objetivo"
        );

        world.blocks.push(Block::new(
            Vec3::new(-1.0, 0.0, 0.8),
            Vec3::new(1.0, 3.0, 1.2),
            Material::Stone,
        ));
        assert!(
            melee_target(&world, origin, dir, &candidates).is_none(),
            "la pared debe cortar el golpe antes de llegar al objetivo"
        );
    }

    #[test]
    fn el_servidor_embebido_se_detiene_con_la_bandera_de_control() {
        // Puerto efímero: no pisa al servidor real de pruebas ni al de un
        // test paralelo.
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let control = std::sync::Arc::new(ServerControl::new());
        let thread_control = control.clone();
        let handle = std::thread::spawn(move || {
            run_with_control(
                addr,
                "test".to_string(),
                "probe_map".to_string(),
                "ffa".to_string(),
                4,
                false,
                &thread_control,
            )
        });
        // El bucle tarda unos ticks en arrancar; se pide la parada y se
        // espera a que termine. Si la bandera no se consultara, el join
        // colgaría y el test fallaría.
        std::thread::sleep(Duration::from_millis(50));
        control.request_stop();
        let outcome = handle
            .join()
            .expect("el hilo del servidor debe terminar sin pánico");
        assert_eq!(outcome, RunOutcome::Shutdown);
    }

    #[test]
    fn el_control_comparte_la_misma_bandera_al_clonarse() {
        let control = ServerControl::new();
        let clone = control.clone();
        assert!(!control.stopped());
        clone.request_stop();
        assert!(control.stopped());
    }
}
