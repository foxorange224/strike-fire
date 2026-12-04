//! Constantes de escala y de simulación.
//!
//! El mundo se mide en **bloques** (1.0 = lado de un bloque) y el tiempo en
//! segundos. La simulación avanza en pasos fijos de `1 / TICK_HZ` segundos.

/// Frecuencia del tick de simulación. Es el *único* sitio donde se decide:
/// cambiar a 20 Hz (Minecraft exacto) o 120 Hz es cambiar este número, porque
/// la física está expresada en unidades por segundo (ver [`crate::tuning`]).
pub const TICK_HZ: u32 = 60;

/// Duración de un tick en segundos.
pub const TICK_DT: f32 = 1.0 / TICK_HZ as f32;

/// Máximo de pasos de simulación por frame. Evita la "espiral de la muerte"
/// cuando un frame tarda demasiado (alt-tab, carga de disco).
pub const MAX_CATCHUP_STEPS: u32 = 5;

/// Lado de un bloque del mundo, en unidades de mundo.
pub const BLOCK_SIZE: f32 = 1.0;

/// Ancho (y profundidad) de la caja de colisión del jugador.
pub const PLAYER_WIDTH: f32 = 0.6;

/// Altura de la caja de colisión de pie.
pub const PLAYER_HEIGHT: f32 = 1.8;

/// Altura de los ojos de pie (desde los pies).
pub const PLAYER_EYE_HEIGHT: f32 = 1.62;

/// Altura de la caja de colisión agachado (Minecraft: 1.5).
pub const PLAYER_SNEAK_HEIGHT: f32 = 1.5;

/// Altura de los ojos agachado (Minecraft: 1.27).
pub const PLAYER_SNEAK_EYE_HEIGHT: f32 = 1.27;

/// Velocidad (bloques/s) a la que el ojo y el hitbox transicionan al agacharse.
pub const SNEAK_TRANSITION_SPEED: f32 = 12.0;

/// Holgura usada al recortar desplazamientos contra caras de bloques.
/// Sin ella el jugador queda "pegado" a la pared y las colisiones rozan.
pub const COLLISION_EPSILON: f32 = 1e-3;

/// Altura máxima de escalón que se sube automáticamente (Minecraft: 0.6, para
/// losas y escaleras). El MVP no lo usa todavía.
pub const STEP_HEIGHT: f32 = 0.6;

/// Versión del protocolo de red.
pub const PROTOCOL_VERSION: u8 = 2;
