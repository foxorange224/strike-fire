//! Bus de música independiente del chat de voz.
//!
//! El volumen de música se guarda por separado del volumen general, pero el
//! resultado final es `master * musica`: el volumen general sigue siendo el
//! control de seguridad que puede silenciarlo todo.
//!
//! El dispositivo de salida se abre de forma perezosa: si no hay ninguna
//! pista, el juego no toca el sistema de audio. Las pistas base y las que
//! añadan scripts/mods deben pasar por `play_file`, que aplica la ganancia en
//! un único punto del bus.
//!
//! Requiere un backend de audio del sistema; Windows 8.1+ incluye WASAPI.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::settings::Settings;

/// Ganancia efectiva del bus. La UI limita ambos valores a `0..=1`.
pub fn bus_gain(master: f32, music: f32) -> f32 {
    (master.clamp(0.0, 1.0) * music.clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

/// Rutas que se prueban al arrancar para música base. Si no existe ninguna,
/// el bus queda silencioso y no se abre ningún dispositivo.
const BASE_TRACKS: [&str; 4] = [
    "assets/music/base.ogg",
    "assets/music/base.wav",
    "assets/music/menu.ogg",
    "assets/music/menu.wav",
];

pub struct MusicPlayer {
    /// Se abre la primera vez que hay una pista; se mantiene viva mientras
    /// dure la partida para no recrear el dispositivo en cada canción.
    stream: Option<rodio::MixerDeviceSink>,
    /// Reproductor de la pista actual. Se recrea al cambiar de canción para
    /// que una pista infinita no bloquee el cambio.
    player: Option<rodio::Player>,
    gain: f32,
}

impl Default for MusicPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicPlayer {
    pub fn new() -> Self {
        Self {
            stream: None,
            player: None,
            gain: 1.0,
        }
    }

    /// Aplica los ajustes actuales. Es barato y se puede llamar cada frame.
    pub fn apply(&mut self, settings: &Settings) {
        self.gain = bus_gain(settings.master_volume, settings.music_volume);
        if let Some(player) = &self.player {
            player.set_volume(self.gain);
        }
    }

    /// Arranca la música base si hay algún archivo en `assets/music/`.
    /// Devuelve `false` sin tocar el audio cuando no hay pista instalada.
    /// Es idempotente: si ya hay una pista (base o de un mod) no la corta.
    pub fn play_base(&mut self) -> bool {
        if self.player.is_some() {
            return true;
        }
        for path in BASE_TRACKS {
            if Path::new(path).is_file() {
                match self.play_file(path, true) {
                    Ok(()) => return true,
                    Err(err) => log::warn!("música base {path}: {err}"),
                }
            }
        }
        false
    }

    /// Reproduce una pista por el bus de música. `looping` está pensado para
    /// música ambiental; los scripts/mods pueden pasar `false` para una
    /// reproducción de una sola vez. Sustituye la pista anterior.
    pub fn play_file(&mut self, path: impl AsRef<Path>, looping: bool) -> Result<(), String> {
        let path = path.as_ref();
        let file = File::open(path).map_err(|err| format!("no se pudo abrir: {err}"))?;

        if self.stream.is_none() {
            let stream = rodio::DeviceSinkBuilder::open_default_sink()
                .map_err(|err| format!("no se pudo abrir la salida de audio: {err}"))?;
            self.stream = Some(stream);
        }
        // Al soltar el reproductor anterior se detiene la pista en curso sin
        // esperar a que termine (importante para bucles infinitos).
        self.player = None;
        let player = rodio::Player::connect_new(
            self.stream
                .as_ref()
                .expect("el stream se acaba de abrir")
                .mixer(),
        );
        player.set_volume(self.gain);
        if looping {
            // `new_looped` rebobina al llegar al final en vez de guardar toda
            // la pista en memoria como haría `repeat_infinite`.
            let decoder = rodio::Decoder::new_looped(BufReader::new(file))
                .map_err(|err| format!("formato de audio no soportado: {err}"))?;
            player.append(decoder);
        } else {
            let decoder = rodio::Decoder::try_from(file)
                .map_err(|err| format!("formato de audio no soportado: {err}"))?;
            player.append(decoder);
        }
        log::info!(
            "música: {}{}",
            path.display(),
            if looping { " (en bucle)" } else { "" }
        );
        self.player = Some(player);
        Ok(())
    }

    /// Detiene la pista actual y libera el reproductor. El dispositivo de
    /// salida se conserva para futuras pistas.
    pub fn stop(&mut self) {
        self.player = None;
    }

    /// Detiene la música y cierra el dispositivo de salida. En Android el
    /// stream debe soltarse al suspender la actividad; `play_base` lo vuelve a
    /// abrir de forma perezosa al reanudar.
    pub fn suspend(&mut self) {
        self.player = None;
        self.stream = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_volumen_general_multiplica_al_de_musica() {
        assert_eq!(bus_gain(1.0, 1.0), 1.0);
        assert_eq!(bus_gain(0.0, 1.0), 0.0);
        assert_eq!(bus_gain(1.0, 0.0), 0.0);
        assert!((bus_gain(0.5, 0.5) - 0.25).abs() < f32::EPSILON);
        assert_eq!(bus_gain(2.0, 0.5), 0.5);
        assert_eq!(bus_gain(-1.0, 0.5), 0.0);
    }
}
