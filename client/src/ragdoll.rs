//! Ragdoll visual del cliente.
//!
//! La muerte sigue siendo autoritativa del servidor: aquí solo se simula el
//! cuerpo que cae. Siete partículas (cabeza, pecho, pelvis, dos manos y dos
//! pies) con masas distintas se mantienen unidas por restricciones de
//! distancia; el impulso de muerte se aplica únicamente a la zona impactada y
//! arrastra al resto. El resultado se convierte en una matriz por parte para
//! que el renderer dibuje el mismo modelo de siempre, pero articulado.

use glam::{Mat4, Quat, Vec2, Vec3};
use sf_common::combat::HitZone;
use sf_common::consts::PLAYER_EYE_HEIGHT;
use sf_common::protocol::DeathInfo;
use sf_common::world::World;

use crate::render::player::{MODEL_SCALE, RagdollPose, ragdoll_part_matrix};

const HEAD: usize = 0;
const CHEST: usize = 1;
const PELVIS: usize = 2;
const LEFT_HAND: usize = 3;
const RIGHT_HAND: usize = 4;
const LEFT_FOOT: usize = 5;
const RIGHT_FOOT: usize = 6;
const PARTICLE_COUNT: usize = 7;

/// Gravedad visual del ragdoll (bloques/s²). Algo menor que la del jugador
/// para que las partes no se claven en el suelo entre pasos.
const RAGDOLL_GRAVITY: f32 = 24.0;
/// Amortiguación por paso; el cuerpo pierde energía al rebotar y al rozar.
const RAGDOLL_DAMPING: f32 = 0.995;
/// Paso fijo de la simulación. Así el ragdoll cae a la misma velocidad a 60,
/// 144 o 30 FPS; el acumulador reparte los frames largos.
const FIXED_DT: f32 = 1.0 / 120.0;
/// Tope de pasos por frame para no entrar en espiral si el juego se congela.
const MAX_STEPS_PER_FRAME: usize = 8;
/// Iteraciones de restricciones + colisión por paso.
const SOLVER_ITERATIONS: usize = 4;

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: Vec3,
    prev: Vec3,
    inv_mass: f32,
    radius: f32,
}

#[derive(Clone, Copy, Debug)]
struct Constraint {
    a: usize,
    b: usize,
    rest: f32,
    stiffness: f32,
}

/// Distancias iniciales del esqueleto, en bloques. Las de los brazos y piernas
/// salen de la geometría del modelo (píxeles × `MODEL_SCALE`); las cruzadas
/// evitan que el cuerpo se doble como una silla.
const CONSTRAINTS: [Constraint; 9] = [
    Constraint {
        a: PELVIS,
        b: CHEST,
        rest: 8.0 * MODEL_SCALE,
        stiffness: 1.0,
    },
    Constraint {
        a: CHEST,
        b: HEAD,
        rest: 7.0 * MODEL_SCALE,
        stiffness: 1.0,
    },
    Constraint {
        a: CHEST,
        b: LEFT_HAND,
        rest: 11.66 * MODEL_SCALE,
        stiffness: 0.9,
    },
    Constraint {
        a: CHEST,
        b: RIGHT_HAND,
        rest: 11.66 * MODEL_SCALE,
        stiffness: 0.9,
    },
    Constraint {
        a: PELVIS,
        b: LEFT_FOOT,
        rest: 10.2 * MODEL_SCALE,
        stiffness: 1.0,
    },
    Constraint {
        a: PELVIS,
        b: RIGHT_FOOT,
        rest: 10.2 * MODEL_SCALE,
        stiffness: 1.0,
    },
    Constraint {
        a: CHEST,
        b: LEFT_FOOT,
        rest: 18.1 * MODEL_SCALE,
        stiffness: 0.35,
    },
    Constraint {
        a: CHEST,
        b: RIGHT_FOOT,
        rest: 18.1 * MODEL_SCALE,
        stiffness: 0.35,
    },
    Constraint {
        a: PELVIS,
        b: HEAD,
        rest: 15.0 * MODEL_SCALE,
        stiffness: 0.35,
    },
];

