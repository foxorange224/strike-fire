//! Ragdoll visual del cliente.
//!
//! La muerte sigue siendo autoritativa del servidor: aquí solo se simula el
//! cuerpo que cae. Ocho partículas (cabeza, pecho, pelvis, dos manos, dos pies
//! y un punto frontal del torso) se mantienen unidas por restricciones de
//! distancia; el triángulo pelvis-pecho-esternón da un marco rígido completo al
//! torso, de modo que se conservan guiñada, alabeo y torsión. El impulso de
//! muerte se aplica únicamente a la zona impactada y arrastra al resto. El
//! resultado se convierte en una pose por parte para que el renderer dibuje el
//! mismo modelo de siempre, pero articulado.

use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use sf_common::combat::HitZone;
use sf_common::consts::PLAYER_EYE_HEIGHT;
use sf_common::protocol::DeathInfo;
use sf_common::world::World;

use crate::render::player::{
    MODEL_SCALE, Part, RagdollPose, ragdoll_limb_matrix, ragdoll_part_matrix,
};

const HEAD: usize = 0;
const CHEST: usize = 1;
const PELVIS: usize = 2;
const LEFT_HAND: usize = 3;
const RIGHT_HAND: usize = 4;
const LEFT_FOOT: usize = 5;
const RIGHT_FOOT: usize = 6;
const STERNUM: usize = 7;
const PARTICLE_COUNT: usize = 8;

/// Gravedad visual del ragdoll (bloques/s²). Menor que la del jugador para que
/// el cuerpo caiga con más peso y no se clave en el suelo entre pasos.
const RAGDOLL_GRAVITY: f32 = 15.0;
/// Amortiguación por paso; el cuerpo pierde energía al rebotar y al rozar.
const RAGDOLL_DAMPING: f32 = 0.994;
/// Paso fijo de la simulación. Así el ragdoll cae a la misma velocidad a 60,
/// 144 o 30 FPS; el acumulador reparte los frames largos.
const FIXED_DT: f32 = 1.0 / 120.0;
/// Tope de pasos por frame para no entrar en espiral si el juego se congela.
const MAX_STEPS_PER_FRAME: usize = 8;
/// Iteraciones de restricciones + límites + colisiones por paso.
const SOLVER_ITERATIONS: usize = 6;
/// Rebote vertical al tocar el suelo. Muy bajo: el cuerpo se deja caer y se
/// queda apoyado en vez de botar como una pelota.
const GROUND_BOUNCE: f32 = 0.04;
/// Fracción de la velocidad tangencial que se pierde al apoyarse o rozar.
const GROUND_FRICTION: f32 = 0.30;
/// Velocidad normal mínima para considerar que el contacto es un golpe y no
/// un simple apoyo (bloques/s).
const REST_THRESHOLD: f32 = 0.8;
/// Umbral de velocidad y tiempo de calma para dormir el ragdoll. Un cuerpo
/// dormido no integra ni acumula pasos: queda completamente inmóvil hasta que
/// un impulso lo despierte.
const SLEEP_SPEED: f32 = 0.12;
const SLEEP_TIME: f32 = 0.35;
/// Tolerancia para detectar un contacto con el suelo o un bloque.
const CONTACT_EPS: f32 = 1e-4;
/// Límites angulares naturales de las articulaciones (grados).
const NECK_MAX_ANGLE: f32 = 55.0;
const SHOULDER_MAX_ANGLE: f32 = 105.0;
const HIP_MAX_ANGLE: f32 = 95.0;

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
}

/// Distancias rígidas del esqueleto, en bloques. El triángulo pelvis-pecho-
/// esternón fija el torso completo; las extremidades cuelgan de su raíz. No se
/// usan restricciones de igualdad entre partes no adyacentes (como pecho-pie):
/// peleaban con los límites angulares e inyectaban energía al solver.
const CONSTRAINTS: [Constraint; 8] = [
    Constraint {
        a: PELVIS,
        b: CHEST,
        rest: 8.0 * MODEL_SCALE,
    },
    Constraint {
        a: CHEST,
        b: HEAD,
        rest: 8.0 * MODEL_SCALE,
    },
    Constraint {
        a: CHEST,
        b: LEFT_HAND,
        rest: 10.0 * MODEL_SCALE,
    },
    Constraint {
        a: CHEST,
        b: RIGHT_HAND,
        rest: 10.0 * MODEL_SCALE,
    },
    Constraint {
        a: PELVIS,
        b: LEFT_FOOT,
        rest: 10.2 * MODEL_SCALE,
    },
    Constraint {
        a: PELVIS,
        b: RIGHT_FOOT,
        rest: 10.2 * MODEL_SCALE,
    },
    Constraint {
        a: CHEST,
        b: STERNUM,
        rest: 4.0 * MODEL_SCALE,
    },
    Constraint {
        a: PELVIS,
        b: STERNUM,
        rest: 8.944_271 * MODEL_SCALE,
    },
];

/// ¿El par ya está unido por una restricción? Esos pares no deben colisionar
/// como esferas: la restricción ya define su distancia.
fn constrained_pair(a: usize, b: usize) -> bool {
    CONSTRAINTS.iter().any(|constraint| {
        (constraint.a == a && constraint.b == b) || (constraint.a == b && constraint.b == a)
    })
}

