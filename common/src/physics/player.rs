//! Estado y simulación del jugador.
//!
//! # Integración exacta
//!
//! Cada tick resuelve la ecuación diferencial del movimiento en forma cerrada
//! en lugar de aproximarla con Euler:
//!
//! ```text
//! dv/dt = a - k·v   =>   v(t+dt) = V* + (v - V*)·e^(-k·dt)
//!                        x(t+dt) = x + V*·dt + (v - V*)·(1 - e^(-k·dt))/k
//! ```
//!
//! Con `V* = a/k`. Para la caída, `a = -g` y `V* = -g/k` (la velocidad
//! terminal). Como la solución es exacta, componer muchos pasos pequeños da lo
//! mismo que uno grande: la trayectoria **no depende del tick rate**. Ver los
//! tests `la_trayectoria_no_depende_del_dt`.
//!
//! # Colisiones
//!
//! Se mueve un eje cada vez, en orden **Y → X → Z** (primero caer/aterrizar,
//! luego deslizar). Para cada eje se barre la caja contra los sólidos cercanos
//! y se recorta el desplazamiento contra la primera cara que estorba, dejando
//! `COLLISION_EPSILON` de holgura. Tocar una cara no cuenta como penetrar, así
//! que apoyarse en el suelo no bloquea el movimiento horizontal.

use glam::Vec3;

use crate::consts::{
    PLAYER_EYE_HEIGHT, PLAYER_HEIGHT, PLAYER_SNEAK_EYE_HEIGHT, PLAYER_SNEAK_HEIGHT, PLAYER_WIDTH,
    SNEAK_TRANSITION_SPEED,
};
use crate::tuning;
use crate::world::World;

use super::aabb::Aabb;
use super::collision::{collect_solids, resolve_axis};
use super::input::InputCommand;

/// Distancia que se sondea bajo los pies para decidir si hay suelo al agacharse.
const SUPPORT_PROBE: f32 = 0.05;

/// Radio horizontal del jugador para contactos entre jugadores. Coincide con
/// media caja (`PLAYER_WIDTH / 2`) y mantiene la escala tipo Minecraft.
pub const PLAYER_RADIUS: f32 = PLAYER_WIDTH * 0.5;

/// Altura bajo la que se considera que el jugador ha caído fuera del mapa.
pub const VOID_Y: f32 = -24.0;

/// Sucesos físicos de un tick que el llamador debe convertir en vida/muerte.
/// La física compartida no decide cuánto daño hace una caída: solo informa de
/// la distancia y de si el jugador salió del mapa.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StepEvents {
    /// Distancia caída desde el punto más alto del último salto/desnivel.
    pub fall_distance: f32,
    /// El jugador ha cruzado `VOID_Y` y debe morir.
    pub fell_out: bool,
}

impl StepEvents {
    pub fn is_empty(self) -> bool {
        self.fall_distance <= 0.0 && !self.fell_out
    }
}

/// Estado simulado de un jugador. Determinista: mismos `step()` desde el mismo
/// estado dan el mismo resultado en cliente y servidor.
#[derive(Debug, Clone)]
pub struct PlayerState {
    /// Posición de los **pies** (centro de la caja en XZ).
    pub position: Vec3,
    pub velocity: Vec3,
    /// Retroceso de melee, independiente del input. Se integra como
    /// desplazamiento y decae exponencialmente.
    pub knockback: Vec3,
    /// Empuje de otro jugador. Decae más rápido que el knockback para que no
    /// se convierta en un deslizamiento largo.
    pub push_vel: Vec3,
    pub on_ground: bool,
    pub sneaking: bool,
    /// Altura actual de los ojos; se interpola al agacharse.
    pub eye_height: f32,
    /// Deslizándose: agachado con el impulso de la carrera.
    pub sliding: bool,
    /// Tiempo de deslizamiento restante (segundos).
    pub slide_timer: f32,
    /// Punto más alto alcanzado desde el último contacto con el suelo. Se usa
    /// para calcular la distancia de caída sin depender del tick rate.
    pub fall_peak_y: f32,
    /// Vida del jugador.
    pub health: f32,
}

impl PlayerState {
    pub fn new(feet: Vec3) -> Self {
        Self {
            position: feet,
            velocity: Vec3::ZERO,
            knockback: Vec3::ZERO,
            push_vel: Vec3::ZERO,
            on_ground: false,
            sneaking: false,
            eye_height: PLAYER_EYE_HEIGHT,
            sliding: false,
            slide_timer: 0.0,
            fall_peak_y: feet.y,
            health: 100.0,
        }
    }

    /// Altura de la caja de colisión según la postura.
    pub fn height(&self) -> f32 {
        if self.sneaking {
            PLAYER_SNEAK_HEIGHT
        } else {
            PLAYER_HEIGHT
        }
    }

    pub fn aabb(&self) -> Aabb {
        Aabb::from_feet(self.position, PLAYER_WIDTH, self.height())
    }

