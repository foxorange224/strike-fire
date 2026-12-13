use crate::net::{NetEvent, bind, send_msg};
use crate::session::{AUTO_RESPAWN_DELAY, GRENADE_COOLDOWN, MANUAL_RESPAWN_DELAY, SessionTable};
use glam::Vec3;
use sf_common::chat::{ChatCommand, ChatLine, ServerAction, parse_command, sanitize_chat};
use sf_common::combat::{HitZone, closest_zone, melee_damage, raycast_player};
use sf_common::consts::{PROTOCOL_VERSION, TICK_HZ};
use sf_common::grenade::Grenade;
use sf_common::lua::{LuaModMeta, ModAction, ModHost, ModRuntime, ModState};
use sf_common::nickname::sanitize_nickname;
use sf_common::physics::MovementFlags;
use sf_common::physics::player::resolve_player_contacts;
use sf_common::protocol::{
    ClientMsg, DeathInfo, PlayerState as NetPlayerState, ServerMsg, Snapshot, Team,
};
use sf_common::script::ScriptLog;
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::tuning::{
    MELEE_COOLDOWN_SECS, MELEE_KNOCKBACK_LIFT, MELEE_KNOCKBACK_SPEED, MELEE_RANGE,
};
use sf_common::world::{Block, Material, World};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Cómo termina el bucle principal. `Restart` hace que `main` vuelva a
/// ejecutar el mismo binario con los mismos argumentos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Shutdown,
    Restart,
}

/// Granadas simultáneas como máximo; evita que un cliente spammee el bucle.
const MAX_GRENADES: usize = 64;

/// Una dirección de red solo es válida si es finita y tiene longitud. El
/// servidor normaliza antes de usarla para que no se pueda amplificar el daño
/// con vectores gigantes ni romper la simulación con NaN.
fn clean_dir(dir: Vec3) -> Option<Vec3> {
    let len2 = dir.length_squared();
    if !len2.is_finite() || len2 < 1e-6 {
        None
    } else {
        Some(dir / len2.sqrt())
    }
}

/// Envía un mensaje a todas las sesiones. Se recolectan las direcciones antes
/// de enviar para no mantener el préstamo del mapa mientras se escribe.
fn broadcast(socket: &UdpSocket, sessions: &SessionTable, msg: &ServerMsg) {
    for addr in sessions.sessions.keys().copied().collect::<Vec<_>>() {
        send_msg(socket, addr, msg);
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
fn find_mods_dir() -> Option<PathBuf> {
    let exe_mods = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("mods")));
    let cwd_mods = std::env::current_dir().ok().map(|p| p.join("mods"));
    exe_mods.into_iter().chain(cwd_mods).find(|p| p.is_dir())
}

