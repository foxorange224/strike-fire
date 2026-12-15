//! Biblioteca del servidor autoritativo.
//!
//! `sf-server` es a la vez binario (escritorio) y librería: en Android no hay
//! proceso hijo que lanzar, así que el cliente empaqueta esta biblioteca y
//! ejecuta [`sim::run`] en un hilo propio.
//!
//! El binario solo resuelve los argumentos de línea de comandos y delega en
//! [`sim::run`].

pub mod net;
pub mod session;
pub mod sim;
