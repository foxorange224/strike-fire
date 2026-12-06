//! Bus de música desactivado en el build de Windows 7.
//!
//! `rodio`/`cpal` no se compilan en el target `win7`; esta implementación
//! mantiene la misma interfaz que `music.rs` para que el resto del cliente no
//! cambie. El volumen de música se sigue guardando en `settings.json` y la UI
//! funciona igual, pero no se reproduce audio.

use std::path::Path;

use crate::settings::Settings;

/// Misma fórmula que la implementación real, útil para tests y diagnósticos.
#[allow(dead_code)]
pub fn bus_gain(master: f32, music: f32) -> f32 {
    (master.clamp(0.0, 1.0) * music.clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

#[derive(Default)]
pub struct MusicPlayer;

/// La interfaz es la misma que `music.rs`; algunos métodos no se usan en este
/// build porque no hay reproducción, pero deben seguir existiendo.
#[allow(dead_code)]
impl MusicPlayer {
    pub fn new() -> Self {
        Self
    }

    pub fn apply(&mut self, _settings: &Settings) {}

    pub fn play_base(&mut self) -> bool {
        false
    }

    pub fn play_file(&mut self, _path: impl AsRef<Path>, _looping: bool) -> Result<(), String> {
        Err("música no disponible en Windows 7".to_string())
    }

    pub fn stop(&mut self) {}
}
