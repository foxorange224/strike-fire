//! Abstracción de plataforma.
//!
//! En Fase 1 solo existe el backend de escritorio (`winit` + `glutin`). La
//! Fase 4 (Android) añadirá aquí otro módulo detrás del mismo tipo `GlWindow`,
//! sin tocar la lógica de juego ni el renderer.

pub mod dialog;
pub mod gl_window;
pub mod graphics;

pub use gl_window::GlWindow;
