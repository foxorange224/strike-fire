//! Configuración persistente del cliente.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mouse_sensitivity: f32,
    pub fov: f32,
    pub minimap_x: f32,
    pub minimap_y: f32,
    pub voice_volume: f32,
    pub voice_threshold: f32,
    pub push_to_talk: bool,
    pub recent_server: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mouse_sensitivity: 0.095,
            fov: 75.0,
            minimap_x: 0.85,
            minimap_y: 0.15,
            voice_volume: 1.0,
            voice_threshold: 0.5,
            push_to_talk: false,
            recent_server: String::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        load()
    }

    pub fn save(&self) -> io::Result<()> {
        save(self)
    }

    pub const COUNT: usize = 7;

    pub fn adjust(&mut self, index: usize, delta: i32) {
        match index {
            0 => {
                let step = if delta > 0 { 0.005 } else { -0.005 };
                self.mouse_sensitivity = (self.mouse_sensitivity + step).clamp(0.01, 0.5);
            }
            1 => {
                let step = if delta > 0 { 1.0 } else { -1.0 };
                self.fov = (self.fov + step).clamp(60.0, 110.0);
            }
            2 => {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                self.minimap_x = (self.minimap_x + step).clamp(0.0, 1.0);
            }
            3 => {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                self.minimap_y = (self.minimap_y + step).clamp(0.0, 1.0);
            }
            4 => {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                self.voice_volume = (self.voice_volume + step).clamp(0.0, 1.0);
            }
            5 => {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                self.voice_threshold = (self.voice_threshold + step).clamp(0.0, 1.0);
            }
            6 => {
                self.push_to_talk = !self.push_to_talk;
            }
            _ => {}
        }
    }

    pub fn description(index: usize) -> &'static str {
        match index {
            0 => "Sensibilidad del ratón",
            1 => "Campo de visión (FOV)",
            2 => "Posición del minimapa X/Y",
            3 => "Posición del minimapa X/Y",
            4 => "Volumen y umbral de voz",
            5 => "Volumen y umbral de voz",
            6 => "Modo Push-to-Talk",
            _ => "",
        }
    }

    pub fn label(index: usize) -> &'static str {
        match index {
            0 => "Sensibilidad mouse",
            1 => "FOV",
            2 => "Minimapa X",
            3 => "Minimapa Y",
            4 => "Volumen voz",
            5 => "Umbral voz",
            6 => "Push-to-talk",
            _ => "",
        }
    }

    pub fn value(&self, index: usize) -> String {
        match index {
            0 => format!("{:.3}", self.mouse_sensitivity),
            1 => format!("{:.0}", self.fov),
            2 => format!("{:.2}", self.minimap_x),
            3 => format!("{:.2}", self.minimap_y),
            4 => format!("{:.2}", self.voice_volume),
            5 => format!("{:.2}", self.voice_threshold),
            6 => {
                if self.push_to_talk {
                    "Si".to_string()
                } else {
                    "No".to_string()
                }
            }
            _ => String::new(),
        }
    }
}

pub fn load() -> Settings {
    match fs::read_to_string("settings.json") {
        Ok(contents) => serde_json::from_str(&contents).unwrap_or_default(),
        Err(_) => Settings::default(),
    }
}

pub fn save(settings: &Settings) -> io::Result<()> {
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    fs::write("settings.json", json)
}
