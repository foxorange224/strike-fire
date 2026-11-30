use crate::net::{bind, send_msg, NetEvent};
use crate::session::SessionTable;
use sf_common::{ClientMsg, ServerMsg, Snapshot, World, Tuning, FixedStepper, TICK_HZ};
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
    let tuning = Tuning::default();
    let mut sessions = SessionTable::new();
    let mut stepper = FixedStepper::new(TICK_HZ);
    let mut last = Instant::now();
    let mut tick: u64 = 0;
    loop {
        // drain net events
        while let Ok(ev) = handle.rx.try_recv() {
            match ev {
                NetEvent::Packet { from, msg } => match msg {
                    ClientMsg::Hello { name, version: _ } => {
                        let id = sessions.get_or_create(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            s.name = name;
                            let _ = id;
                        }
                    }
                    ClientMsg::Input(inp) => {
                        sessions.get_or_create(from);
                        if let Some(s) = sessions.sessions.get_mut(&from) {
                            if inp.seq > s.last_input_seq {
                                s.last_input_seq = inp.seq;
                                s.input = inp;
                            }
                        }
                    }
                    ClientMsg::Ping { t } => {
                        send_msg(&handle.socket, from, &ServerMsg::Pong { t });
                    }
                },
            }
        }

        let now = Instant::now();
        let frame_dt = (now - last).as_secs_f32().min(0.25);
        last = now;
        let n = stepper.advance(frame_dt);
        for _ in 0..n {
            tick += 1;
            // step each player
            let addrs: Vec<SocketAddr> = sessions.sessions.keys().copied().collect();
            for addr in addrs {
                let (state, input) = {
                    let s = sessions.sessions.get(&addr).unwrap();
                    (s.state, s.input)
                };
                let mut st = state;
                let mut cmd = input;
                cmd.tick = tick;
                st.step(&cmd, &world, stepper.step_dt, &tuning);
                if let Some(s) = sessions.sessions.get_mut(&addr) {
                    s.state = st;
                }
            }
            // broadcast snapshot
            let players: Vec<sf_common::protocol::PlayerState> = sessions
                .sessions
                .values()
                .map(|s| {
                    let mut p: sf_common::protocol::PlayerState = s.state.into();
                    p.id = s.id;
                    p
                })
                .collect();
            let snap = ServerMsg::Snapshot(Snapshot {
                tick,
                server_time: tick as f64 / TICK_HZ as f64,
                players,
            });
            let addrs2: Vec<SocketAddr> = sessions.sessions.keys().copied().collect();
            for addr in addrs2 {
                send_msg(&handle.socket, addr, &snap);
            }
        }

        if n == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
