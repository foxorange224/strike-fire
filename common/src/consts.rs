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
pub const PROTOCOL_VERSION: u8 = 6;

/// Snapshots por segundo. Debe dividir [`TICK_HZ`] para que el servidor no
/// acumule restos entre rondas.
pub const SNAPSHOT_HZ: u32 = 30;

/// Ticks que pasan entre dos snapshots consecutivos (2 a 60 Hz).
pub const SNAPSHOT_EVERY_TICKS: u64 = (TICK_HZ / SNAPSHOT_HZ) as u64;

/// Historial de inputs del cliente para medir el RTT con el acuse del servidor.
pub const INPUT_HISTORY: usize = 128;

/// Snapshots que conserva el cliente para interpolar.
pub const SNAPSHOT_BUFFER: usize = 6;

/// Retraso de render respecto al reloj del servidor, en segundos.
pub const INTERPOLATION_DELAY: f32 = 0.100;

/// Extrapolación máxima cuando todavía no ha llegado el siguiente snapshot.
pub const MAX_EXTRAPOLATION: f32 = 0.100;

/// Ventana en la que se guarda el offset máximo de reloj. Un pico de latencia
/// no debe retrasar el render de forma permanente.
pub const CLOCK_OFFSET_WINDOW: f64 = 2.0;

/// Margen para esperar un `BlockChanged` contiguo antes de pedir el mundo
/// completo.
pub const WORLD_CHANGE_GRACE: std::time::Duration = std::time::Duration::from_millis(250);

/// Cadencia mínima entre peticiones de resincronización del mundo.
pub const WORLD_RESYNC_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(1);

/// Cambios de bloque adelantados que el cliente conserva en cola.
pub const WORLD_CHANGE_QUEUE: usize = 32;

/// Tamaño objetivo de un fragmento `WorldState` serializado. El margen hasta
/// el MTU práctico (~1200 bytes) absorbe la cabecera IP/UDP.
pub const WORLD_STATE_TARGET_BYTES: usize = 1000;

/// Tope de validación para un datagrama `WorldState` serializado.
pub const WORLD_STATE_MAX_BYTES: usize = 1200;

/// Límite de fragmentos aceptados de un mismo `WorldState`.
pub const WORLD_STATE_MAX_PARTS: u16 = 1024;