fn zone_particle(zone: HitZone) -> usize {
    match zone {
        HitZone::Head => HEAD,
        HitZone::Torso => CHEST,
        HitZone::LeftArm => LEFT_HAND,
        HitZone::RightArm => RIGHT_HAND,
        HitZone::LeftLeg => LEFT_FOOT,
        HitZone::RightLeg => RIGHT_FOOT,
    }
}

/// Eje del torso respecto al que se limita un hueso.
#[derive(Clone, Copy)]
enum ConeAxis {
    Up,
    Down,
}

#[derive(Clone, Copy)]
struct ConeLimit {
    root: usize,
    end: usize,
    axis: ConeAxis,
    length: f32,
    max_deg: f32,
}

/// Límites de ángulo como planos: `(end - root) · eje >= longitud·cos(máx)`.
/// Se proyectan igual que una restricción de distancia, así que no tienen
/// singularidades cuando el hueso queda opuesto al eje.
const CONES: [ConeLimit; 5] = [
    ConeLimit {
        root: CHEST,
        end: HEAD,
        axis: ConeAxis::Up,
        length: 8.0 * MODEL_SCALE,
        max_deg: NECK_MAX_ANGLE,
    },
    ConeLimit {
        root: CHEST,
        end: LEFT_HAND,
        axis: ConeAxis::Down,
        length: 10.0 * MODEL_SCALE,
        max_deg: SHOULDER_MAX_ANGLE,
    },
    ConeLimit {
        root: CHEST,
        end: RIGHT_HAND,
        axis: ConeAxis::Down,
        length: 10.0 * MODEL_SCALE,
        max_deg: SHOULDER_MAX_ANGLE,
    },
    ConeLimit {
        root: PELVIS,
        end: LEFT_FOOT,
        axis: ConeAxis::Down,
        length: 10.2 * MODEL_SCALE,
        max_deg: HIP_MAX_ANGLE,
    },
    ConeLimit {
        root: PELVIS,
        end: RIGHT_FOOT,
        axis: ConeAxis::Down,
        length: 10.2 * MODEL_SCALE,
        max_deg: HIP_MAX_ANGLE,
    },
];

/// Marco ortonormal del torso: derecha, arriba y espalda. La espalda es
/// `-frente` y cumple `right × up = back`, de modo que la rotación conserva
/// guiñada, alabeo y torsión sin perder ejes.
#[derive(Clone, Copy)]
struct TorsoFrame {
    right: Vec3,
    up: Vec3,
    back: Vec3,
}

impl TorsoFrame {
    fn rotation(&self) -> Quat {
        Quat::from_mat3(&Mat3::from_cols(self.right, self.up, self.back))
    }
}

