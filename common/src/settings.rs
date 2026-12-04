//! Configuración persistente del cliente.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mouse_sensitivity: f32,
    pub fov: f32,
    pub minimap_x: f32,
    pub minimap_y: f32,
    pub voice_input_device: String,
    pub voice_volume: f32,
    pub voice_threshold: f32,
    pub push_to_talk: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mouse_sensitivity: 0.095,
            fov: 75.0,
            minimap_x: 0.85,
            minimap_y: 0.15,
            voice_input_device: String::from("default"),
            voice_volume: 1.0,
            voice_threshold: 0.5,
            push_to_talk: false,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        load()
    }

    pub fn save(&self) -> std::io::Result<()> {
        save(self)
    }
}

pub fn config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return Some(PathBuf::from(home).join(".config"));
        }
    }
    None
}

pub fn settings_path() -> PathBuf {
    match config_dir() {
        Some(dir) => dir.join("strike-fire").join("settings.json"),
        None => PathBuf::from("settings.json"),
    }
}

pub fn load() -> Settings {
    let path = settings_path();
    match fs::read_to_string(&path) {
        Ok(contents) => serde_json::from_str(&contents).unwrap_or_default(),
        Err(_) => Settings::default(),
    }
}

pub fn save(settings: &Settings) -> std::io::Result<()> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    fs::write(path, json)
}

impl Settings {
    pub const COUNT: usize = 8;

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
            4 => {}
            5 => {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                self.voice_volume = (self.voice_volume + step).clamp(0.0, 1.0);
            }
            6 => {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                self.voice_threshold = (self.voice_threshold + step).clamp(0.0, 1.0);
            }
            7 => {
                self.push_to_talk = !self.push_to_talk;
            }
            _ => {}
        }
    }

    pub fn label(index: usize) -> &'static str {
        match index {
            0 => "Sensibilidad mouse",
            1 => "FOV",
            2 => "Minimapa X",
            3 => "Minimapa Y",
            4 => "Dispositivo de voz",
            5 => "Volumen voz",
            6 => "Umbral voz",
            7 => "Push-to-talk",
            _ => "",
        }
    }

    pub fn value(&self, index: usize) -> String {
        match index {
            0 => format!("{:.3}", self.mouse_sensitivity),
            1 => format!("{:.0}", self.fov),
            2 => format!("{:.2}", self.minimap_x),
            3 => format!("{:.2}", self.minimap_y),
            4 => self.voice_input_device.clone(),
            5 => format!("{:.2}", self.voice_volume),
            6 => format!("{:.2}", self.voice_threshold),
            7 => {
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
