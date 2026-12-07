//! Carga de skins de jugador desde mods (`mods/`).
//!
//! Cada mod de piel es una carpeta dentro de `mods/` con un archivo
//! `skin.json` que nombra el modelo (`.mimodel`) y sus texturas. El loader
//! escanea `mods/`, valida cada mod y se queda con el primero válido.
//! Si no hay ningún mod válido, se usa la piel procedimental actual.

pub mod atlas;
pub mod loader;
pub mod model;
#[allow(clippy::module_inception)]
pub mod skin;
pub use self::skin::Skin;

use glam::Vec3;

/// Escalado de un píxel de modelo a bloques: 32 píxeles = 1,8 bloques.
#[allow(dead_code)]
pub(crate) const MODEL_SCALE: f32 = 1.8 / 32.0;

/// Altura del modelo en píxeles de modelo (32 = altura del personaje).
#[allow(dead_code)]
pub(crate) const MODEL_HEIGHT_PX: f32 = 32.0;

/// Pivote de la cabeza en píxeles de modelo (y del rig actual).
#[allow(dead_code)]
pub(crate) const HEAD_PIVOT_Y: f32 = 23.0;

/// Pivote del cuerpo en píxeles de modelo.
#[allow(dead_code)]
pub(crate) const BODY_PIVOT_Y: f32 = 12.0;

/// Pivote de los brazos en píxeles de modelo.
#[allow(dead_code)]
pub(crate) const ARM_PIVOT_Y: f32 = 22.0;

/// Pivote de las piernas en píxeles de modelo.
#[allow(dead_code)]
pub(crate) const LEG_PIVOT_Y: f32 = 12.0;

/// Unidades del modelo por bloque.
#[allow(dead_code)]
pub(crate) const MODEL_UNITS_PER_BLOCK: f32 = 16.0;

/// Rota 180° alrededor de Y para que el modelo mire hacia -Z (el modelo
/// de Modelbench mira hacia +Z).
#[allow(dead_code)]
pub(crate) const YAW_FLIP_DEG: f32 = 180.0;

/// Umbral de alpha para descartar fragmentos transparentes (corte alfa).
#[allow(dead_code)]
pub(crate) const ALPHA_CUTOFF: f32 = 0.5;

/// Altura de los pies respecto a la base del modelo (en píxeles de modelo).
#[allow(dead_code)]
pub(crate) const FEET_Y: f32 = 0.0;

/// Convertir grados a radianes.
#[inline]
#[allow(dead_code)]
pub(crate) fn deg_to_rad(deg: f32) -> f32 {
    deg.to_radians()
}

/// Convierte una posición del modelo (centrada en los pies, mira +Z) a la
/// convención del juego (centrada en los pies, mira -Z, Y hacia arriba).
///
/// El modelo de Modelbench tiene los pies en y=0 y mira +Z. El juego espera
/// y=0 en los pies y mira -Z. Por tanto solo hay que aplicar un giro de 180°
/// alrededor de Y, que se hace en la matriz raíz del jugador.
#[inline]
#[allow(dead_code)]
pub(crate) fn model_pos(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}
