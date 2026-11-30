use crate::physics::input::InputCommand;
use crate::physics::PlayerState as CommonPlayerState;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct PlayerState {
    pub id: u32,
    pub pos: glam::Vec3,
    pub vel: glam::Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub sneaking: bool,
    pub sprinting: bool,
    pub on_ground: bool,
    pub eye_height: f32,
    pub health: f32,
}

impl From<CommonPlayerState> for PlayerState {
    fn from(s: CommonPlayerState) -> Self {
        Self {
            id: 0,
            pos: s.pos,
            vel: s.vel,
            yaw: s.yaw,
            pitch: s.pitch,
            sneaking: s.sneaking,
            sprinting: s.sprinting,
            on_ground: s.on_ground,
            eye_height: s.eye_height,
            health: s.health,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello { name: String, version: u8 },
    Input(InputCommand),
    Ping { t: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
    Welcome { id: u32, tick: u64 },
    Snapshot(Snapshot),
    Pong { t: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub tick: u64,
    pub server_time: f64,
    pub players: Vec<PlayerState>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    Fire { from: u32, origin: glam::Vec3, dir: glam::Vec3 },
    Hit { target: u32, dmg: f32 },
    RoundState { round: u32, state: u8 },
}