pub struct Ragdoll {
    particles: [Particle; PARTICLE_COUNT],
    /// Guiñada inicial: referencia estable para reconstruir el frente y la
    /// derecha si el triángulo del torso degenerara.
    yaw: f32,
    /// Tiempo sobrante que aún no llega a un paso fijo.
    accumulator: f32,
    /// Edad de la simulación, para pruebas y depuración.
    age: f32,
    /// Tiempo consecutivo con velocidad por debajo del umbral de reposo.
    quiet_time: f32,
    sleeping: bool,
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
                pos: point(0.0, 28.0, 0.0),
                prev: point(0.0, 28.0, 0.0),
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
                pos: point(-6.0, 12.0, 0.0),
                prev: point(-6.0, 12.0, 0.0),
                inv_mass: 1.0 / 3.0,
                // 2 px: el semiancho de la caja del brazo, para que la mano
                // descanse sobre el suelo con el mismo grosor que la dibujada.
                radius: 0.1125,
            },
            Particle {
                pos: point(6.0, 12.0, 0.0),
                prev: point(6.0, 12.0, 0.0),
                inv_mass: 1.0 / 3.0,
                radius: 0.1125,
            },
            Particle {
                pos: point(-2.0, 2.0, 0.0),
                prev: point(-2.0, 2.0, 0.0),
                inv_mass: 1.0 / 9.0,
                radius: 0.1125,
            },
            Particle {
                pos: point(2.0, 2.0, 0.0),
                prev: point(2.0, 2.0, 0.0),
                inv_mass: 1.0 / 9.0,
                radius: 0.1125,
            },
            Particle {
                pos: point(0.0, 20.0, 4.0),
                prev: point(0.0, 20.0, 4.0),
                inv_mass: 1.0 / 8.0,
                radius: 0.13,
            },
        ];

        // El impulso solo toca la zona golpeada. En Verlet la velocidad es
        // `pos - prev`, así que basta con retrasar `prev` en `v·dt`.
        let impulse = if info.impulse.is_finite() {
            info.impulse
        } else {
            Vec3::ZERO
        };
        let target = zone_particle(info.zone);
        particles[target].prev = particles[target].pos - impulse * FIXED_DT;

        // Pequeño desequilibrio inicial: sin él el cuerpo se desplomaría
        // verticalmente sobre sí mismo en vez de volcar. La cabeza y el pecho
        // salen hacia un lado y los pies hacia el contrario. El esternón
        // acompaña al pecho para no introducir torsión inicial.
        let tip = right * 0.9 * FIXED_DT;
        particles[HEAD].prev -= tip;
        particles[CHEST].prev -= tip * 0.6;
        particles[STERNUM].prev -= tip * 0.6;
        particles[LEFT_FOOT].prev += tip * 0.25;
        particles[RIGHT_FOOT].prev += tip * 0.25;

        Self {
            particles,
            yaw,
            accumulator: 0.0,
            age: 0.0,
            quiet_time: 0.0,
            sleeping: false,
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
        if self.sleeping {
            return;
        }
        self.accumulator = (self.accumulator + dt).min(FIXED_DT * MAX_STEPS_PER_FRAME as f32);
        while self.accumulator >= FIXED_DT {
            self.accumulator -= FIXED_DT;
            self.substep(world);
            if self.sleeping {
                self.accumulator = 0.0;
                break;
            }
        }
    }

    fn substep(&mut self, world: &World) {
        self.integrate(FIXED_DT);
        for _ in 0..SOLVER_ITERATIONS {
            self.solve_constraints();
            self.limit_angles();
            self.collide_particles();
            // El suelo va el último: si no, una mano separada del pie podía
            // terminar el paso por debajo del suelo y el brazo dibujado se
            // clavaba en el mapa.
            self.collide_positions(world);
        }
        let contacted = self.resolve_contacts(world);

        let max_speed = self
            .particles
            .iter()
            .map(|particle| (particle.pos - particle.prev).length() / FIXED_DT)
            .fold(0.0_f32, f32::max);
        if contacted && max_speed < SLEEP_SPEED {
            self.quiet_time += FIXED_DT;
            if self.quiet_time >= SLEEP_TIME {
                self.sleeping = true;
                for particle in &mut self.particles {
                    particle.prev = particle.pos;
                }
            }
        } else {
            self.quiet_time = 0.0;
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
            let correction = delta * ((distance - constraint.rest) / distance);
            self.particles[constraint.a].pos += correction * (inv_a / total);
            self.particles[constraint.b].pos -= correction * (inv_b / total);
        }
    }

    /// Reconstruye el marco del torso a partir de pelvis, pecho y esternón.
    fn torso_frame(&self) -> TorsoFrame {
        let chest = self.particles[CHEST].pos;
        let pelvis = self.particles[PELVIS].pos;
        let sternum = self.particles[STERNUM].pos;
        let mut up = (chest - pelvis).normalize_or_zero();
        if up.length_squared() < 0.5 {
            up = Vec3::Y;
        }
        let mut front = sternum - chest;
        front = (front - up * front.dot(up)).normalize_or_zero();
        if front.length_squared() < 0.5 {
            let fallback = Vec3::new(-self.yaw.sin(), 0.0, -self.yaw.cos());
            front = (fallback - up * fallback.dot(up)).normalize_or_zero();
            if front.length_squared() < 0.5 {
                front = Vec3::NEG_Z;
            }
        }
        let mut right = front.cross(up).normalize_or_zero();
        if right.length_squared() < 0.5 {
            right = Vec3::X;
        }
        let back = right.cross(up).normalize_or_zero();
        TorsoFrame { right, up, back }
    }

    /// Limita el ángulo de cada hueso respecto al torso descomponiendo el cono
    /// en una desigualdad lineal. La corrección se reparte por masas inversas
    /// entre raíz y extremo, y solo mueve posiciones: el contacto y la
    /// amortiguación se encargan de la velocidad una vez por paso.
    fn limit_angles(&mut self) {
        let frame = self.torso_frame();
        let down = -frame.up;
        for cone in CONES {
            let reference = match cone.axis {
                ConeAxis::Up => frame.up,
                ConeAxis::Down => down,
            };
            let delta = self.particles[cone.end].pos - self.particles[cone.root].pos;
            let min_dot = cone.length * cone.max_deg.to_radians().cos();
            let violation = min_dot - delta.dot(reference);
            if violation <= 0.0 {
                continue;
            }
            let inv_root = self.particles[cone.root].inv_mass;
            let inv_end = self.particles[cone.end].inv_mass;
            let total = inv_root + inv_end;
            if total <= 0.0 {
                continue;
            }
            let correction = reference * violation;
            self.particles[cone.end].pos += correction * (inv_end / total);
            self.particles[cone.root].pos -= correction * (inv_root / total);
        }

        // Una mano que cruza el centro del cuerpo dejaría el brazo —una caja
        // recta desde el hombro— atravesando el torso. El plano lateral usa el
        // marco real del torso (no la guiñada inicial), así que sigue siendo
        // válido aunque el cuerpo ruede o gire.
        for (hand, side) in [(LEFT_HAND, -1.0), (RIGHT_HAND, 1.0)] {
            let normal = frame.right * side;
            let lateral = (self.particles[hand].pos - self.particles[CHEST].pos).dot(normal);
            if lateral >= 0.0 {
                continue;
            }
            let inv_root = self.particles[CHEST].inv_mass;
            let inv_hand = self.particles[hand].inv_mass;
            let total = inv_root + inv_hand;
            if total <= 0.0 {
                continue;
            }
            let correction = normal * (-lateral);
            self.particles[hand].pos += correction * (inv_hand / total);
            self.particles[CHEST].pos -= correction * (inv_root / total);
        }
    }

    /// Impulso puntual sobre una zona del cuerpo. Lo usan muertes y golpes
    /// (melee o futuros proyectiles); despierta el ragdoll si estaba dormido.
    #[allow(dead_code)] // API reutilizable: de momento solo la ejercitan los tests.
    pub fn apply_zone_impulse(&mut self, zone: HitZone, impulse: Vec3) {
        if !impulse.is_finite() || impulse.length_squared() <= 1e-12 {
            return;
        }
        let target = zone_particle(zone);
        self.particles[target].prev -= impulse * FIXED_DT;
        self.wake();
    }

    /// Impulso radial de una explosión u otro impacto externo. Se aplica a
    /// `prev` en espacio Verlet para añadir velocidad sin teletransportar el
    /// cuerpo. La caída es cuadrática y solo afecta a las partes dentro del
    /// radio. Despierta el ragdoll si alguna parte recibe impulso.
    pub fn apply_radial_impulse(&mut self, origin: Vec3, radius: f32, strength: f32) {
        if !origin.is_finite() || !radius.is_finite() || !strength.is_finite() {
            return;
        }
        if radius <= 0.0 || strength <= 0.0 {
            return;
        }
        let mut touched = false;
        for particle in &mut self.particles {
            let delta = particle.pos - origin;
            let distance = delta.length();
            if distance > radius || distance < 1e-4 {
                continue;
            }
            let falloff = 1.0 - distance / radius;
            let direction = delta / distance;
            let impulse = (direction + Vec3::Y * 0.18) * (strength * falloff * falloff);
            particle.prev -= impulse * FIXED_DT;
            touched = true;
        }
        if touched {
            self.wake();
        }
    }

    fn wake(&mut self) {
        self.quiet_time = 0.0;
        if self.sleeping {
            self.sleeping = false;
            self.accumulator = 0.0;
        }
    }

    /// Colisión de posición de cada partícula contra el suelo y los bloques.
    /// Solo corrige `pos`; la respuesta de velocidad se aplica una vez por
    /// paso en `resolve_contacts`, para que el rebote y el rozamiento no se
    /// multipliquen dentro de las iteraciones del solver.
    fn collide_positions(&mut self, world: &World) {
        for particle in &mut self.particles {
            let ground = if world.is_hole(Vec2::new(particle.pos.x, particle.pos.z)) {
                -2.88
            } else {
                0.0
            };
            let floor = ground + particle.radius;
            if particle.pos.y < floor {
                particle.pos.y = floor;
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
                    0 => particle.pos.x = min.x,
                    1 => particle.pos.x = max.x,
                    2 => particle.pos.y = min.y,
                    3 => particle.pos.y = max.y,
                    4 => particle.pos.z = min.z,
                    _ => particle.pos.z = max.z,
                }
            }
        }
    }

    /// Aplica una vez por paso la respuesta de velocidad de los contactos:
    /// rebote mínimo en superficies horizontales, rozamiento tangencial y
    /// eliminación de la velocidad que entra en paredes. Devuelve si alguna
    /// partícula tocó algo (para el criterio de sueño).
    fn resolve_contacts(&mut self, world: &World) -> bool {
        let mut touched = false;
        for particle in &mut self.particles {
            let pos = particle.pos;
            let mut disp = pos - particle.prev;
            let radius = particle.radius;

            let ground = if world.is_hole(Vec2::new(pos.x, pos.z)) {
                -2.88
            } else {
                0.0
            };
            let floor = ground + radius;
            if pos.y <= floor + CONTACT_EPS {
                touched = true;
                let vy = disp.y / FIXED_DT;
                if vy < -REST_THRESHOLD {
                    disp.y = -disp.y * GROUND_BOUNCE;
                } else {
                    disp.y = disp.y.max(0.0);
                }
                disp.x *= 1.0 - GROUND_FRICTION;
                disp.z *= 1.0 - GROUND_FRICTION;
            }

            for block in &world.blocks {
                let min = block.min - Vec3::splat(radius);
                let max = block.max + Vec3::splat(radius);
                if pos.x < min.x - CONTACT_EPS
                    || pos.x > max.x + CONTACT_EPS
                    || pos.y < min.y - CONTACT_EPS
                    || pos.y > max.y + CONTACT_EPS
                    || pos.z < min.z - CONTACT_EPS
                    || pos.z > max.z + CONTACT_EPS
                {
                    continue;
                }
                let margins = [
                    (pos.x - min.x, Vec3::NEG_X),
                    (max.x - pos.x, Vec3::X),
                    (pos.y - min.y, Vec3::NEG_Y),
                    (max.y - pos.y, Vec3::Y),
                    (pos.z - min.z, Vec3::NEG_Z),
                    (max.z - pos.z, Vec3::Z),
                ];
                let (margin, normal) = margins
                    .iter()
                    .copied()
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap();
                if margin > CONTACT_EPS * 4.0 {
                    continue;
                }
                touched = true;
                let vn = disp.dot(normal);
                if vn < 0.0 {
                    if normal.y > 0.5 && vn / FIXED_DT < -REST_THRESHOLD {
                        let new_vn = -vn * GROUND_BOUNCE;
                        disp += normal * (new_vn - vn);
                    } else {
                        disp -= normal * vn;
                    }
                }
                let tangent = disp - normal * disp.dot(normal);
                disp -= tangent * GROUND_FRICTION;
            }

            particle.prev = pos - disp;
        }
        touched
    }

    /// Colisión entre partes del mismo ragdoll. Se modelan como esferas con
    /// los radios de cada partícula; los pares unidos por una restricción se
    /// omiten para no pelear con el esqueleto. Solo se corrige la posición: el
    /// solver vuelve a converger y las velocidades salen de la posición final.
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
                self.particles[j].pos += move_b;
            }
        }
    }

    fn torso_matrix(&self, frame: &TorsoFrame) -> Mat4 {
        let pelvis = self.particles[PELVIS].pos;
        let origin = pelvis - frame.up * (12.0 * MODEL_SCALE);
        Mat4::from_translation(origin)
            * Mat4::from_quat(frame.rotation())
            * Mat4::from_scale(Vec3::splat(MODEL_SCALE))
    }

    /// Orientación mundial de una parte: hereda el marco del torso y, para
    /// cabeza y extremidades, aplica solo la flexión relativa respecto a él.
    /// Así el cuerpo conserva guiñada, alabeo y torsión al caer.
    fn part_orientation(torso_rotation: Quat, direction: Vec3) -> Quat {
        let direction = direction.normalize_or_zero();
        if direction.length_squared() < 0.5 {
            return torso_rotation;
        }
        let local = torso_rotation.inverse() * direction;
        torso_rotation * Quat::from_rotation_arc(Vec3::Y, local)
    }

    /// Convierte las partículas en las matrices de las partes procedurales y
    /// en el marco del torso para el modelo custom. Las matrices ya están en
    /// espacio de mundo: el renderer las usa directamente.
    pub fn pose(&self) -> RagdollPose {
        let frame = self.torso_frame();
        let torso_rotation = frame.rotation();
        let torso = self.torso_matrix(&frame);

        let head = self.particles[HEAD].pos;
        let chest = self.particles[CHEST].pos;
        let left_hand = self.particles[LEFT_HAND].pos;
        let right_hand = self.particles[RIGHT_HAND].pos;
        let left_foot = self.particles[LEFT_FOOT].pos;
        let right_foot = self.particles[RIGHT_FOOT].pos;

        // Anclajes procedurales derivados del marco del torso: hombro en la
        // cima de la caja del brazo y cadera en la cima de la pierna.
        let torso_center = torso.transform_point3(Vec3::new(0.0, 18.0, 0.0));
        let right_shoulder = torso.transform_point3(Vec3::new(6.0, 24.0, 0.0));
        let left_shoulder = torso.transform_point3(Vec3::new(-6.0, 24.0, 0.0));
        let right_hip = torso.transform_point3(Vec3::new(2.0, 12.0, 0.0));
        let left_hip = torso.transform_point3(Vec3::new(-2.0, 12.0, 0.0));

        let head_q = Self::part_orientation(torso_rotation, head - chest);
        let right_arm_q = Self::part_orientation(torso_rotation, right_shoulder - right_hand);
        let left_arm_q = Self::part_orientation(torso_rotation, left_shoulder - left_hand);
        let right_leg_q = Self::part_orientation(torso_rotation, right_hip - right_foot);
        let left_leg_q = Self::part_orientation(torso_rotation, left_hip - left_foot);

        let mut orientations = [torso_rotation; 6];
        orientations[Part::Head.index()] = head_q;
        orientations[Part::Body.index()] = torso_rotation;
        orientations[Part::RightArm.index()] = right_arm_q;
        orientations[Part::LeftArm.index()] = left_arm_q;
        orientations[Part::RightLeg.index()] = right_leg_q;
        orientations[Part::LeftLeg.index()] = left_leg_q;

        let mut parts = [Mat4::IDENTITY; 6];
        parts[Part::Head.index()] =
            ragdoll_part_matrix(Part::Head.index(), head, Mat4::from_quat(head_q));
        parts[Part::Body.index()] = ragdoll_part_matrix(
            Part::Body.index(),
            torso_center,
            Mat4::from_quat(torso_rotation),
        );
        parts[Part::RightArm.index()] = ragdoll_limb_matrix(
            Part::RightArm,
            right_shoulder,
            right_hand,
            0.0,
            Mat4::from_quat(right_arm_q),
        );
        parts[Part::LeftArm.index()] = ragdoll_limb_matrix(
            Part::LeftArm,
            left_shoulder,
            left_hand,
            0.0,
            Mat4::from_quat(left_arm_q),
        );
        // El pie de la partícula es el tobillo, 2 px por encima de la suela:
        // `extra_px` estira la caja hasta el suelo para que las piernas ni
        // floten ni se claven.
        parts[Part::RightLeg.index()] = ragdoll_limb_matrix(
            Part::RightLeg,
            right_hip,
            right_foot,
            2.0,
            Mat4::from_quat(right_leg_q),
        );
        parts[Part::LeftLeg.index()] = ragdoll_limb_matrix(
            Part::LeftLeg,
            left_hip,
            left_foot,
            2.0,
            Mat4::from_quat(left_leg_q),
        );

        RagdollPose {
            torso,
            orientations,
            parts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::player::part_box;

    fn death(zone: HitZone, impulse: Vec3) -> DeathInfo {
        DeathInfo { zone, impulse }
    }

    fn settle(ragdoll: &mut Ragdoll, world: &World, seconds: f32) {
        let frames = (seconds * 60.0).round() as usize;
        for _ in 0..frames {
            ragdoll.step(world, 1.0 / 60.0);
        }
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
        for _ in 0..1000 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        assert!(ragdoll.sleeping, "el ragdoll no llegó a dormirse");
        for particle in &ragdoll.particles {
            assert!(
                particle.pos.y > -0.25 && particle.pos.y < 1.5,
                "pose de reposo rara: {:?}",
                particle.pos
            );
        }
        // Un cuerpo dormido no debe derivar ni vibrar: tras dos segundos más
        // todas las partículas siguen exactamente en el mismo sitio.
        let settled: [Vec3; PARTICLE_COUNT] =
            std::array::from_fn(|index| ragdoll.particles[index].pos);
        settle(&mut ragdoll, &world, 2.0);
        for (index, particle) in ragdoll.particles.iter().enumerate() {
            let drift = particle.pos.distance(settled[index]);
            assert!(
                drift < 1e-5,
                "la partícula {index} derivó {drift:.6} tras dormirse"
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

    #[test]
    fn los_limites_angulares_mantienen_el_brazo_dentro_del_cono() {
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        let chest = ragdoll.particles[CHEST].pos;
        let pelvis = ragdoll.particles[PELVIS].pos;
        let up = (chest - pelvis).normalize();
        // Brazo inclinado 150° respecto al torso: fuera del cono de 105° pero
        // no exactamente opuesto (180°), que es el caso degenerado sin eje de
        // giro único.
        let lateral = Vec3::new(1.0, 0.0, 0.0);
        let dir = up * (-150.0_f32.to_radians()).cos() + lateral * (-150.0_f32.to_radians()).sin();
        ragdoll.particles[RIGHT_HAND].pos = chest + dir;
        ragdoll.particles[RIGHT_HAND].prev = ragdoll.particles[RIGHT_HAND].pos;
        for _ in 0..8 {
            ragdoll.limit_angles();
            ragdoll.solve_constraints();
        }
        let chest = ragdoll.particles[CHEST].pos;
        let pelvis = ragdoll.particles[PELVIS].pos;
        let up = (chest - pelvis).normalize();
        let direction = (ragdoll.particles[RIGHT_HAND].pos - chest).normalize();
        let angle = direction.dot(-up).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            angle <= SHOULDER_MAX_ANGLE + 2.0,
            "el brazo quedó a {angle:.1}° del torso"
        );
    }

    #[test]
    fn el_impulso_radial_no_teletransporta_y_mueve_el_cuerpo() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        let before = ragdoll.particles[CHEST].pos;
        ragdoll.apply_radial_impulse(Vec3::new(0.0, 1.0, 8.5), 3.0, 8.0);
        assert_eq!(
            ragdoll.particles[CHEST].pos, before,
            "el impulso no debe mover la posición de golpe"
        );
        for _ in 0..12 {
            ragdoll.step(&world, 1.0 / 120.0);
        }
        assert!(
            ragdoll.particles[CHEST].pos.distance(before) > 0.01,
            "el impulso radial no movió el pecho"
        );
    }

    #[test]
    fn los_impulsos_por_zona_y_radiales_despiertan_el_ragdoll() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        settle(&mut ragdoll, &world, 4.0);
        assert!(ragdoll.sleeping, "el ragdoll no se durmió para la prueba");

        let hand_before = ragdoll.particles[LEFT_HAND].pos;
        let chest_before = ragdoll.particles[CHEST].pos;
        ragdoll.apply_zone_impulse(HitZone::LeftArm, Vec3::new(6.0, 1.0, 0.0));
        assert!(
            !ragdoll.sleeping,
            "el impulso por zona no despertó el ragdoll"
        );
        for _ in 0..6 {
            ragdoll.step(&world, 1.0 / 120.0);
        }
        let hand_moved = ragdoll.particles[LEFT_HAND].pos.distance(hand_before);
        let chest_moved = ragdoll.particles[CHEST].pos.distance(chest_before);
        assert!(
            hand_moved > chest_moved,
            "la mano ({hand_moved:.3}) debería moverse más que el pecho ({chest_moved:.3})"
        );

        settle(&mut ragdoll, &world, 4.0);
        assert!(ragdoll.sleeping, "el ragdoll no volvió a dormirse");

        // Un impulso nulo o inválido no debe despertar el cuerpo dormido.
        ragdoll.apply_zone_impulse(HitZone::Torso, Vec3::ZERO);
        ragdoll.apply_radial_impulse(Vec3::new(0.0, 1.0, 8.0), 0.0, 5.0);
        ragdoll.apply_radial_impulse(Vec3::new(f32::NAN, 0.0, 0.0), 3.0, 5.0);
        assert!(ragdoll.sleeping, "un impulso nulo despertó el ragdoll");

        let chest_before = ragdoll.particles[CHEST].pos;
        ragdoll.apply_radial_impulse(chest_before + Vec3::new(0.1, 0.0, 0.0), 3.0, 8.0);
        assert!(
            !ragdoll.sleeping,
            "el impulso radial no despertó el ragdoll"
        );
        for _ in 0..12 {
            ragdoll.step(&world, 1.0 / 120.0);
        }
        assert!(
            ragdoll.particles[CHEST].pos.distance(chest_before) > 0.01,
            "el impulso radial no movió un ragdoll dormido"
        );
    }

    /// Centro de la cima o de la base de la caja de una parte, en píxeles de
    /// modelo: los dos puntos por los que una extremidad debe tocar sus
    /// articulaciones.
    fn box_end(part: Part, top: bool) -> Vec3 {
        let (min, max) = part_box(part);
        let y = if top { max.y } else { min.y };
        Vec3::new((min.x + max.x) * 0.5, y, (min.z + max.z) * 0.5)
    }

    #[test]
    fn los_brazos_se_anclan_en_el_hombro_y_terminan_en_la_mano() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::new(3.0, 2.0, 1.0)),
        );
        for _ in 0..240 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        let pose = ragdoll.pose();
        let frame = ragdoll.torso_frame();
        let chest = ragdoll.particles[CHEST].pos;
        let shoulder = chest + frame.right * (6.0 * MODEL_SCALE) + frame.up * (4.0 * MODEL_SCALE);

        let arm = pose.parts[Part::RightArm.index()];
        let top = arm.transform_point3(box_end(Part::RightArm, true));
        let bottom = arm.transform_point3(box_end(Part::RightArm, false));
        let hand = ragdoll.particles[RIGHT_HAND].pos;
        assert!(
            top.distance(shoulder) < 1e-3,
            "el brazo no empieza en el hombro: {top:?} vs {shoulder:?}"
        );
        assert!(
            bottom.distance(hand) < 1e-3,
            "el brazo no termina en la mano (sobresale y se clava): {bottom:?} vs {hand:?}"
        );
    }

    #[test]
    fn las_cajas_del_ragdoll_no_atraviesan_el_suelo() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::new(3.0, 2.0, 1.0)),
        );
        for _ in 0..300 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        let pose = ragdoll.pose();
        let parts = [
            Part::Head,
            Part::Body,
            Part::RightArm,
            Part::LeftArm,
            Part::RightLeg,
            Part::LeftLeg,
        ];
        for (index, part) in parts.into_iter().enumerate() {
            let (min, max) = part_box(part);
            for x in [min.x, max.x] {
                for y in [min.y, max.y] {
                    for z in [min.z, max.z] {
                        let corner = pose.parts[index].transform_point3(Vec3::new(x, y, z));
                        // El suelo del mapa de prueba está en y = 0. La peor
                        // esquina de una caja de 4×12×4 px inclinada puede
                        // quedar hasta ~0,21 bloques por debajo de su centro
                        // (mano apoyada, brazo a 45°); -0.35 da margen.
                        assert!(
                            corner.y > -0.35,
                            "{part:?} se clava en el suelo: {corner:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn las_manas_no_cruzan_el_centro_del_cuerpo() {
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        let chest = ragdoll.particles[CHEST].pos;
        let right = ragdoll.torso_frame().right;

        // Mano derecha cruzada al otro lado del pecho: el límite angular lo
        // permite, pero el brazo dibujado atravesaría el torso.
        ragdoll.particles[RIGHT_HAND].pos = chest - right * (6.0 * MODEL_SCALE);
        ragdoll.particles[RIGHT_HAND].prev = ragdoll.particles[RIGHT_HAND].pos;
        ragdoll.limit_angles();
        let right = ragdoll.torso_frame().right;
        let lateral = (ragdoll.particles[RIGHT_HAND].pos - ragdoll.particles[CHEST].pos).dot(right);
        assert!(
            lateral >= -1e-4,
            "la mano derecha sigue cruzada al otro lado: {lateral:.4}"
        );

        // Y sigue así tras simular: nada la vuelve a empujar al centro. El
        // eje se recalcula con el torso actual, igual que hace la física.
        let world = World::test_map();
        for _ in 0..120 {
            ragdoll.step(&world, 1.0 / 60.0);
        }
        let right = ragdoll.torso_frame().right;
        let lateral = (ragdoll.particles[RIGHT_HAND].pos - ragdoll.particles[CHEST].pos).dot(right);
        assert!(
            lateral >= -1e-3,
            "la mano derecha cruzó el centro al simular: {lateral:.4}"
        );
    }

    #[test]
    fn la_pose_conserva_guinada_alabeo_y_torsion_del_torso() {
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        let rotation = Quat::from_rotation_y(0.7) * Quat::from_rotation_z(0.5);
        let feet = Vec3::new(1.0, 2.0, 3.0);
        let to_world =
            |x: f32, y: f32, z: f32| feet + rotation * (Vec3::new(x, y, z) * MODEL_SCALE);
        let layout = [
            (HEAD, to_world(0.0, 28.0, 0.0)),
            (CHEST, to_world(0.0, 20.0, 0.0)),
            (PELVIS, to_world(0.0, 12.0, 0.0)),
            (LEFT_HAND, to_world(-6.0, 12.0, 0.0)),
            (RIGHT_HAND, to_world(6.0, 12.0, 0.0)),
            (LEFT_FOOT, to_world(-2.0, 2.0, 0.0)),
            (RIGHT_FOOT, to_world(2.0, 2.0, 0.0)),
            (STERNUM, to_world(0.0, 20.0, -4.0)),
        ];
        for (index, pos) in layout {
            ragdoll.particles[index].pos = pos;
            ragdoll.particles[index].prev = pos;
        }

        let pose = ragdoll.pose();
        for point in [
            to_world(0.0, 12.0, 0.0),
            to_world(0.0, 20.0, 0.0),
            to_world(0.0, 20.0, -4.0),
            to_world(6.0, 24.0, 0.0),
            to_world(-2.0, 12.0, 0.0),
        ] {
            // `to_world` usa píxeles normalizados; el torso mapea exactamente
            // esos mismos puntos.
            let local = rotation.inverse() * (point - feet) / MODEL_SCALE;
            let mapped = pose.torso.transform_point3(local);
            assert!(
                mapped.distance(point) < 1e-4,
                "el marco del torso no reproduce {point:?}: {mapped:?}"
            );
        }

        let torso_q = pose.orientations[Part::Body.index()];
        assert!(
            torso_q.dot(rotation).abs() > 0.9999,
            "el torso no conserva la rotación completa: {torso_q:?} vs {rotation:?}"
        );
        // Con un alabeo de 0.5 rad la derecha del torso tiene componente Y;
        // `rotation_from_y` la habría dejado horizontal y perdido el giro.
        assert!(
            (torso_q * Vec3::X).distance(rotation * Vec3::X) < 1e-4,
            "la derecha del torso perdió el alabeo"
        );
        for part in [
            Part::Head,
            Part::RightArm,
            Part::LeftArm,
            Part::RightLeg,
            Part::LeftLeg,
        ] {
            assert!(
                pose.orientations[part.index()].dot(rotation).abs() > 0.9999,
                "{part:?} no hereda la orientación del torso"
            );
        }
    }

    /// Incluso con impulsos fuertes (melee, explosión en un pie, caída) el
    /// cuerpo no gana energía sin fin: acaba apoyado en el suelo y dormido.
    #[test]
    fn los_impulsos_fuertes_terminan_durmiendo_sobre_el_suelo() {
        let world = World::test_map();
        let casos = [
            ("reposo", HitZone::Torso, Vec3::ZERO),
            ("melee torso", HitZone::Torso, Vec3::new(0.0, 2.0, -7.0)),
            ("melee cabeza", HitZone::Head, Vec3::new(0.0, 2.0, -7.0)),
            ("explosión pie", HitZone::LeftLeg, Vec3::new(0.0, 3.0, -7.0)),
            ("explosión pecho", HitZone::Torso, Vec3::new(0.0, 6.0, -8.0)),
            (
                "explosión lateral",
                HitZone::RightLeg,
                Vec3::new(5.0, 1.0, 0.0),
            ),
            ("caída", HitZone::Torso, Vec3::new(0.0, -2.5, 0.0)),
            ("cabeza fuerte", HitZone::Head, Vec3::new(8.0, 4.0, -10.0)),
            ("mano fuerte", HitZone::LeftArm, Vec3::new(-8.0, 4.0, 6.0)),
        ];
        for (nombre, zone, impulse) in casos {
            let mut ragdoll =
                Ragdoll::from_death(Vec3::new(0.0, 0.0, 8.0), 0.0, 1.62, death(zone, impulse));
            settle(&mut ragdoll, &world, 4.0);
            assert!(
                ragdoll.sleeping,
                "el ragdoll no se durmió tras el impulso «{nombre}»"
            );
            for (index, particle) in ragdoll.particles.iter().enumerate() {
                assert!(
                    particle.pos.is_finite(),
                    "partícula {index} no finita en «{nombre}»: {:?}",
                    particle.pos
                );
                assert!(
                    particle.pos.y > -0.25 && particle.pos.y < 1.5,
                    "partícula {index} en pose rara tras «{nombre}»: {:?}",
                    particle.pos
                );
            }
            let antes: [Vec3; PARTICLE_COUNT] =
                std::array::from_fn(|index| ragdoll.particles[index].pos);
            settle(&mut ragdoll, &world, 1.0);
            for (index, particle) in ragdoll.particles.iter().enumerate() {
                let deriva = particle.pos.distance(antes[index]);
                assert!(
                    deriva < 1e-5,
                    "la partícula {index} derivó {deriva:.6} tras dormirse en «{nombre}»"
                );
            }
        }
    }

    #[test]
    fn el_impulso_radial_de_explosion_tambien_deja_reposar_el_cuerpo() {
        let world = World::test_map();
        let mut ragdoll = Ragdoll::from_death(
            Vec3::new(0.0, 0.0, 8.0),
            0.0,
            1.62,
            death(HitZone::Torso, Vec3::ZERO),
        );
        ragdoll.apply_radial_impulse(Vec3::new(0.0, 0.9, 9.5), 5.0, 7.0);
        settle(&mut ragdoll, &world, 4.0);
        assert!(
            ragdoll.sleeping,
            "el ragdoll no se durmió tras la explosión"
        );
        for particle in &ragdoll.particles {
            assert!(
                particle.pos.is_finite() && particle.pos.y > -0.25 && particle.pos.y < 1.5,
                "pose de reposo rara tras la explosión: {:?}",
                particle.pos
            );
        }
    }
}
