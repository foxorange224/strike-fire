use std::collections::HashMap;
use std::net::SocketAddr;

#[derive(Clone, Debug)]
pub struct Session {
    pub id: u32,
    pub addr: SocketAddr,
    pub name: String,
    pub last_input_seq: u32,
    pub state: sf_common::physics::PlayerState,
    pub input: sf_common::physics::input::InputCommand,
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

    pub fn get_or_create(&mut self, addr: SocketAddr) -> u32 {
        if let Some(s) = self.sessions.get(&addr) {
            return s.id;
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut st = sf_common::physics::PlayerState::new(glam::Vec3::new(0.0, 1.0, (id as f32) * 2.0));
        self.sessions.insert(
            addr,
            Session {
                id,
                addr,
                name: format!("p{}", id),
                last_input_seq: 0,
                state: st,
                input: sf_common::physics::input::InputCommand::default(),
            },
        );
        id
    }
}
