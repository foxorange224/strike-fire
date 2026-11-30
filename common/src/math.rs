//! Utilidades matemáticas compartidas (re-exporta `glam`) y convenciones de
//! orientación.

pub use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

pub const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0;
pub const RAD_TO_DEG: f32 = 180.0 / std::f32::consts::PI;

/// Límite de cabeceo (mirar arriba/abajo) para no invertir la cámara.
pub const MAX_PITCH_DEG: f32 = 89.0;

/// Vector unitario al que mira la cámara.
///
/// Convención: `yaw = 0` mira hacia **-Z**; `yaw` crece hacia la izquierda
/// (positivo = girar a la izquierda, como un ángulo matemático alrededor del
/// eje Y). `pitch` positivo = mirar hacia arriba.
pub fn look_dir(yaw_deg: f32, pitch_deg: f32) -> Vec3 {
    let yaw = yaw_deg * DEG_TO_RAD;
    let pitch = pitch_deg * DEG_TO_RAD;
    let cos_pitch = pitch.cos();
    Vec3::new(-yaw.sin() * cos_pitch, pitch.sin(), -yaw.cos() * cos_pitch)
}

/// Envuelve el ángulo de guiñada a `(-180, 180]`.
pub fn wrap_yaw(mut yaw_deg: f32) -> f32 {
    yaw_deg %= 360.0;
    if yaw_deg > 180.0 {
        yaw_deg -= 360.0;
    } else if yaw_deg <= -180.0 {
        yaw_deg += 360.0;
    }
    yaw_deg
}

/// Limita el cabeceo a `[-MAX_PITCH_DEG, MAX_PITCH_DEG]`.
pub fn clamp_pitch(pitch_deg: f32) -> f32 {
    pitch_deg.clamp(-MAX_PITCH_DEG, MAX_PITCH_DEG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_cero_mira_hacia_z_negativa() {
        let dir = look_dir(0.0, 0.0);
        assert!((dir - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-6, "{dir}");
    }

    #[test]
    fn yaw_positivo_giro_a_la_izquierda() {
        let dir = look_dir(90.0, 0.0);
        assert!((dir - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-6, "{dir}");
    }

    #[test]
    fn pitch_positivo_mira_arriba() {
        assert!(look_dir(0.0, 45.0).y > 0.5);
    }
}