/// ¿El par ya está unido por una restricción? Esos pares no deben colisionar
/// como esferas: la restricción ya define su distancia.
fn constrained_pair(a: usize, b: usize) -> bool {
    CONSTRAINTS.iter().any(|constraint| {
        (constraint.a == a && constraint.b == b) || (constraint.a == b && constraint.b == a)
    })
}

pub struct Ragdoll {
    particles: [Particle; PARTICLE_COUNT],
    /// Guiñada inicial: da una referencia estable para separar izquierda y
    /// derecha cuando el cuerpo todavía está de pie.
    yaw: f32,
    /// Tiempo sobrante que aún no llega a un paso fijo.
    accumulator: f32,
    /// Edad de la simulación, para pruebas y depuración.
    age: f32,
}

impl Ragdoll {
    /// Construye el ragdoll en la pose de pie del jugador y aplica el impulso
    /// de muerte solo a la partícula de la zona impactada.
    pub fn from_death(feet: Vec3, yaw_deg: f32, eye_height: f32, info: DeathInfo) -> Self {
        let yaw = yaw_deg.to_radians();
        let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
        let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
        // Agachado, el modelo se comprime en Y; las cajas de impacto usan el
        // mismo criterio, así que el ragdoll arranca desde una pose coherente.
        let crouch = (eye_height / PLAYER_EYE_HEIGHT).clamp(0.70, 1.0);
        let point = |x_px: f32, y_px: f32, z_px: f32| {
            feet + right * (x_px * MODEL_SCALE)
                + Vec3::Y * (y_px * MODEL_SCALE * crouch)
                + forward * (z_px * MODEL_SCALE)
        };

        let mut particles = [
            Particle {
                pos: point(0.0, 27.0, 0.0),
                prev: point(0.0, 27.0, 0.0),
                inv_mass: 1.0 / 5.0,
                radius: 0.22,
            },
            Particle {
                pos: point(0.0, 20.0, 0.0),
                prev: point(0.0, 20.0, 0.0),
                inv_mass: 1.0 / 24.0,
                radius: 0.24,
            },
            Particle {
                pos: point(0.0, 12.0, 0.0),
                prev: point(0.0, 12.0, 0.0),
                inv_mass: 1.0 / 16.0,
                radius: 0.22,
            },
            Particle {
                pos: point(-6.0, 10.0, 0.0),
                prev: point(-6.0, 10.0, 0.0),
                inv_mass: 1.0 / 3.0,
                radius: 0.09,
            },
            Particle {
                pos: point(6.0, 10.0, 0.0),
                prev: point(6.0, 10.0, 0.0),
                inv_mass: 1.0 / 3.0,
                radius: 0.09,
            },
            Particle {
                pos: point(-2.0, 2.0, 0.0),
                prev: point(-2.0, 2.0, 0.0),
                inv_mass: 1.0 / 9.0,
                radius: 0.10,
            },
            Particle {
                pos: point(2.0, 2.0, 0.0),
                prev: point(2.0, 2.0, 0.0),
                inv_mass: 1.0 / 9.0,
                radius: 0.10,
            },
        ];

        // El impulso solo toca la zona golpeada. En Verlet la velocidad es
        // `pos - prev`, así que basta con retrasar `prev` en `v·dt`.
        let target = match info.zone {
            HitZone::Head => HEAD,
            HitZone::Torso => CHEST,
            HitZone::LeftArm => LEFT_HAND,
            HitZone::RightArm => RIGHT_HAND,
            HitZone::LeftLeg => LEFT_FOOT,
            HitZone::RightLeg => RIGHT_FOOT,
        };
        let impulse = if info.impulse.is_finite() {
            info.impulse
        } else {
            Vec3::ZERO
        };
        particles[target].prev = particles[target].pos - impulse * FIXED_DT;

        // Pequeño desequilibrio inicial: sin él el cuerpo se desplomaría
        // verticalmente sobre sí mismo en vez de volcar. La cabeza y el pecho
        // salen hacia un lado y los pies hacia el contrario.
        let tip = right * 0.9 * FIXED_DT;
        particles[HEAD].prev -= tip;
        particles[CHEST].prev -= tip * 0.6;
        particles[LEFT_FOOT].prev += tip * 0.25;
        particles[RIGHT_FOOT].prev += tip * 0.25;

        Self {
            particles,
            yaw,
            accumulator: 0.0,
            age: 0.0,
        }
    }

