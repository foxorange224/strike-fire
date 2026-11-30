use crate::net::{bind, send_msg, NetEvent};
use crate::session::SessionTable;
use sf_common::protocol::{ClientMsg, ServerMsg, Snapshot, PlayerState as NetPlayerState};
use sf_common::world::World;
use sf_common::physics::PlayerState;
use sf_common::physics::input::InputCommand;
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::consts::TICK_HZ;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

pub fn run(bind_addr: SocketAddr) {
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
    let mut stepper = FixedStepper::new(TICK_HZ, 5);
    let mut last = Instant::now();
    let mut tick: u64 = 0;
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
                },
            }
        }

        for _ in 0..info.steps {
            tick += 1;
            // simular cada sesión
            for s in sessions.sessions.values_mut() {
                s.state.step(&world, &s.input, 1.0 / TICK_HZ as f32);
            }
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
                health: 100.0,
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

        std::thread::sleep(Duration::from_millis(1));
    }
}
