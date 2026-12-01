use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grenade {
    pub id: u32,
    pub pos: Vec3,
    pub vel: Vec3,
    pub fuse: f32,
    pub exploded: bool,
}

impl Grenade {
    pub const GRAVITY: f32 = 20.0;
    pub const FUSE: f32 = 3.0;
    pub const EXPLOSION_RADIUS: f32 = 5.0;

    pub fn new(id: u32, origin: Vec3, dir: Vec3) -> Self {
        Self {
            id,
            pos: origin,
            vel: dir * 12.0 + Vec3::Y * 4.0,
            fuse: Self::FUSE,
            exploded: false,
        }
    }

    pub fn step(&mut self, dt: f32) {
        if self.exploded {
            return;
        }
        self.vel.y -= Self::GRAVITY * dt;
        self.pos += self.vel * dt;
        if self.pos.y < 0.1 {
            self.pos.y = 0.1;
            self.vel.y = 0.0;
            self.vel.x *= 0.85;
            self.vel.z *= 0.85;
        }
        self.fuse -= dt;
    }

    pub fn should_explode(&self) -> bool {
        !self.exploded && self.fuse <= 0.0
    }
}