    /// Posición de los ojos: lo que usa la cámara.
    pub fn eye_position(&self) -> Vec3 {
        self.position + Vec3::Y * self.eye_height
    }

    pub fn horizontal_speed(&self) -> f32 {
        Vec3::new(self.velocity.x, 0.0, self.velocity.z).length()
    }

    /// Velocidad horizontal que incluye input, retroceso y empuje. Se usa para
    /// decidir quién avanza hacia quién en un contacto entre jugadores.
    pub fn effective_velocity(&self) -> Vec3 {
        Vec3::new(
            self.velocity.x + self.knockback.x + self.push_vel.x,
            0.0,
            self.velocity.z + self.knockback.z + self.push_vel.z,
        )
    }

    /// Aplica el retroceso de un golpe. `impulse.x/z` es velocidad horizontal
    /// inicial y `impulse.y` la velocidad vertical que levanta los pies.
    pub fn apply_knockback(&mut self, impulse: Vec3) {
        if !impulse.is_finite() {
            return;
        }
        self.knockback += Vec3::new(impulse.x, 0.0, impulse.z);
        if impulse.y > 0.0 {
            self.velocity.y = self.velocity.y.max(impulse.y);
            self.on_ground = false;
        }
    }

    /// Empuja al jugador en `dir` con al menos `speed` bloques/s. Si ya había
    /// un empuje más fuerte en esa dirección, se conserva; si venía de otra
    /// dirección, se sustituye para no acumular energía sin control.
    pub fn apply_push(&mut self, dir: Vec3, speed: f32) {
        let dir = Vec3::new(dir.x, 0.0, dir.z);
        if !dir.is_finite() || !speed.is_finite() {
            return;
        }
        let len = dir.length();
        if len < 1e-5 || speed <= 0.0 {
            return;
        }
        let dir = dir / len;
        let current = self.push_vel.dot(dir);
        if current < speed {
            self.push_vel += dir * (speed - current);
        }
        // Tope de seguridad para que un contacto no lance al jugador.
        let max = tuning::PLAYER_PUSH_MAX_SPEED;
        if self.push_vel.length_squared() > max * max {
            self.push_vel = self.push_vel.normalize_or_zero() * max;
        }
    }

