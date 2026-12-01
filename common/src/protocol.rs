use crate::physics::input::InputCommand;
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


#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello { name: String, version: u8 },
    Input(InputCommand),
    Ping { t: u64 },
    MeleeAttack { origin: glam::Vec3, dir: glam::Vec3 },
    ThrowGrenade { origin: glam::Vec3, dir: glam::Vec3 },
    GrenadeThrow { origin: glam::Vec3, dir: glam::Vec3 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
    Welcome { id: u32, tick: u64 },
    Snapshot(Snapshot),
    Pong { t: u64 },
    MeleeHit { target: u32, dmg: f32 },
    GrenadeSpawn { id: u32, origin: glam::Vec3, dir: glam::Vec3 },
    GrenadeExplode { id: u32, pos: glam::Vec3 },
    GrenadeExplosion { id: u32, pos: glam::Vec3 },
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