    /// Avanza la simulación. `dt` se acota para que un frame largo no haga
    /// explotar las restricciones; la cámara y el HUD no dependen de esto.
    pub fn step(&mut self, world: &World, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 {
            return;
        }
        self.age += dt;
        self.accumulator = (self.accumulator + dt).min(FIXED_DT * MAX_STEPS_PER_FRAME as f32);
        while self.accumulator >= FIXED_DT {
            self.accumulator -= FIXED_DT;
            self.integrate(FIXED_DT);
            for _ in 0..SOLVER_ITERATIONS {
                self.solve_constraints();
                self.collide(world);
                self.collide_particles();
            }
        }
    }

    fn integrate(&mut self, dt: f32) {
        let gravity = Vec3::NEG_Y * RAGDOLL_GRAVITY * dt * dt;
        for particle in &mut self.particles {
            let velocity = (particle.pos - particle.prev) * RAGDOLL_DAMPING;
            particle.prev = particle.pos;
            particle.pos += velocity + gravity;
        }
    }

    fn solve_constraints(&mut self) {
        for constraint in CONSTRAINTS {
            let a = &self.particles[constraint.a];
            let b = &self.particles[constraint.b];
            let delta = b.pos - a.pos;
            let distance = delta.length();
            if distance < 1e-5 {
                continue;
            }
            let total = a.inv_mass + b.inv_mass;
            if total <= 0.0 {
                continue;
            }
            let inv_a = a.inv_mass;
            let inv_b = b.inv_mass;
            let correction =
                delta * ((distance - constraint.rest) / distance) * constraint.stiffness;
            self.particles[constraint.a].pos += correction * (inv_a / total);
            self.particles[constraint.b].pos -= correction * (inv_b / total);
        }
    }

    /// Colisión de cada partícula contra el suelo y los bloques. Es una
    /// resolución de posición con un pequeño rebote; suficiente para que el
    /// cuerpo ruede y se apoye sin atravesar el mapa.
    fn collide(&mut self, world: &World) {
        for particle in &mut self.particles {
            let ground = if world.is_hole(Vec2::new(particle.pos.x, particle.pos.z)) {
                -2.88
            } else {
                0.0
            };
            let floor = ground + particle.radius;
            if particle.pos.y < floor {
                let vy = particle.pos.y - particle.prev.y;
                particle.pos.y = floor;
                particle.prev.y = particle.pos.y + vy * 0.18;
                // Rozamiento horizontal al tocar el suelo.
                particle.prev.x = particle.pos.x - (particle.pos.x - particle.prev.x) * 0.55;
                particle.prev.z = particle.pos.z - (particle.pos.z - particle.prev.z) * 0.55;
            }

            for block in &world.blocks {
                let min = block.min - Vec3::splat(particle.radius);
                let max = block.max + Vec3::splat(particle.radius);
                if particle.pos.x <= min.x
                    || particle.pos.x >= max.x
                    || particle.pos.y <= min.y
                    || particle.pos.y >= max.y
                    || particle.pos.z <= min.z
                    || particle.pos.z >= max.z
                {
                    continue;
                }
                let penetrations = [
                    particle.pos.x - min.x,
                    max.x - particle.pos.x,
                    particle.pos.y - min.y,
                    max.y - particle.pos.y,
                    particle.pos.z - min.z,
                    max.z - particle.pos.z,
                ];
                let (axis, _) = penetrations
                    .iter()
                    .enumerate()
                    .min_by(|a, b| a.1.total_cmp(b.1))
                    .unwrap();
                match axis {
                    0 => {
                        particle.pos.x = min.x;
                        particle.prev.x = particle.pos.x;
                    }
                    1 => {
                        particle.pos.x = max.x;
                        particle.prev.x = particle.pos.x;
                    }
                    2 => {
                        particle.pos.y = min.y;
                        particle.prev.y = particle.pos.y;
                    }
                    3 => {
                        particle.pos.y = max.y;
                        particle.prev.y = particle.pos.y;
                    }
                    4 => {
                        particle.pos.z = min.z;
                        particle.prev.z = particle.pos.z;
                    }
                    _ => {
                        particle.pos.z = max.z;
                        particle.prev.z = particle.pos.z;
                    }
                }
            }
        }
    }

