use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::physics::Aabb;
use crate::physics::collision::{collect_solids, resolve_axis};
use crate::world::World;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Grenade {
    pub id: u32,
    pub pos: Vec3,
    pub vel: Vec3,
    /// Orientación del cilindro. Se integra con `ang_vel` y solo afecta a la
    /// colisión (extensión orientada) y al render.
    pub rot: Quat,
    /// Velocidad angular en radianes/s, en espacio de mundo.
    pub ang_vel: Vec3,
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
    /// Radio del cilindro. La granada es un cilindro pequeño, no un punto: así
    /// no atraviesa paredes al rebotar.
    pub const RADIUS: f32 = 0.14;
    /// Altura total del cilindro. El render dibuja esta misma altura para que
    /// el modelo y el collider coincidan.
    pub const HEIGHT: f32 = 0.40;
    /// Mitad del segmento de la cápsula que aproxima el cilindro. Los extremos
    /// de la cápsula quedan a `HEIGHT/2 - RADIUS` del centro.
    const CAPSULE_HALF: f32 = Self::HEIGHT * 0.5 - Self::RADIUS;
    pub const RESTITUTION: f32 = 0.42;
    pub const BOUNCE_FRICTION: f32 = 0.78;
    /// Amortiguación angular en el aire (1/s). Baja: la granada conserva el
    /// giro que traía al salir de la mano.
    const ANGULAR_DAMPING: f32 = 0.7;
    /// Amortiguación angular extra al tocar una superficie.
    const CONTACT_ANGULAR_DAMPING: f32 = 6.0;
    /// Si cae por debajo de esta altura se considera fuera del mapa y se
    /// elimina sin explotar.
    pub const VOID_Y: f32 = -32.0;

    pub fn new(id: u32, origin: Vec3, dir: Vec3) -> Self {
        // Giro inicial determinista a partir del id y de la dirección: el
        // servidor y los clientes simulan la misma rotación sin enviarla.
        let seed = id as f32 * 0.37;
        let mut axis = dir.cross(Vec3::Y) + Vec3::new(seed.sin(), 0.65, seed.cos()) * 0.45;
        if axis.length_squared() < 1e-6 {
            axis = Vec3::X;
        }
        let axis = axis.normalize();
        let spin = 5.0 + (id % 7) as f32 * 1.7;
        let rot = Quat::from_scaled_axis(axis * (seed.cos() * 1.5));
        Self {
            id,
            pos: origin,
            vel: dir * 12.0 + Vec3::Y * 4.0,
            rot,
            ang_vel: axis * spin,
            fuse: Self::FUSE,
            exploded: false,
            flash: 0.0,
        }
    }

    /// Extremos del segmento de la cápsula orientada, en espacio de mundo.
    fn capsule(&self) -> (Vec3, Vec3) {
        let half = self.rot * Vec3::Y * Self::CAPSULE_HALF;
        (self.pos - half, self.pos + half)
    }

    /// Caja envolvente de la cápsula orientada. Se recalcula con la rotación:
    /// así el cilindro tumbado ocupa más a lo ancho y menos a lo alto.
    pub fn aabb(&self) -> Aabb {
        let (a, b) = self.capsule();
        Aabb::new(
            a.min(b) - Vec3::splat(Self::RADIUS),
            a.max(b) + Vec3::splat(Self::RADIUS),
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
        // bloque por tick; sin esto atravesaría paredes finas. El límite baja a
        // 0.12 bloques porque el collider ahora es más pequeño.
        let travel = self.vel.length() * dt;
        let steps = ((travel / 0.12).ceil() as u32).clamp(1, 16);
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
        // Rotación primero: la caja envolvente de este subpaso ya corresponde a
        // la orientación nueva.
        self.integrate_rotation(dt);

        let displacement = self.vel * dt;
        let start = self.aabb();
        let swept = start.union(start.translated(displacement));
        let mut solids = Vec::with_capacity(24);
        collect_solids(world, swept, &mut solids);

        // La rotación puede haber metido la caja más de COLLISION_EPSILON en
        // un sólido. Sin sacarla antes, `swept_gap` ignoraría el piso en el
        // barrido de abajo y la granada lo atravesaría.
        self.resolve_penetration(&solids);
        let start = self.aabb();

        // Y → X → Z, igual que el jugador. Al chocar se refleja solo el eje
        // afectado y se pierde algo de energía en los otros dos.
        let (dy, hit_y) = resolve_axis(start, displacement.y, 1, &solids, true);
        self.pos.y += dy;
        if hit_y {
            let landing = displacement.y < 0.0;
            if self.vel.y < -1.0 {
                self.vel.y = -self.vel.y * Self::RESTITUTION;
            } else {
                self.vel.y = 0.0;
            }
            self.vel.x *= Self::BOUNCE_FRICTION;
            self.vel.z *= Self::BOUNCE_FRICTION;
            self.contact_spin(if landing { Vec3::Y } else { Vec3::NEG_Y }, dt);
            if landing {
                // Un cilindro tumbado puede dejar la caja unos milímetros
                // dentro del suelo. Si no se saca, el siguiente tick ve un
                // hueco positivo y la granada atraviesa el piso. Se corrige
                // contra la superficie más alta que tenga debajo.
                let aabb = self.aabb();
                let surface = solids
                    .iter()
                    .filter(|solid| solid.max.y <= start.max.y + 1e-3)
                    .filter(|solid| aabb.overlaps_other_axes(**solid, 1))
                    .map(|solid| solid.max.y)
                    .fold(f32::NEG_INFINITY, f32::max);
                if surface.is_finite() && aabb.min.y < surface {
                    self.pos.y += surface - aabb.min.y;
                }

                // Rodadura: la velocidad angular se acopla al avance horizontal
                // mientras toca el suelo. Es lo que hace que ruede en vez de
                // deslizarse como una caja.
                let rolling = self.vel.cross(Vec3::Y) / Self::RADIUS;
                self.ang_vel = self.ang_vel.lerp(rolling, 0.55);
            }
        }

        let aabb = self.aabb();
        let (dx, hit_x) = resolve_axis(aabb, displacement.x, 0, &solids, true);
        self.pos.x += dx;
        if hit_x {
            let normal = if displacement.x > 0.0 {
                Vec3::NEG_X
            } else {
                Vec3::X
            };
            self.vel.x = if self.vel.x.abs() > 1.0 {
                -self.vel.x * Self::RESTITUTION
            } else {
                0.0
            };
            self.vel.y *= Self::BOUNCE_FRICTION;
            self.vel.z *= Self::BOUNCE_FRICTION;
            self.contact_spin(normal, dt);
        }

        let aabb = self.aabb();
        let (dz, hit_z) = resolve_axis(aabb, displacement.z, 2, &solids, true);
        self.pos.z += dz;
        if hit_z {
            let normal = if displacement.z > 0.0 {
                Vec3::NEG_Z
            } else {
                Vec3::Z
            };
            self.vel.z = if self.vel.z.abs() > 1.0 {
                -self.vel.z * Self::RESTITUTION
            } else {
                0.0
            };
            self.vel.x *= Self::BOUNCE_FRICTION;
            self.vel.y *= Self::BOUNCE_FRICTION;
            self.contact_spin(normal, dt);
        }
    }

    /// Empuja la granada fuera de cualquier sólido en el que haya quedado
    /// penetrada tras girar.
    ///
    /// La caja envolvente de la cápsula cambia con la rotación y puede meterse
    /// más de `COLLISION_EPSILON` en el piso aunque no haya movimiento.
    /// `swept_gap` solo tolera esa holgura, así que una penetración mayor
    /// haría que el siguiente barrido ignorase el sólido y la granada lo
    /// atravesase. Se empuja por el eje de menor penetración, que en el caso
    /// típico es el vertical (la punta del cilindro que se hunde al tumbarse).
    fn resolve_penetration(&mut self, solids: &[Aabb]) {
        for _ in 0..4 {
            let aabb = self.aabb();
            let mut best: Option<(usize, f32, Vec3)> = None;
            for solid in solids {
                if !aabb.intersects(*solid) {
                    continue;
                }
                let overlaps = [
                    (aabb.max.x - solid.min.x).min(solid.max.x - aabb.min.x),
                    (aabb.max.y - solid.min.y).min(solid.max.y - aabb.min.y),
                    (aabb.max.z - solid.min.z).min(solid.max.z - aabb.min.z),
                ];
                for (axis, depth) in overlaps.into_iter().enumerate() {
                    if depth <= 0.0 {
                        continue;
                    }
                    if best.is_none_or(|(_, current, _)| depth < current) {
                        best = Some((axis, depth, (solid.min + solid.max) * 0.5));
                    }
                }
            }
            let Some((axis, depth, center)) = best else {
                break;
            };
            // Se empuja hacia el lado del centro del sólido en el que está la
            // granada, que es por donde hay espacio libre.
            let sign = match axis {
                0 => f32::from(self.pos.x >= center.x) * 2.0 - 1.0,
                1 => f32::from(self.pos.y >= center.y) * 2.0 - 1.0,
                _ => f32::from(self.pos.z >= center.z) * 2.0 - 1.0,
            };
            let mut delta = Vec3::ZERO;
            match axis {
                0 => delta.x = sign * depth,
                1 => delta.y = sign * depth,
                _ => delta.z = sign * depth,
            }
            self.pos += delta;
        }
    }

    fn integrate_rotation(&mut self, dt: f32) {
        if !self.ang_vel.is_finite() {
            self.ang_vel = Vec3::ZERO;
        }
        let speed = self.ang_vel.length();
        if speed > 1e-5 {
            let delta = self.ang_vel * dt;
            self.rot = (Quat::from_scaled_axis(delta) * self.rot).normalize();
        }
        self.ang_vel *= (-Self::ANGULAR_DAMPING * dt).exp();
    }

    /// Convierte parte del movimiento del impacto en giro. Se usa la normal de
    /// la superficie y la velocidad tangente: el resultado es estable y no
    /// necesita el punto exacto de contacto.
    fn contact_spin(&mut self, normal: Vec3, dt: f32) {
        let tangent = self.vel - normal * self.vel.dot(normal);
        let spin = normal.cross(tangent) / Self::RADIUS * 0.35;
        self.ang_vel = self.ang_vel * 0.75 + spin;
        self.ang_vel *= (-Self::CONTACT_ANGULAR_DAMPING * dt).exp();
        let max = 40.0;
        if self.ang_vel.length_squared() > max * max {
            self.ang_vel = self.ang_vel.normalize() * max;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;
    use glam::Vec2;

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

    #[test]
    fn la_granada_gira_en_el_aire_sin_perder_la_normalizacion() {
        let world = World::test_map();
        let mut grenade = Grenade::new(4, Vec3::new(0.0, 4.0, 8.0), Vec3::Z);
        let before = grenade.rot;
        for _ in 0..20 {
            grenade.step(&world, 1.0 / 60.0);
        }
        assert!(
            before.angle_between(grenade.rot) > 0.05,
            "la granada no giró"
        );
        assert!(
            (grenade.rot.length() - 1.0).abs() < 1e-4,
            "la rotación dejó de ser un cuaternión unitario"
        );
    }

    #[test]
    fn el_collider_sigue_la_orientacion_del_cilindro() {
        let mut grenade = Grenade::new(5, Vec3::ZERO, Vec3::Z);
        grenade.rot = Quat::IDENTITY;
        let upright = grenade.aabb();
        grenade.rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let lying = grenade.aabb();
        assert!(
            lying.max.x - lying.min.x > upright.max.x - upright.min.x + 0.05,
            "el cilindro tumbado debería ser más ancho"
        );
        assert!(
            lying.max.y - lying.min.y < upright.max.y - upright.min.y,
            "el cilindro tumbado debería ser más bajo"
        );
    }

    #[test]
    fn la_granada_no_atraviesa_el_piso_en_un_lanzamiento_horizontal() {
        let world = World::test_map();
        // Lanzamiento horizontal desde (0, 1.6, 8) hacia +X: al girar, la caja
        // envolvente de la cápsula se mete más de COLLISION_EPSILON en el piso
        // y, sin depenetración, el barrido la ignora y cae al vacío.
        let mut grenade = Grenade::new(7, Vec3::new(0.0, 1.6, 8.0), Vec3::X);
        for tick in 0..200 {
            grenade.step(&world, 1.0 / 60.0);
            assert!(
                grenade.pos.y > -1.0,
                "la granada atravesó el piso en el tick {tick}: y = {}, x = {}",
                grenade.pos.y,
                grenade.pos.x
            );
            if grenade.exploded {
                break;
            }
        }
    }

    #[test]
    fn la_granada_no_atraviesa_el_piso_con_un_paso_grande() {
        let world = World::test_map();
        // dt = 0.1 (10 Hz): el subpaso es mayor y la penetración por giro más
        // probable; no debe poder colarse por el piso.
        let mut grenade = Grenade::new(7, Vec3::new(0.0, 1.6, 8.0), Vec3::X);
        for tick in 0..60 {
            grenade.step(&world, 0.1);
            assert!(
                grenade.pos.y > -1.0,
                "la granada atravesó el piso en el tick {tick}: y = {}, x = {}",
                grenade.pos.y,
                grenade.pos.x
            );
            if grenade.exploded {
                break;
            }
        }
    }

    #[test]
    fn la_granada_no_atraviesa_el_piso_en_un_barrido_de_direcciones() {
        let world = World::test_map();
        let origin = Vec3::new(0.0, 1.6, 8.0);
        // Barrido compacto de direcciones horizontales y en picado a 60 Hz.
        for yaw_deg in (-180..=180).step_by(15) {
            for pitch_deg in [-60, -30, 0, 30] {
                let yaw = (yaw_deg as f32).to_radians();
                let pitch = (pitch_deg as f32).to_radians();
                let dir = Vec3::new(
                    yaw.sin() * pitch.cos(),
                    pitch.sin(),
                    -yaw.cos() * pitch.cos(),
                );
                let mut grenade = Grenade::new(7, origin, dir);
                for tick in 0..200 {
                    grenade.step(&world, 1.0 / 60.0);
                    // Solo cuenta caer al vacío fuera de la fosa: la fosa es un
                    // hueco intencionado y sus baldosas no están en `solids`.
                    let p = Vec2::new(grenade.pos.x, grenade.pos.z);
                    let over_floor = p.x >= world.floor.min.x
                        && p.x <= world.floor.max.x
                        && p.y >= world.floor.min.y
                        && p.y <= world.floor.max.y;
                    if grenade.pos.y < -1.0 && !world.is_hole(p) && over_floor {
                        panic!(
                            "la granada atravesó el piso (yaw={yaw_deg}, pitch={pitch_deg}, tick={tick}): y = {}, pos = {:?}",
                            grenade.pos.y, grenade.pos
                        );
                    }
                    if grenade.exploded {
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn la_granada_no_atraviesa_el_piso_al_quedar_tumbada() {
        let world = World::test_map();
        // Lanzamiento casi vertical: el cilindro aterriza tumbado y su caja
        // puede quedar unos milímetros dentro del piso. Antes se colaba y
        // terminaba en el vacío sin explotar.
        let mut grenade = Grenade::new(
            6,
            Vec3::new(0.0, 1.32, 8.0),
            Vec3::new(0.0, -0.9998, -0.017),
        );
        let mut exploded = false;
        for _ in 0..240 {
            if grenade.step(&world, 1.0 / 60.0) {
                exploded = true;
                break;
            }
            assert!(
                grenade.pos.y > -1.0,
                "la granada atravesó el piso: y = {}",
                grenade.pos.y
            );
        }
        assert!(exploded, "la granada no llegó a explotar");
    }
}
