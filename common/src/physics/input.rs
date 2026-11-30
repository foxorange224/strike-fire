//! Intención de movimiento de un jugador en un tick.
//!
//! Es el contrato entre cliente y servidor del Paso 5: el cliente manda
//! `InputCommand` (no posiciones) y el servidor la simula. Por eso solo contiene
//! ejes, botones y la orientación, nada de estado.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::math::look_dir;
use crate::tuning::{SNEAK_SPEED, SPRINT_SPEED, WALK_SPEED};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InputCommand {
    /// Adelante (+) / atrás (-), en `[-1, 1]`.
    pub forward: f32,
    /// Derecha (+) / izquierda (-), en `[-1, 1]`.
    pub strafe: f32,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    /// Guiñada en grados; define hacia dónde es "adelante".
    pub yaw: f32,
    /// Cabeceo en grados (solo renderizado de otros jugadores).
    pub pitch: f32,
}

impl Default for InputCommand {
    fn default() -> Self {
        Self {
            forward: 0.0,
            strafe: 0.0,
            jump: false,
            sneak: false,
            sprint: false,
            yaw: 0.0,
            pitch: 0.0,
        }
    }
}

impl InputCommand {
    /// Dirección horizontal deseada, normalizada solo si el vector de entrada
    /// supera la unidad (así la diagonal no es más rápida que la recta).
    pub fn wish_dir(&self) -> Vec3 {
        let forward = look_dir(self.yaw, 0.0);
        let right = forward.cross(Vec3::Y);
        let mut dir = forward * self.forward.clamp(-1.0, 1.0) + right * self.strafe.clamp(-1.0, 1.0);
        let len = dir.length();
        if len > 1.0 {
            dir /= len;
        }
        dir
    }

    /// Velocidad de crucero que el jugador intenta alcanzar.
    pub fn wish_velocity(&self, sneaking: bool) -> Vec3 {
        let speed = if sneaking {
            SNEAK_SPEED
        } else if self.sprint {
            SPRINT_SPEED
        } else {
            WALK_SPEED
        };
        self.wish_dir() * speed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_cero_avanza_hacia_z_negativa() {
        let input = InputCommand {
            forward: 1.0,
            ..Default::default()
        };
        let dir = input.wish_dir();
        assert!((dir - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-6, "{dir}");
    }

    #[test]
    fn la_diagonal_no_es_mas_rapida() {
        let input = InputCommand {
            forward: 1.0,
            strafe: 1.0,
            ..Default::default()
        };
        assert!((input.wish_dir().length() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn agachado_tiene_prioridad_sobre_esprintar() {
        let input = InputCommand {
            forward: 1.0,
            sprint: true,
            ..Default::default()
        };
        assert!((input.wish_velocity(true).length() - SNEAK_SPEED).abs() < 1e-6);
        assert!((input.wish_velocity(false).length() - SPRINT_SPEED).abs() < 1e-6);
    }
}