    /// Colisión entre partes del mismo ragdoll. Se modelan como esferas con
    /// los radios de cada partícula; los pares unidos por una restricción se
    /// omiten para no pelear con el esqueleto. Mover `pos` y `prev` a la vez
    /// conserva la velocidad de Verlet y evita que la corrección inyecte
    /// energía.
    fn collide_particles(&mut self) {
        for i in 0..PARTICLE_COUNT {
            for j in (i + 1)..PARTICLE_COUNT {
                if constrained_pair(i, j) {
                    continue;
                }
                let a = self.particles[i];
                let b = self.particles[j];
                let delta = b.pos - a.pos;
                let distance = delta.length();
                let min_distance = a.radius + b.radius;
                if distance >= min_distance {
                    continue;
                }
                let total = a.inv_mass + b.inv_mass;
                if total <= 0.0 {
                    continue;
                }
                let normal = if distance > 1e-6 {
                    delta / distance
                } else {
                    Vec3::X
                };
                let correction = normal * (min_distance - distance);
                let move_a = correction * (a.inv_mass / total);
                let move_b = correction * (b.inv_mass / total);
                self.particles[i].pos -= move_a;
                self.particles[i].prev -= move_a;
                self.particles[j].pos += move_b;
                self.particles[j].prev += move_b;
            }
        }
    }

    /// Convierte las partículas en una matriz por parte del modelo. Las
    /// matrices ya están en espacio de mundo: el renderer las usa directamente.
    pub fn pose(&self) -> RagdollPose {
        let head = self.particles[HEAD].pos;
        let chest = self.particles[CHEST].pos;
        let pelvis = self.particles[PELVIS].pos;
        let left_hand = self.particles[LEFT_HAND].pos;
        let right_hand = self.particles[RIGHT_HAND].pos;
        let left_foot = self.particles[LEFT_FOOT].pos;
        let right_foot = self.particles[RIGHT_FOOT].pos;

        let up = (chest - pelvis).normalize_or_zero();
        let up = if up.length_squared() < 0.5 {
            Vec3::Y
        } else {
            up
        };
        // Referencia lateral inicial, proyectada para que siga siendo
        // perpendicular al torso cuando el cuerpo se tumba.
        let mut right = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        right = (right - up * right.dot(up)).normalize_or_zero();
        if right.length_squared() < 0.5 {
            right = Vec3::X;
        }

        let torso_center = pelvis + up * (6.0 * MODEL_SCALE);
        let right_shoulder = chest + right * (2.0 * MODEL_SCALE) + up * (2.0 * MODEL_SCALE);
        let left_shoulder = chest - right * (2.0 * MODEL_SCALE) + up * (2.0 * MODEL_SCALE);
        let right_hip = pelvis + right * (2.0 * MODEL_SCALE);
        let left_hip = pelvis - right * (2.0 * MODEL_SCALE);

        let mut parts = [Mat4::IDENTITY; 6];
        parts[0] = ragdoll_part_matrix(0, head, rotation_from_y(head - chest));
        parts[1] = ragdoll_part_matrix(1, torso_center, rotation_from_y(up));
        parts[2] = ragdoll_part_matrix(
            2,
            (right_shoulder + right_hand) * 0.5,
            rotation_from_y(right_shoulder - right_hand),
        );
        parts[3] = ragdoll_part_matrix(
            3,
            (left_shoulder + left_hand) * 0.5,
            rotation_from_y(left_shoulder - left_hand),
        );
        parts[4] = ragdoll_part_matrix(
            4,
            right_hip + (right_foot - right_hip) * 0.6,
            rotation_from_y(right_hip - right_foot),
        );
        parts[5] = ragdoll_part_matrix(
            5,
            left_hip + (left_foot - left_hip) * 0.6,
            rotation_from_y(left_hip - left_foot),
        );
        RagdollPose { parts }
    }
}

