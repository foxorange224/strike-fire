use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::physics::Aabb;
use crate::physics::collision::{collect_solids, resolve_axis};
use crate::world::World;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grenade {
    pub id: u32,
    pub pos: Vec3,
    pub vel: Vec3,
    pub fuse: f32,
    pub exploded: bool,
    /// Solo lo usa el cliente para el destello de la explosión. El servidor lo
    /// mantiene a cero; no viaja por la red.
    #[serde(default)]
    pub flash: f32,
}

impl Grenade {
    pub const GRAVITY: f32 = 20.0;
    pub const FUSE: f32 = 3.0;
    pub const EXPLOSION_RADIUS: f32 = 5.0;
    /// Radio de colisión. La granada es una caja pequeña, no un punto: así no
    /// atraviesa paredes al rebotar.
    pub const RADIUS: f32 = 0.14;
    pub const RESTITUTION: f32 = 0.42;
    pub const BOUNCE_FRICTION: f32 = 0.78;
    /// Si cae por debajo de esta altura se considera fuera del mapa y se
    /// elimina sin explotar.
    pub const VOID_Y: f32 = -32.0;

    pub fn new(id: u32, origin: Vec3, dir: Vec3) -> Self {
        Self {
            id,
            pos: origin,
            vel: dir * 12.0 + Vec3::Y * 4.0,
            fuse: Self::FUSE,
            exploded: false,
            flash: 0.0,
        }
    }

    pub fn aabb(&self) -> Aabb {
        Aabb::new(
            self.pos - Vec3::splat(Self::RADIUS),
            self.pos + Vec3::splat(Self::RADIUS),
        )
    }

    /// Avanza la granada. Devuelve `true` solo en el tick en que explota por
    /// la mecha; si se cae fuera del mapa se marca `exploded` sin explosión.
    pub fn step(&mut self, world: &World, dt: f32) -> bool {
        if self.flash > 0.0 {
            self.flash = (self.flash - dt).max(0.0);
        }
        if self.exploded || !dt.is_finite() || dt <= 0.0 {
            return false;
        }

        self.fuse -= dt;
        if self.fuse <= 0.0 {
            self.exploded = true;
            self.flash = 0.5;
            return true;
        }

        self.vel.y -= Self::GRAVITY * dt;

        // Subpasos: con 60 Hz una granada rápida puede recorrer más de un
        // bloque por tick; sin esto atravesaría paredes finas.
        let travel = self.vel.length() * dt;
        let steps = ((travel / 0.20).ceil() as u32).clamp(1, 16);
        let sub_dt = dt / steps as f32;
        for _ in 0..steps {
            self.move_substep(world, sub_dt);
            if self.exploded {
                break;
            }
        }

        if self.pos.y < Self::VOID_Y {
            self.exploded = true;
            self.flash = 0.0;
        }
        false
    }

    fn move_substep(&mut self, world: &World, dt: f32) {
        let displacement = self.vel * dt;
        let start = self.aabb();
        let swept = start.union(start.translated(displacement));
        let mut solids = Vec::with_capacity(24);
        collect_solids(world, swept, &mut solids);

        // Y → X → Z, igual que el jugador. Al chocar se refleja solo el eje
        // afectado y se pierde algo de energía en los otros dos.
        let (dy, hit_y) = resolve_axis(start, displacement.y, 1, &solids, true);
        self.pos.y += dy;
        if hit_y {
            if self.vel.y < -1.0 {
                self.vel.y = -self.vel.y * Self::RESTITUTION;
            } else {
                self.vel.y = 0.0;
            }
            self.vel.x *= Self::BOUNCE_FRICTION;
            self.vel.z *= Self::BOUNCE_FRICTION;
        }

        let aabb = self.aabb();
        let (dx, hit_x) = resolve_axis(aabb, displacement.x, 0, &solids, true);
        self.pos.x += dx;
        if hit_x {
            self.vel.x = if self.vel.x.abs() > 1.0 {
                -self.vel.x * Self::RESTITUTION
            } else {
                0.0
            };
            self.vel.y *= Self::BOUNCE_FRICTION;
            self.vel.z *= Self::BOUNCE_FRICTION;
        }

        let aabb = self.aabb();
        let (dz, hit_z) = resolve_axis(aabb, displacement.z, 2, &solids, true);
        self.pos.z += dz;
        if hit_z {
            self.vel.z = if self.vel.z.abs() > 1.0 {
                -self.vel.z * Self::RESTITUTION
            } else {
                0.0
            };
            self.vel.x *= Self::BOUNCE_FRICTION;
            self.vel.y *= Self::BOUNCE_FRICTION;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;

    #[test]
    fn la_granada_cae_en_el_hueco_y_no_se_queda_en_y_cero() {
        let world = World::test_map();
        let mut grenade = Grenade::new(1, Vec3::new(8.0, 1.0, 4.0), Vec3::ZERO);
        grenade.vel = Vec3::new(0.0, -2.0, 0.0);
        for _ in 0..120 {
            grenade.step(&world, 1.0 / 60.0);
        }
        // El fondo de la fosa está en y = -2.9; la granada debe reposar encima.
        assert!(
            grenade.pos.y > -3.0 && grenade.pos.y < -2.0,
            "y de la granada en la fosa: {}",
            grenade.pos.y
        );
    }

    #[test]
    fn la_granada_rebota_contra_un_bloque_y_no_lo_atraviesa() {
        let world = World::test_map();
        // El cubo de referencia está centrado en (2.5, -2.5), de 1×1.
        let mut grenade = Grenade::new(2, Vec3::new(1.0, 0.5, -2.5), Vec3::X);
        grenade.vel = Vec3::new(8.0, 0.0, 0.0);
        let mut max_x = grenade.pos.x;
        for _ in 0..120 {
            grenade.step(&world, 1.0 / 60.0);
            max_x = max_x.max(grenade.pos.x);
        }
        assert!(
            max_x < 2.0,
            "la granada atravesó el bloque; x máxima: {max_x}"
        );
    }

    #[test]
    fn la_mecha_explota_una_sola_vez() {
        let world = World::test_map();
        let mut grenade = Grenade::new(3, Vec3::new(0.0, 2.0, 8.0), Vec3::ZERO);
        let mut explosions = 0;
        for _ in 0..300 {
            if grenade.step(&world, 1.0 / 60.0) {
                explosions += 1;
            }
        }
        assert_eq!(explosions, 1);
        assert!(grenade.exploded);
    }
}
