//! Física del jugador.
//!
//! * [`Aabb`] — la caja de colisión.
//! * [`InputCommand`] — lo que el cliente desea hacer en un tick.
//! * [`PlayerState`] — el estado simulado y su `step()`.
//!
//! El movimiento se integra de forma **exacta** para el modelo continuo
//! (`dv/dt = a - k·v`), no con Euler. Eso hace que la trayectoria sea la misma a
//! cualquier `dt`: correr la simulación a 20, 60 o 144 Hz da el mismo salto y la
//! misma velocidad de crucero. Es la base de la reconciliación del Paso 5.

pub mod aabb;
pub mod collision;
pub mod input;
pub mod movement;
pub mod player;

pub use aabb::Aabb;
pub use input::InputCommand;
pub use movement::MovementFlags;
pub use player::{PlayerState, StepEvents};