    /// Avanza la simulación un paso fijo de `dt` segundos.
    pub fn step(&mut self, world: &World, input: &InputCommand, dt: f32) -> StepEvents {
        if !dt.is_finite() || dt <= 0.0 {
            return StepEvents::default();
        }

        // El punto más alto se reinicia al tocar suelo. Mientras estamos en el
        // aire se conserva el máximo para medir la caída completa.
        if self.on_ground {
            self.fall_peak_y = self.position.y;
        }

        self.update_sneak(world, input.sneak, dt);
        self.update_slide(input, dt);

        if input.jump && self.on_ground {
            // Saltar corta el deslizamiento: el impulso se va en el salto.
            self.sliding = false;
            self.velocity.y = tuning::JUMP_VELOCITY;
            self.on_ground = false;
        }

        let wish = input.wish_velocity(self.sneaking);
        // Agachado sin desliz se mueve a paso lento; deslizando se conserva el
        // impulso y no se puede dirigir hasta que termine.
        let wish = if self.sliding { Vec3::ZERO } else { wish };
        let (displacement, velocity) = self.integrate(wish, dt);
        self.velocity = velocity;

        // Retroceso y empujes externos: se integran aparte del input para que
        // la fricción del suelo no los cancele de golpe. La integral exacta de
        // `v·e^(-k·t)` reparte el desplazamiento en varios ticks.
        let (knockback_step, knockback_left) =
            decay_displacement(self.knockback, tuning::KNOCKBACK_DAMPING, dt);
        self.knockback = knockback_left;
        let (push_step, push_left) =
            decay_displacement(self.push_vel, tuning::PLAYER_PUSH_DAMPING, dt);
        self.push_vel = push_left;
        let displacement = displacement + knockback_step + push_step;
        if knockback_step.y + push_step.y > 0.0 {
            // Un empuje vertical levanta los pies aunque el input no salte.
            self.on_ground = false;
        }

        let start = self.aabb();
        let swept = start.union(start.translated(displacement));
        let mut solids = Vec::with_capacity(32);
        collect_solids(world, swept, &mut solids);

        let mut events = StepEvents::default();

        // 1. Vertical: caer/aterrizar o chocar con el techo.
        let (dy, hit_y) = resolve_axis(start, displacement.y, 1, &solids, displacement.y > 0.0);
        if hit_y {
            self.velocity.y = 0.0;
        }
        let landed = hit_y && displacement.y < 0.0;
        self.on_ground = landed;
        self.position.y += dy;
        if landed {
            // Distancia desde el punto más alto del salto/desnivel. Un salto
            // normal (1.25 bloques) queda por debajo del umbral de daño.
            events.fall_distance = (self.fall_peak_y - self.position.y).max(0.0);
        }

        // 2. X, 3. Z: deslizar por las paredes. Agachado no se sale del borde.
        // Auto step-up: si un obstáculo bajo (<=0.6) bloquea el avance, se sube
        // automáticamente. También se aplica agachado/deslizándose: antes
        // `sneaking` desactivaba el step-up y el jugador se trababa en
        // escalones/losas. En el borde de una caída no se sube "al aire": se
        // exige apoyo en el destino.
        let can_step = self.on_ground;
        let aabb = self.aabb();
        let (dx, hit_x) = resolve_axis(aabb, displacement.x, 0, &solids, true);
        let edge_x = self.blocks_edge(world, aabb, Vec3::new(dx, 0.0, 0.0));
        let need_support_x = self.sneaking && !hit_x;
        if (hit_x || edge_x) && can_step && displacement.x.abs() > 1e-4 {
            let mut stepped = false;
            for &step in &[0.5_f32, 0.4, 0.3, 0.2, 0.1] {
                let raised = Vec3::new(self.position.x, self.position.y + step, self.position.z);
                let raised_aabb = Aabb::from_feet(raised, PLAYER_WIDTH, self.height());
                if solids.iter().any(|s| s.intersects(raised_aabb)) {
                    continue;
                }
                let (dx2, hit2) = resolve_axis(raised_aabb, displacement.x, 0, &solids, true);
                if !hit2 {
                    let destination = Vec3::new(
                        self.position.x + dx2,
                        self.position.y + step,
                        self.position.z,
                    );
                    let dest_aabb = Aabb::from_feet(destination, PLAYER_WIDTH, self.height());
                    if need_support_x && !has_support(world, dest_aabb) {
                        continue;
                    }
                    self.position.y += step;
                    self.position.x += dx2;
                    stepped = true;
                    break;
                }
            }
            if !stepped {
                self.velocity.x = 0.0;
            }
        } else if hit_x || edge_x {
            self.velocity.x = 0.0;
        } else {
            self.position.x += dx;
        }

        let aabb = self.aabb();
        let (dz, hit_z) = resolve_axis(aabb, displacement.z, 2, &solids, true);
        let edge_z = self.blocks_edge(world, aabb, Vec3::new(0.0, 0.0, dz));
        let need_support_z = self.sneaking && !hit_z;
        if (hit_z || edge_z) && can_step && displacement.z.abs() > 1e-4 {
            let mut stepped = false;
            for &step in &[0.5_f32, 0.4, 0.3, 0.2, 0.1] {
                let raised = Vec3::new(self.position.x, self.position.y + step, self.position.z);
                let raised_aabb = Aabb::from_feet(raised, PLAYER_WIDTH, self.height());
                if solids.iter().any(|s| s.intersects(raised_aabb)) {
                    continue;
                }
                let (dz2, hit2) = resolve_axis(raised_aabb, displacement.z, 2, &solids, true);
                if !hit2 {
                    let destination = Vec3::new(
                        self.position.x,
                        self.position.y + step,
                        self.position.z + dz2,
                    );
                    let dest_aabb = Aabb::from_feet(destination, PLAYER_WIDTH, self.height());
                    if need_support_z && !has_support(world, dest_aabb) {
                        continue;
                    }
                    self.position.y += step;
                    self.position.z += dz2;
                    stepped = true;
                    break;
                }
            }
            if !stepped {
                self.velocity.z = 0.0;
            }
        } else if hit_z || edge_z {
            self.velocity.z = 0.0;
        } else {
            self.position.z += dz;
        }

        if !self.on_ground {
            self.fall_peak_y = self.fall_peak_y.max(self.position.y);
        }
        if self.position.y < VOID_Y {
            events.fell_out = true;
        }
        events
    }

    pub fn reset(&mut self, feet: Vec3) {
        *self = Self::new(feet);
    }

    /// Aplica un empuje horizontal con colisión. Se usa para el melee: el
    /// desplazamiento es exacto (un bloque) tanto en el suelo como en el aire,
    /// y se recorta contra paredes igual que el movimiento normal.
    pub fn push(&mut self, world: &World, delta: Vec3) {
        let delta = Vec3::new(delta.x, 0.0, delta.z);
        if delta.length_squared() < 1e-8 {
            return;
        }
        let start = self.aabb();
        let swept = start.union(start.translated(delta));
        let mut solids = Vec::with_capacity(32);
        collect_solids(world, swept, &mut solids);

        let (dx, hit_x) = resolve_axis(start, delta.x, 0, &solids, true);
        self.position.x += dx;
        if hit_x {
            self.velocity.x = 0.0;
        }

        let aabb = self.aabb();
        let (dz, hit_z) = resolve_axis(aabb, delta.z, 2, &solids, true);
        self.position.z += dz;
        if hit_z {
            self.velocity.z = 0.0;
        }
    }

