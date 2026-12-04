use crate::net::{NetEvent, bind, send_msg};
use crate::session::{AUTO_RESPAWN_DELAY, GRENADE_COOLDOWN, MANUAL_RESPAWN_DELAY, SessionTable};
use glam::Vec3;
use sf_common::chat::{ChatCommand, ChatLine, ServerAction, parse_command, sanitize_chat};
use sf_common::combat::{HitZone, closest_zone, raycast_player};
use sf_common::consts::{PROTOCOL_VERSION, TICK_HZ};
use sf_common::grenade::Grenade;
use sf_common::nickname::sanitize_nickname;
use sf_common::physics::MovementFlags;
use sf_common::protocol::{
    ClientMsg, DeathInfo, PlayerState as NetPlayerState, ServerMsg, Snapshot, Team,
};
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::tuning::{MELEE_COOLDOWN_SECS, MELEE_DAMAGE, MELEE_RANGE};
use sf_common::world::World;
use std::net::{SocketAddr, UdpSocket};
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
    let world = World::test_map();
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
    let mut pending_script_logs: Vec<sf_common::script::ScriptLog> = Vec::new();
    if let Ok(logs) = sf_common::lua::ScriptRuntime::new().load_dir(std::path::Path::new("scripts"))
    {
        pending_script_logs = logs;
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
                        let (attacker_id, origin) = {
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
                            (attacker.id, attacker.state.eye_position())
                        };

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
                            let dmg = MELEE_DAMAGE * zone.multiplier();
                            let impulse = dir * 7.0 + Vec3::Y * 2.0;
                            let mut killed = false;
                            if let Some(s) = sessions.sessions.values_mut().find(|s| s.id == target)
                            {
                                let was_alive = s.state.health > 0.0;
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
        for session in sessions.remove_stale() {
            log::info!("jugador {} desconectado ({})", session.id, session.name);
            let left = ServerMsg::PlayerLeft {
                id: session.id,
                name: session.name.clone(),
            };
            broadcast(&handle.socket, &sessions, &left);
            if host_id == Some(session.id) {
                host_id = None;
            }
        }
        // Si el host se fue, el jugador vivo más antiguo (id más bajo) hereda
        // el rol para que el servidor siga siendo administrable.
        if host_id.is_none() {
            if let Some(next) = sessions.sessions.values().min_by_key(|s| s.id) {
                host_id = Some(next.id);
                let name = next.name.clone();
                log::info!("nuevo host: {} ({})", next.id, name);
                broadcast_chat(
                    &handle.socket,
                    &sessions,
                    ChatLine::system(format!("{name} es ahora el host del servidor.")),
                );
            }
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
            // enviar snapshot
            let players: Vec<NetPlayerState> = sessions
                .sessions
                .values()
                .map(|s| NetPlayerState {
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
                    eye_height: s.state.eye_height,
                    health: s.state.health,
                    death: s.death_info,
                    ping_ms: s.ping_ms,
                    kills: s.kills,
                    deaths: s.deaths,
                    team: Team::for_player(s.id, teams),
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
