//! Código compartido entre cliente y servidor.
//!
//! Aquí vive todo lo que debe ser **idéntico** en ambos lados: constantes de
//! escala, el reloj de ticks fijo, la química del movimiento (física) y el
//! protocolo. El cliente nunca implementa su propia física: reutiliza la del
//! servidor para predecir y reconciliar.

pub mod consts;
pub mod math;
pub mod physics;
pub mod tick;
pub mod tuning;
pub mod world;
pub mod protocol;
pub mod grenade;
pub mod settings;
