//! Código compartido entre cliente y servidor.
//!
//! Aquí vive todo lo que debe ser **idéntico** en ambos lados: constantes de
//! escala, el reloj de ticks fijo, la química del movimiento (física) y el
//! protocolo. El cliente nunca implementa su propia física: reutiliza la del
//! servidor para predecir y reconciliar.

pub mod chat;
pub mod combat;
pub mod consts;
pub mod grenade;
pub mod lua;
pub mod math;
pub mod nickname;
pub mod physics;
pub mod protocol;
pub mod script;
pub mod seq;
pub mod settings;
pub mod tick;
pub mod tuning;
pub mod voice;
pub mod world;
