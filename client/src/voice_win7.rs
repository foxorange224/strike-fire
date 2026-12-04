//! Chat de voz desactivado en el build de Windows 7.
//!
//! `cpal`/WASAPI requiere Windows 8 o superior, así que el target
//! `x86_64-win7-windows-gnu` usa esta implementación vacía. La interfaz es la
//! misma que la de `voice.rs` para que el resto del cliente no cambie; el
//! resto del juego (movimiento, combate, red, HUD) funciona con normalidad.

use glam::Vec3;

use crate::settings::Settings;

/// Dispositivo de audio con un ID estable y un nombre legible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceDevice {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct VoiceDevices {
    pub inputs: Vec<VoiceDevice>,
    pub outputs: Vec<VoiceDevice>,
    pub error: Option<String>,
}

/// En Windows 7 no se enumeran dispositivos porque no hay backend de voz.
pub fn enumerate_devices() -> VoiceDevices {
    VoiceDevices {
        inputs: Vec::new(),
        outputs: Vec::new(),
        error: Some("Chat de voz no disponible en Windows 7".to_string()),
    }
}

/// Stub de `VoiceChat`: mantiene el estado y la interfaz, pero no captura ni
/// reproduce audio.
#[derive(Default)]
pub struct VoiceChat {
    status: String,
}

impl VoiceChat {
    pub fn new() -> Self {
        Self {
            status: "No disponible en Windows 7".to_string(),
        }
    }

    pub fn apply(&mut self, _settings: &Settings, _devices: &VoiceDevices) {}

    pub fn set_listener(&mut self, _pos: Vec3, _yaw: f32) {}

    pub fn update_speaker(&mut self, _id: u32, _pos: Vec3, _alive: bool) {}

    pub fn retain_speakers(&mut self, _alive: &[u32]) {}

    pub fn push_frame(&mut self, _from: u32, _seq: u32, _data: &[u8]) {}

    pub fn mic_level(&mut self) -> f32 {
        0.0
    }

    pub fn poll_frames(&mut self, _ptt_down: bool, _max_frames: usize) -> Vec<(u32, Vec<u8>)> {
        Vec::new()
    }

    pub fn status(&self) -> &str {
        &self.status
    }
}
