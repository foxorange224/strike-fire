use crate::net::{bind, send_msg, NetEvent};
use crate::session::SessionTable;
use sf_common::protocol::{ClientMsg, ServerMsg, Snapshot, PlayerState as NetPlayerState};
use sf_common::grenade::Grenade;
use sf_common::world::World;
use glam::Vec3;
use sf_common::physics::PlayerState;
use sf_common::physics::input::InputCommand;
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::consts::TICK_HZ;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

pub fn run(bind_addr: SocketAddr, name: String) {
    let handle = match bind(bind_addr) {
        Ok(h) => h,
        Err(e) => {
            log::error!("bind failed: {}", e);
            return;
        }
    };
    let world = World::test_map();
    let _ = &world;
    let mut sessions = SessionTable::new();
    let mut grenades: Vec<Grenade> = Vec::new();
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
                    ClientMsg::Hello { name, version: _ } => {
                        let id = sessions.get_or_create(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            s.name = name;
                            let _ = id;
                        }
                        let welcome = ServerMsg::Welcome { id, tick };
                        send_msg(&handle.socket, from, &welcome);
                    }
                    ClientMsg::Input(cmd) => {
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            s.input = cmd;
                        }
                    }
                    ClientMsg::Ping { t } => {
                        send_msg(&handle.socket, from, &ServerMsg::Pong { t });
                    }
                    ClientMsg::MeleeAttack { origin, dir } => {
                        // Determinar objetivo más cercano al rayo (simple).
                        let mut best: Option<(u32, f32)> = None;
                        for s in sessions.sessions.values() {
                            if s.addr == from { continue; }
                            let to = s.state.position + Vec3::Y * 0.9 - origin;
                            let t = to.dot(dir);
                            if t < 0.0 || t > 3.0 { continue; }
                            let closest = origin + dir * t;
                            let dist = (closest - (s.state.position + Vec3::Y * 0.9)).length();
                            if dist <= 0.8 {
                                let cand = (s.id, t);
                                if best.map(|b| t < b.1).unwrap_or(true) { best = Some(cand); }
                            }
                        }
                        if let Some((target, _)) = best {
                            if let Some(s) = sessions.sessions.values_mut().find(|s| s.id == target) {
                                s.state.health = (s.state.health - 25.0).max(0.0);
                            }
                            let hit = ServerMsg::MeleeHit { target, dmg: 25.0 };
                            // broadcast to all
                            for addr in sessions.sessions.keys().copied().collect::<Vec<_>>() {
                                send_msg(&handle.socket, addr, &hit);
                            }
                        }
                        let _ = (origin, dir);
                    }
                    ClientMsg::ThrowGrenade { origin, dir }
                    | ClientMsg::GrenadeThrow { origin, dir } => {
                        let id = next_grenade_id;
                        next_grenade_id += 1;
                        let g = Grenade::new(id, origin, dir);
                        grenades.push(g.clone());
                        let spawn = ServerMsg::GrenadeSpawn { id, origin, dir };
                        for addr in sessions.sessions.keys().copied().collect::<Vec<_>>() {
                            send_msg(&handle.socket, addr, &spawn);
                        }
                    }
                },
            }
        }

        for _ in 0..info.steps {
            tick += 1;
            // simular cada sesión
            for s in sessions.sessions.values_mut() {
                s.state.step(&world, &s.input, 1.0 / TICK_HZ as f32);
            }
            // simular granadas
            let mut exploded = Vec::new();
            for g in grenades.iter_mut() {
                g.step(1.0 / TICK_HZ as f32);
                if g.should_explode() {
                    g.exploded = true;
                    exploded.push((g.id, g.pos));
                    // daño en radio
                    for s in sessions.sessions.values_mut() {
                        let dist = (s.state.position - g.pos).length();
                        if dist <= Grenade::EXPLOSION_RADIUS {
                            let dmg = 60.0 * (1.0 - dist / Grenade::EXPLOSION_RADIUS);
                            s.state.health = (s.state.health - dmg).max(0.0);
                        }
                    }
                }
            }
            for (id, pos) in exploded {
                let msg = ServerMsg::GrenadeExplode { id, pos };
                for addr in sessions.sessions.keys().copied().collect::<Vec<_>>() {
                    send_msg(&handle.socket, addr, &msg);
                }
                let msg2 = ServerMsg::GrenadeExplosion { id, pos };
                for addr in sessions.sessions.keys().copied().collect::<Vec<_>>() {
                    send_msg(&handle.socket, addr, &msg2);
                }
            }
            grenades.retain(|g| !g.exploded);
            // enviar snapshot
            let players: Vec<NetPlayerState> = sessions.sessions.values().map(|s| NetPlayerState {
                id: s.id,
                pos: s.state.position,
                vel: s.state.velocity,
                yaw: s.input.yaw,
                pitch: s.input.pitch,
                sneaking: s.state.sneaking,
                sprinting: s.input.sprint,
                on_ground: s.state.on_ground,
                eye_height: s.state.eye_height,
                health: s.state.health,
            }).collect();
            let snap = ServerMsg::Snapshot(Snapshot {
                tick,
                server_time: 0.0,
                players,
            });
            for addr in sessions.sessions.keys().copied().collect::<Vec<_>>() {
                send_msg(&handle.socket, addr, &snap);
            }
        }

        // broadcast de descubrimiento LAN cada 2s
        if last_broadcast.elapsed() >= Duration::from_secs(2) {
            last_broadcast = Instant::now();
            let msg = format!("STRIKEFIRE_SERVER {} {}", name, bind_addr.port());
            let _ = handle.socket.send_to(msg.as_bytes(), "255.255.255.255:27016");
        }

        std::thread::sleep(Duration::from_millis(1));
    }
}