    /// Controla el deslizamiento: se inicia al agacharse con impulso y dura
    /// más cuanto más rápido se iba al agacharse.
    fn update_slide(&mut self, input: &InputCommand, dt: f32) {
        if self.sliding {
            self.slide_timer -= dt;
            if !input.sneak
                || !self.on_ground
                || self.slide_timer <= 0.0
                || self.horizontal_speed() <= tuning::SLIDE_END_SPEED
            {
                self.sliding = false;
                self.slide_timer = 0.0;
            }
            return;
        }

        if !input.sneak || !self.on_ground {
            return;
        }
        let speed = self.horizontal_speed();
        if speed < tuning::WALK_SPEED * tuning::SLIDE_MIN_SPEED_FACTOR {
            return;
        }
        let ratio = (speed / tuning::SPRINT_SPEED).clamp(0.0, 1.0);
        self.slide_timer = (ratio * tuning::SLIDE_MAX_TIME).max(tuning::SLIDE_MIN_TIME);
        self.sliding = true;
    }

    /// Aplica la postura y anima la altura de los ojos.
    fn update_sneak(&mut self, world: &World, sneak: bool, dt: f32) {
        if sneak {
            self.sneaking = true;
        } else if self.sneaking && self.can_stand(world) {
            self.sneaking = false;
        }

        let target = if self.sneaking {
            PLAYER_SNEAK_EYE_HEIGHT
        } else {
            PLAYER_EYE_HEIGHT
        };
        let max_step = SNEAK_TRANSITION_SPEED * dt;
        self.eye_height += (target - self.eye_height).clamp(-max_step, max_step);
    }

    /// ¿Cabe de pie en la posición actual? (si no, seguir agachado).
    fn can_stand(&self, world: &World) -> bool {
        let full = Aabb::from_feet(self.position, PLAYER_WIDTH, PLAYER_HEIGHT);
        let mut solids = Vec::with_capacity(16);
        collect_solids(world, full, &mut solids);
        !solids.iter().any(|solid| solid.intersects(full))
    }

    /// ¿El desplazamiento horizontal propuesto dejaría al jugador sin suelo?
    fn blocks_edge(&self, world: &World, aabb: Aabb, delta: Vec3) -> bool {
        if !(self.sneaking && self.on_ground) || (delta.x == 0.0 && delta.z == 0.0) {
            return false;
        }
        !has_support(world, aabb.translated(delta))
    }

    /// Integra un tick completo. Devuelve `(desplazamiento, velocidad nueva)`.
    fn integrate(&self, wish: Vec3, dt: f32) -> (Vec3, Vec3) {
        // Vertical: caída libre amortiguada. V* = -g/k es la velocidad terminal.
        let g = tuning::GRAVITY;
        let k_v = tuning::vertical_damping();
        let decay_v = (-k_v * dt).exp();
        let terminal = g / k_v;
        let new_vy = (self.velocity.y + terminal) * decay_v - terminal;
        let dy = (self.velocity.y + terminal) * (1.0 - decay_v) / k_v - terminal * dt;

        // Horizontal: en el suelo se converge rápido a la velocidad deseada; en
        // el aire el rozamiento es suave y el control, reducido; deslizando solo
        // se pierde impulso lentamente, sin dirigir.
        let target = Vec3::new(wish.x, 0.0, wish.z);
        let steering = target.length_squared() > 1e-6;
        let k_h = if self.sliding && self.on_ground {
            tuning::SLIDE_DAMPING
        } else if self.on_ground {
            tuning::ground_damping()
        } else if steering {
            tuning::air_damping() * tuning::AIR_CONTROL
        } else {
            tuning::air_damping()
        };
        let decay_h = (-k_h * dt).exp();
        let dv = Vec3::new(self.velocity.x - target.x, 0.0, self.velocity.z - target.z);
        let horizontal = target * dt + dv * ((1.0 - decay_h) / k_h);
        let new_horizontal = target + dv * decay_h;

        (
            Vec3::new(horizontal.x, dy, horizontal.z),
            Vec3::new(new_horizontal.x, new_vy, new_horizontal.z),
        )
    }
}

/// ¿Hay algo sólido justo debajo de esta caja?
fn has_support(world: &World, aabb: Aabb) -> bool {
    let probe = aabb.translated(Vec3::new(0.0, -SUPPORT_PROBE, 0.0));
    let mut solids = Vec::with_capacity(16);
    collect_solids(world, probe, &mut solids);
    solids.iter().any(|solid| solid.intersects(probe))
}

/// Integral exacta de una velocidad que decae como `v·e^(-k·t)` durante `dt`.
/// Devuelve `(desplazamiento, velocidad restante)`.
fn decay_displacement(velocity: Vec3, damping: f32, dt: f32) -> (Vec3, Vec3) {
    if !dt.is_finite() || dt <= 0.0 || !velocity.is_finite() {
        return (Vec3::ZERO, velocity);
    }
    let damping = damping.max(1e-4);
    let decay = (-damping * dt).exp();
    (velocity * ((1.0 - decay) / damping), velocity * decay)
}

