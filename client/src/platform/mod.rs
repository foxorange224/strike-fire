//! Abstracción de plataforma.
//!
//! El backend de ventana (`winit` + `glutin`) es común a escritorio y Android.
//! Android añade la preparación del almacenamiento interno y la extracción de
//! assets antes de crear la app.

#[cfg(target_os = "android")]
pub mod android;
pub mod dialog;
pub mod gl_window;
pub mod graphics;

pub use gl_window::GlWindow;