fn rotation_from_y(direction: Vec3) -> Mat4 {
    let direction = direction.normalize_or_zero();
    if direction.length_squared() < 0.5 {
        Mat4::IDENTITY
    } else {
        Mat4::from_quat(Quat::from_rotation_arc(Vec3::Y, direction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn death(zone: HitZone, impulse: Vec3) -> DeathInfo {
        DeathInfo { zone, impulse }
    }

    #[test]
    fn la_gravedad_hace_caer_el_cuerpo_sin_atravesar_el_suelo() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 3.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        let head_before = ragdoll.particles[HEAD].pos;
        for _ in 0..180 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        assert!(ragdoll.particles[HEAD].pos.y < head_before.y - 0.5);
        for particle in &ragdoll.particles {
            assert!(
                particle.pos.y > -0.3,
                "partícula atravesó el suelo: {:?}",
                particle.pos
            );
        }
    }

    #[test]
    fn el_impulso_en_la_cabeza_mueve_primero_la_cabeza() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Head, Vec3::new(0.0, 0.0, -10.0)),
        );
        let head_before = ragdoll.particles[HEAD].pos;
        let pelvis_before = ragdoll.particles[PELVIS].pos;
        for _ in 0..10 {
            ragdoll.step(&world, 1.0 / 120.0);
        }
        let head_moved = (ragdoll.particles[HEAD].pos - head_before).length();
        let pelvis_moved = (ragdoll.particles[PELVIS].pos - pelvis_before).length();
        assert!(
            ragdoll.particles[HEAD].pos.z < head_before.z - 0.1,
            "la cabeza no salió hacia -Z"
        );
        assert!(
            head_moved > pelvis_moved,
            "la cabeza ({head_moved:.3}) debería moverse más que la pelvis ({pelvis_moved:.3})"
        );
    }

    #[test]
    fn las_partes_quedan_sobre_el_suelo_al_reposar() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::new(2.0, 1.0, 0.0)),
        );
        for _ in 0..300 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        for particle in &ragdoll.particles {
            assert!(
                particle.pos.y > -0.25 && particle.pos.y < 1.0,
                "pose de reposo rara: {:?}",
                particle.pos
            );
        }
    }

    #[test]
    fn el_resultado_no_depende_de_los_fps() {
        let world = World::test_map();
        let mut at_60 = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Head, Vec3::new(0.0, 1.0, -6.0)),
        );
        let mut at_144 = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Head, Vec3::new(0.0, 1.0, -6.0)),
        );
        for _ in 0..180 {
            at_60.step(&world, 1.0 / 60.0);
        }
        for _ in 0..432 {
            at_144.step(&world, 1.0 / 144.0);
        }
        let difference = (at_60.particles[HEAD].pos - at_144.particles[HEAD].pos).length();
        assert!(
            difference < 0.05,
            "el ragdoll cambió con los FPS: {difference:.3}"
        );
    }

    #[test]
    fn las_partes_no_restringidas_no_se_solapan() {
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        // Dos manos solapadas en el mismo punto: la colisión entre partículas
        // debe separarlas hasta la suma de sus radios.
        ragdoll.particles[LEFT_HAND].pos = Vec3::new(0.0, 1.0, 8.0);
        ragdoll.particles[LEFT_HAND].prev = ragdoll.particles[LEFT_HAND].pos;
        ragdoll.particles[RIGHT_HAND].pos = Vec3::new(0.0, 1.0, 8.0);
        ragdoll.particles[RIGHT_HAND].prev = ragdoll.particles[RIGHT_HAND].pos;
        ragdoll.collide_particles();
        let distance =
            (ragdoll.particles[LEFT_HAND].pos - ragdoll.particles[RIGHT_HAND].pos).length();
        let minimum = ragdoll.particles[LEFT_HAND].radius + ragdoll.particles[RIGHT_HAND].radius;
        assert!(
            distance >= minimum - 1e-4,
            "las manos siguen solapadas: {distance:.4} < {minimum:.4}"
        );
    }

    #[test]
    fn tras_simular_las_partes_no_restringidas_no_se_penetran() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::new(2.0, 1.0, 0.0)),
        );
        for _ in 0..240 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        for i in 0..PARTICLE_COUNT {
            for j in (i + 1)..PARTICLE_COUNT {
                if constrained_pair(i, j) {
                    continue;
                }
                let distance = (ragdoll.particles[i].pos - ragdoll.particles[j].pos).length();
                let minimum = ragdoll.particles[i].radius + ragdoll.particles[j].radius;
                assert!(
                    distance + 2e-3 >= minimum,
                    "partículas {i} y {j} se penetran: {distance:.4} < {minimum:.4}"
                );
            }
        }
    }
}