/// ¿Cabe la caja al desplazarse `distance` en `dir` sin chocar con el mundo?
/// Se usa para no acumular empuje contra una pared: el jugador empujado se
/// queda quieto y el empujador conserva su propia colisión.
fn has_room(world: &World, aabb: Aabb, dir: Vec3, distance: f32) -> bool {
    let target = aabb.translated(dir * distance.max(0.01));
    let swept = aabb.union(target);
    let mut solids = Vec::with_capacity(16);
    collect_solids(world, swept, &mut solids);
    !solids.iter().any(|solid| solid.intersects(target))
}

/// Resuelve los contactos entre jugadores vivos. Cada jugador es un cilindro
/// de radio `PLAYER_RADIUS`; solo el que avanza hacia el otro le imprime
/// velocidad de empuje. No se mueve ninguna posición a mano: el desplazamiento
/// ocurre en los ticks siguientes, así que no hay teletransportes.
///
/// `wishes` es la dirección deseada por el input de cada jugador (puede ser
/// cero). Devuelve cuántos empujes se aplicaron, para tests y depuración.
pub fn resolve_player_contacts(
    world: &World,
    players: &mut [PlayerState],
    wishes: &[Vec3],
    dt: f32,
) -> usize {
    if players.len() < 2 || !dt.is_finite() || dt <= 0.0 {
        return 0;
    }
    let mut pushes = 0;
    for i in 0..players.len() {
        if players[i].health <= 0.0 {
            continue;
        }
        for j in (i + 1)..players.len() {
            if players[j].health <= 0.0 {
                continue;
            }
            let aabb_a = players[i].aabb();
            let aabb_b = players[j].aabb();
            if aabb_a.max.y <= aabb_b.min.y + 1e-4 || aabb_b.max.y <= aabb_a.min.y + 1e-4 {
                continue;
            }

            let delta = Vec3::new(
                players[j].position.x - players[i].position.x,
                0.0,
                players[j].position.z - players[i].position.z,
            );
            let distance = delta.length();
            let min_distance = PLAYER_RADIUS * 2.0;
            if distance >= min_distance - tuning::PLAYER_CONTACT_SLOP {
                continue;
            }
            let normal = if distance > 1e-5 {
                delta / distance
            } else {
                Vec3::X
            };
            let overlap = min_distance - distance;

            let wish_i = wishes.get(i).copied().unwrap_or(Vec3::ZERO);
            let wish_j = wishes.get(j).copied().unwrap_or(Vec3::ZERO);
            let approach_i = players[i].effective_velocity().dot(normal).max(0.0)
                + wish_i.dot(normal).max(0.0) * 0.5;
            let approach_j = players[j].effective_velocity().dot(-normal).max(0.0)
                + wish_j.dot(-normal).max(0.0) * 0.5;

            if approach_i > 0.05 && approach_i >= approach_j {
                let speed = (approach_i + overlap / dt).min(tuning::PLAYER_PUSH_MAX_SPEED);
                let room = has_room(world, players[j].aabb(), normal, speed * dt);
                if room {
                    players[j].apply_push(normal, speed);
                    pushes += 1;
                }
            } else if approach_j > 0.05 {
                let speed = (approach_j + overlap / dt).min(tuning::PLAYER_PUSH_MAX_SPEED);
                let room = has_room(world, players[i].aabb(), -normal, speed * dt);
                if room {
                    players[i].apply_push(-normal, speed);
                    pushes += 1;
                }
            } else {
                // Nadie avanza (por ejemplo, dos spawns solapados): separación
                // lenta y simétrica, sin cambiar la posición de golpe.
                if has_room(world, players[j].aabb(), normal, 2.0 * dt) {
                    players[j].apply_push(normal, 2.0);
                    pushes += 1;
                }
                if has_room(world, players[i].aabb(), -normal, 2.0 * dt) {
                    players[i].apply_push(-normal, 2.0);
                    pushes += 1;
                }
            }
        }
    }
    pushes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::TICK_DT;
    use crate::tuning::{TERMINAL_VELOCITY, WALK_SPEED};
    use crate::world::{Block, Floor, Material};
    use glam::Vec2;

    /// Piso infinito (en la práctica, grande) y sin bloques.
    fn flat_world() -> World {
        World {
            floor: Floor {
                min: Vec2::splat(-64.0),
                max: Vec2::splat(64.0),
                holes: vec![],
            },
            blocks: vec![],
        }
    }

    fn idle() -> InputCommand {
        InputCommand::default()
    }

    fn walk() -> InputCommand {
        InputCommand {
            forward: 1.0,
            ..Default::default()
        }
    }

    /// Un tick con el jugador ya apoyado en el piso.
    fn grounded(world: &World) -> PlayerState {
        let mut player = PlayerState::new(Vec3::ZERO);
        player.step(world, &idle(), TICK_DT);
        assert!(player.on_ground);
        player
    }

    #[test]
    fn el_salto_alcanza_el_apice_de_minecraft() {
        let world = flat_world();
        let mut player = grounded(&world);

        player.step(
            &world,
            &InputCommand {
                jump: true,
                ..Default::default()
            },
            TICK_DT,
        );
        let mut apex: f32 = 0.0;
        for _ in 0..240 {
            player.step(&world, &idle(), TICK_DT);
            apex = apex.max(player.position.y);
        }

        assert!((apex - 1.2522).abs() < 0.03, "ápice: {apex:.4}");
        assert!(player.on_ground, "debería haber aterrizado");
        assert!(player.position.y.abs() < 1e-3, "y: {}", player.position.y);
    }

    #[test]
    fn la_caida_llega_a_la_velocidad_terminal() {
        let world = flat_world();
        let mut player = PlayerState::new(Vec3::new(0.0, 1200.0, 0.0));
        for _ in 0..720 {
            player.step(&world, &idle(), TICK_DT);
        }
        let speed = -player.velocity.y;
        assert!(
            (speed - TERMINAL_VELOCITY).abs() < 1.5,
            "velocidad terminal: {speed:.2} (MC {TERMINAL_VELOCITY})"
        );
    }

    #[test]
    fn caminar_alcanza_la_velocidad_de_crucero() {
        let world = flat_world();
        let mut player = grounded(&world);
        for _ in 0..180 {
            player.step(&world, &walk(), TICK_DT);
        }
        let speed = player.horizontal_speed();
        assert!((speed - WALK_SPEED).abs() < 0.05, "crucero: {speed:.3}");
        assert!(
            player.position.z < -10.0,
            "avanzó a {:.2}",
            player.position.z
        );
    }

    #[test]
    fn la_trayectoria_no_depende_del_dt() {
        // Mismo salto con avance, en el aire todo el tiempo: la solución exacta
        // debe coincidir a cualquier frecuencia de tick.
        fn simulate(dt: f32) -> Vec3 {
            let world = flat_world();
            let mut player = grounded(&world);
            let mut input = walk();
            input.jump = true;
            player.step(&world, &input, dt);
            for _ in 1..(0.25 / dt).round() as u32 {
                player.step(&world, &walk(), dt);
            }
            player.position
        }

        let reference = simulate(TICK_DT);
        for dt in [1.0 / 20.0, 1.0 / 144.0] {
            let other = simulate(dt);
            assert!(
                (other - reference).length() < 1e-3,
                "dt {dt:.5}: {other} vs {reference}"
            );
        }
    }

    #[test]
    fn no_se_atraviesa_una_pared() {
        let mut world = flat_world();
        world.blocks.push(Block::new(
            Vec3::new(-4.0, 0.0, -3.0),
            Vec3::new(4.0, 3.0, -2.0),
            Material::Stone,
        ));
        let mut player = grounded(&world);
        for _ in 0..120 {
            player.step(&world, &walk(), TICK_DT);
        }

        let limit = -2.0 + PLAYER_WIDTH * 0.5;
        assert!(
            player.position.z >= limit - 1e-2,
            "z: {:.4}",
            player.position.z
        );
        assert!(
            player.position.y.abs() < 1e-2,
            "se coló: y={}",
            player.position.y
        );
    }

    #[test]
    fn agachado_no_se_cae_del_borde() {
        let world = World {
            floor: Floor {
                min: Vec2::splat(-2.0),
                max: Vec2::splat(2.0),
                holes: vec![],
            },
            blocks: vec![],
        };
        let mut player = grounded(&world);
        let sneaking = InputCommand {
            forward: 1.0,
            sneak: true,
            ..Default::default()
        };
        for _ in 0..240 {
            player.step(&world, &sneaking, TICK_DT);
        }

        // La caja se para cuando deja de solapar la última baldosa, es decir
        // con el centro hasta medio ancho más allá del borde.
        let limit = -2.0 - PLAYER_WIDTH * 0.5;
        assert!(
            player.position.z >= limit - 1e-2,
            "z: {:.4}",
            player.position.z
        );
        assert!(player.position.y > -1e-2, "cayó: y={}", player.position.y);
    }

    #[test]
    fn sin_agacharse_el_borde_no_frena() {
        // Contraprueba del test anterior: el mapa de 4×4 no tiene barandillas.
        let world = World {
            floor: Floor {
                min: Vec2::splat(-2.0),
                max: Vec2::splat(2.0),
                holes: vec![],
            },
            blocks: vec![],
        };
        let mut player = grounded(&world);
        // Un segundo basta para salir del borde y caer, sin llegar al respawn.
        for _ in 0..60 {
            player.step(&world, &walk(), TICK_DT);
        }
        assert!(player.position.y < -1.0, "no cayó: y={}", player.position.y);
    }

    #[test]
    fn agacharse_corriendo_se_desliza() {
        let world = flat_world();
        let mut player = grounded(&world);
        let sprint = InputCommand {
            forward: 1.0,
            sprint: true,
            ..Default::default()
        };
        for _ in 0..120 {
            player.step(&world, &sprint, TICK_DT);
        }
        let start_z = player.position.z;

        let slide = InputCommand {
            sneak: true,
            ..Default::default()
        };
        player.step(&world, &slide, TICK_DT);
        assert!(player.sliding, "no arrancó el deslizamiento");
        assert!(
            player.horizontal_speed() > WALK_SPEED,
            "perdió el impulso: {:.2}",
            player.horizontal_speed()
        );

        let mut ticks = 0;
        while player.sliding && ticks < 240 {
            player.step(&world, &slide, TICK_DT);
            ticks += 1;
        }
        let distance = (player.position.z - start_z).abs();
        assert!(ticks > 20, "deslizó solo {ticks} ticks");
        assert!(distance > 1.5, "distancia del desliz: {distance:.2}");
        assert!(player.sneaking, "debería seguir agachado tras deslizar");
    }

    #[test]
    fn el_deslizamiento_dura_mas_cuanto_mas_rapido_se_entra() {
        fn slide_from(world: &World, sprint: bool) -> (u32, f32) {
            let mut player = grounded(world);
            let run = InputCommand {
                forward: 1.0,
                sprint,
                ..Default::default()
            };
            for _ in 0..240 {
                player.step(world, &run, TICK_DT);
            }
            let start = player.position;
            let slide = InputCommand {
                sneak: true,
                ..Default::default()
            };
            player.step(world, &slide, TICK_DT);
            let mut ticks = 0;
            while player.sliding && ticks < 300 {
                player.step(world, &slide, TICK_DT);
                ticks += 1;
            }
            (ticks, (player.position - start).length())
        }

        let world = flat_world();
        let (walk_ticks, walk_distance) = slide_from(&world, false);
        let (sprint_ticks, sprint_distance) = slide_from(&world, true);
        assert!(
            sprint_ticks > walk_ticks + 5,
            "esprint {sprint_ticks} vs caminar {walk_ticks} ticks"
        );
        assert!(
            sprint_distance > walk_distance + 0.3,
            "esprint {sprint_distance:.2} vs caminar {walk_distance:.2}"
        );
    }

    #[test]
    fn el_deslizamiento_funciona_en_el_mapa_real() {
        // El mapa de prueba tiene huecos y bloques: el deslizamiento no debe
        // frenarse por la protección de borde en suelo llano.
        let world = World::test_map();
        let mut player = PlayerState::new(world.spawn());
        let sprint = InputCommand {
            forward: 1.0,
            sprint: true,
            ..Default::default()
        };
        for _ in 0..20 {
            player.step(&world, &sprint, TICK_DT);
        }
        let start = player.position;

        let slide = InputCommand {
            sneak: true,
            ..Default::default()
        };
        player.step(&world, &slide, TICK_DT);
        assert!(
            player.sliding,
            "no arrancó el deslizamiento en el mapa real"
        );

        let mut ticks = 0;
        while player.sliding && ticks < 240 {
            player.step(&world, &slide, TICK_DT);
            ticks += 1;
        }
        let distance = (player.position - start).length();
        assert!(ticks > 30, "deslizó solo {ticks} ticks");
        assert!(distance > 2.0, "distancia del desliz: {distance:.2}");
    }

    #[test]
    fn andar_agachado_no_desliza() {
        let world = flat_world();
        let mut player = grounded(&world);
        let sneak_walk = InputCommand {
            forward: 1.0,
            sneak: true,
            ..Default::default()
        };
        for _ in 0..120 {
            player.step(&world, &sneak_walk, TICK_DT);
        }
        assert!(!player.sliding, "se deslizó andando agachado");
    }

    #[test]
    fn agacharse_baja_los_ojos() {
        let world = flat_world();
        let mut player = grounded(&world);
        let sneaking = InputCommand {
            sneak: true,
            ..Default::default()
        };
        for _ in 0..30 {
            player.step(&world, &sneaking, TICK_DT);
        }
        assert!(player.sneaking);
        assert!(
            (player.eye_height - PLAYER_SNEAK_EYE_HEIGHT).abs() < 1e-3,
            "ojo: {:.4}",
            player.eye_height
        );
        assert!(player.aabb().max.y < PLAYER_HEIGHT);
    }

    #[test]
    fn no_se_puede_levantar_bajo_un_techo_bajo() {
        let mut world = flat_world();
        // Techo a 1.6: se puede estar agachado (1.5) pero no de pie (1.8).
        world.blocks.push(Block::new(
            Vec3::new(-4.0, 1.6, -4.0),
            Vec3::new(4.0, 2.0, 4.0),
            Material::Stone,
        ));
        let mut player = grounded(&world);
        let sneaking = InputCommand {
            sneak: true,
            ..Default::default()
        };
        for _ in 0..30 {
            player.step(&world, &sneaking, TICK_DT);
        }
        assert!(player.sneaking);

        for _ in 0..30 {
            player.step(&world, &idle(), TICK_DT);
        }
        assert!(player.sneaking, "se levantó a través del techo");
    }

    #[test]
    fn agachado_sube_un_escalon_bajo() {
        let mut world = flat_world();
        world.blocks.push(Block::new(
            Vec3::new(-2.0, 0.0, -2.0),
            Vec3::new(2.0, 0.5, -1.0),
            Material::Stone,
        ));
        let mut player = grounded(&world);
        let sneaking = InputCommand {
            forward: 1.0,
            sneak: true,
            ..Default::default()
        };
        for _ in 0..70 {
            player.step(&world, &sneaking, TICK_DT);
        }
        assert!(
            (player.position.y - 0.5).abs() < 1e-3,
            "no subió el escalón: y={:.3} z={:.3}",
            player.position.y,
            player.position.z
        );
        assert!(
            player.position.z < -1.0,
            "no avanzó sobre el escalón: z={:.3}",
            player.position.z
        );
    }

    #[test]
    fn el_retroceso_es_suave_y_levanta_unos_veinte_centimetros() {
        let world = flat_world();
        let mut player = grounded(&world);
        let start = player.position;
        player.apply_knockback(Vec3::new(
            tuning::MELEE_KNOCKBACK_SPEED,
            tuning::MELEE_KNOCKBACK_LIFT,
            0.0,
        ));

        let mut apex: f32 = 0.0;
        let mut max_step: f32 = 0.0;
        for _ in 0..120 {
            let before = player.position;
            player.step(&world, &idle(), TICK_DT);
            apex = apex.max(player.position.y);
            max_step = max_step.max((player.position - before).length());
        }

        assert!((apex - 0.20).abs() < 0.04, "ápice del retroceso: {apex:.3}");
        let dx = player.position.x - start.x;
        assert!((dx - 1.0).abs() < 0.08, "desplazamiento: {dx:.3}");
        assert!(max_step < 0.25, "salto por tick: {max_step:.3}");
        assert!(player.on_ground, "no aterrizó tras el retroceso");
    }

    #[test]
    fn solo_el_jugador_que_avanza_empuja_al_otro() {
        let world = flat_world();
        let mut a = grounded(&world);
        let mut b = grounded(&world);
        a.position = Vec3::ZERO;
        b.position = Vec3::new(0.5, 0.0, 0.0);
        a.velocity = Vec3::new(WALK_SPEED, 0.0, 0.0);

        let mut players = [a, b];
        let wishes = [Vec3::X, Vec3::ZERO];
        let pushes = resolve_player_contacts(&world, &mut players, &wishes, TICK_DT);
        assert_eq!(pushes, 1, "debería aplicarse un solo empuje");
        assert!(players[1].push_vel.x > 0.0, "el objetivo no recibió empuje");
        assert!(
            players[0].push_vel.length() < 1e-4,
            "el empujador no debe empujarse a sí mismo"
        );

        let mut max_step: f32 = 0.0;
        for _ in 0..60 {
            players[0].velocity = Vec3::new(WALK_SPEED, 0.0, 0.0);
            let before = players[1].position;
            players[0].step(&world, &idle(), TICK_DT);
            players[1].step(&world, &idle(), TICK_DT);
            resolve_player_contacts(&world, &mut players, &wishes, TICK_DT);
            max_step = max_step.max((players[1].position - before).length());
        }

        let separation = Vec3::new(
            players[1].position.x - players[0].position.x,
            0.0,
            players[1].position.z - players[0].position.z,
        )
        .length();
        assert!(separation > 0.58, "separación final: {separation:.3}");
        assert!(max_step < 0.30, "empuje demasiado brusco: {max_step:.3}");
    }

    #[test]
    fn dos_jugadores_quietos_solapados_se_separan_sin_saltos() {
        let world = flat_world();
        let mut a = grounded(&world);
        let mut b = grounded(&world);
        a.position = Vec3::ZERO;
        b.position = Vec3::new(0.4, 0.0, 0.0);
        let mut players = [a, b];
        let wishes = [Vec3::ZERO, Vec3::ZERO];

        let before = players[1].position;
        resolve_player_contacts(&world, &mut players, &wishes, TICK_DT);
        assert_eq!(
            players[1].position, before,
            "el contacto no debe teletransportar"
        );
        assert!(players[0].push_vel.x < 0.0);
        assert!(players[1].push_vel.x > 0.0);

        for _ in 0..120 {
            players[0].step(&world, &idle(), TICK_DT);
            players[1].step(&world, &idle(), TICK_DT);
            resolve_player_contacts(&world, &mut players, &wishes, TICK_DT);
        }
        let separation = (players[1].position.x - players[0].position.x).abs();
        assert!(separation > 0.55, "no se separaron: {separation:.3}");
    }
}