/// Carga los mods que declaran `server = true` con `ModHost::Server`. Un mod de
/// solo cliente se ignora en silencio; los manifiestos rotos se devuelven como
/// logs para mostrarlos en el chat de los clientes.
fn load_server_mods() -> (Vec<ModRuntime>, Vec<ScriptLog>) {
    let mut runtimes = Vec::new();
    let mut logs = Vec::new();
    let Some(dir) = find_mods_dir() else {
        return (runtimes, logs);
    };
    let Ok(read_dir) = std::fs::read_dir(&dir) else {
        logs.push(ScriptLog::error(
            "mod.lua",
            format!("no se pudo leer {}", dir.display()),
        ));
        return (runtimes, logs);
    };
    let mut paths: Vec<PathBuf> = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.join(sf_common::lua::MOD_FILE).is_file())
        .collect();
    paths.sort();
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
    mod_blocks: &mut Vec<Block>,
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
                mod_blocks.push(block);
                broadcast(
                    socket,
                    sessions,
                    &ServerMsg::BlockChanged {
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

pub fn run(
    bind_addr: SocketAddr,
    name: String,
    map: String,
    mode: String,
    max_players: u32,
) -> RunOutcome {
    let handle = match bind(bind_addr) {
        Ok(h) => h,
        Err(e) => {
            log::error!("bind failed: {}", e);
            return RunOutcome::Shutdown;
        }
    };
    let mut world = World::test_map();
    // Bloques añadidos por mods. Se reenvían a cada cliente nuevo para que
    // una arena construida en `on_server_start` no se pierda al conectarse.
    let mut mod_blocks: Vec<Block> = Vec::new();
    let teams = mode.eq_ignore_ascii_case("teams");
    let mut sessions = SessionTable::new();
    // El primer jugador conectado es el host y el único que puede reiniciar o
    // apagar el servidor. Si se va, el siguiente más antiguo hereda el rol.
    let mut host_id: Option<u32> = None;
    // Cada granada recuerda quién la lanzó para acreditar la baja si mata.
    let mut grenades: Vec<(Grenade, u32)> = Vec::new();
    // Los scripts `.lua` del directorio `scripts/` se cargan al arrancar y
    // sus logs se entregan a los clientes al conectarse (o al estar ya
    // conectados). Un error de sintaxis o excepción no tumba el servidor.
    let mut pending_script_logs: Vec<ScriptLog> = Vec::new();
    if let Ok(logs) = sf_common::lua::ScriptRuntime::new().load_dir(std::path::Path::new("scripts"))
    {
        pending_script_logs = logs;
    }
    let (mut mod_runtimes, mod_logs) = load_server_mods();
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
            &mut mod_blocks,
            &name,
            actions,
            0,
        );
    }
    let mut next_grenade_id: u32 = 1;
    let mut stepper = FixedStepper::new(TICK_HZ, 5);
    let mut last = Instant::now();
    let mut tick: u64 = 0;
    let mut last_broadcast = Instant::now() - Duration::from_secs(10);
    log::info!("servidor UDP escuchando en {bind_addr}");
    loop {
        let now = Instant::now();
        let frame_dt = (now - last).as_secs_f64().min(1.0);
        last = now;
        let info: StepInfo = stepper.advance(frame_dt);

        // drenar eventos de red
        while let Ok(ev) = handle.rx.try_recv() {
            match ev {
                NetEvent::Packet { from, msg } => match msg {
                    ClientMsg::Hello { name, version } => {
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
                        };
                        send_msg(&handle.socket, from, &welcome);
                        if is_new {
                            for block in &mod_blocks {
                                send_msg(
                                    &handle.socket,
                                    from,
                                    &ServerMsg::BlockChanged {
                                        min: block.min,
                                        max: block.max,
                                        material: block.material.name().to_string(),
                                    },
                                );
                            }
                            for log in &pending_script_logs {
                                send_msg(
                                    &handle.socket,
                                    from,
                                    &ServerMsg::ScriptLog { log: log.clone() },
                                );
                            }
                            let joined = ServerMsg::PlayerJoined {
                                id,
                                name: assigned.clone(),
                                team: Team::for_player(id, teams),
                            };
                            broadcast(&handle.socket, &sessions, &joined);
                            if host_id.is_none() {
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
                    ClientMsg::Input(cmd) => {
                        sessions.touch(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            s.input = cmd.sanitized();
                        }
                    }
                    ClientMsg::Ping { t } => {
                        sessions.touch(from);
                        send_msg(&handle.socket, from, &ServerMsg::Pong { t });
                    }
                    ClientMsg::ReportPing { ping_ms } => {
                        sessions.touch(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            s.ping_ms = u32::from(ping_ms.min(999));
                        }
                    }
                    ClientMsg::Chat { text } => {
                        sessions.touch(from);
                        let Some(session) = sessions.sessions.get(&from) else {
                            continue;
                        };
                        let sender_id = session.id;
                        let sender_name = session.name.clone();
                        let Some(clean) = sanitize_chat(&text) else {
                            continue;
                        };
                        match parse_command(&clean) {
                            Some(ChatCommand::Server(action)) => {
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
                        if host_id == Some(session.id) {
                            // El host se ha ido: el servidor se apaga entero.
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
                        for (addr, other) in &sessions.sessions {
                            if other.id != from_id {
                                send_msg(&handle.socket, *addr, &msg);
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
                    ClientMsg::MeleeAttack { dir, .. } => {
                        sessions.touch(from);
                        let Some(dir) = clean_dir(dir) else { continue };
                        // Origen autoritativo: se ignora el que manda el
                        // cliente y se usa el ojo del jugador en el servidor.
                        let now = Instant::now();
                        let (attacker_id, origin, airborne) = {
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
                                !attacker.state.on_ground,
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
                        // vivos. Las cajas se giran con la guiñada del cuerpo
                        // que el servidor ya conoce.
                        let mut best: Option<(u32, HitZone, f32)> = None;
                        for s in sessions.sessions.values() {
                            if s.id == attacker_id || s.state.health <= 0.0 {
                                continue;
                            }
                            let Some(hit) = raycast_player(
                                s.state.position,
                                s.input.yaw,
                                s.state.eye_height,
                                origin,
                                dir,
                                MELEE_RANGE,
                            ) else {
                                continue;
                            };
                            if best.map(|b| hit.distance < b.2).unwrap_or(true) {
                                best = Some((s.id, hit.zone, hit.distance));
                            }
                        }
                        if let Some((target, zone, _)) = best {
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
                            if killed {
                                if let Some(attacker) =
                                    sessions.sessions.values_mut().find(|s| s.id == attacker_id)
                                {
                                    attacker.kills = attacker.kills.saturating_add(1);
                                }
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
                    ClientMsg::ThrowGrenade { dir, .. } | ClientMsg::GrenadeThrow { dir, .. } => {
                        sessions.touch(from);
                        let Some(dir) = clean_dir(dir) else { continue };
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
                        let origin = thrower.state.eye_position() + dir * 0.3;
                        let owner = thrower.id;

                        let id = next_grenade_id;
                        next_grenade_id += 1;
                        let g = Grenade::new(id, origin, dir);
                        if grenades.len() >= MAX_GRENADES {
                            grenades.remove(0);
                        }
                        grenades.push((g, owner));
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
            if host_id == Some(session.id) {
                host_left = true;
            }
        }
        // El host no se hereda: si desaparece, el servidor completo se apaga.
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
            for (g, owner) in grenades.iter_mut() {
                if g.step(&world, 1.0 / TICK_HZ as f32) {
                    exploded.push((g.id, g.pos));
                    let mut killed = false;
                    for s in sessions.sessions.values_mut() {
                        if s.is_dead() {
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
                                killed = true;
                            }
                        }
                    }
                    if killed {
                        if let Some(thrower) =
                            sessions.sessions.values_mut().find(|s| s.id == *owner)
                        {
                            thrower.kills = thrower.kills.saturating_add(1);
                        }
                    }
                }
            }
            for (id, pos) in exploded {
                let msg = ServerMsg::GrenadeExplode { id, pos };
                broadcast(&handle.socket, &sessions, &msg);
                let msg2 = ServerMsg::GrenadeExplosion { id, pos };
                broadcast(&handle.socket, &sessions, &msg2);
            }
            grenades.retain(|(g, _)| !g.exploded);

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
                        &mut mod_blocks,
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

            // enviar snapshot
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
                        team: Team::for_player(s.id, teams),
                    }
                })
                .collect();
            let snap = ServerMsg::Snapshot(Snapshot {
                tick,
                server_time: tick as f64 / TICK_HZ as f64,
                players,
            });
            broadcast(&handle.socket, &sessions, &snap);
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
