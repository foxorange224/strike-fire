//! Chat de voz en tiempo real.
//!
//! - Captura el micrófono con `cpal`, lo mezcla a mono y lo remuestrea a
//!   16 kHz.
//! - Trocea el audio en paquetes de 20 ms (320 muestras i16) que el cliente
//!   envía por UDP al servidor; el servidor los retransmite al resto.
//! - Reproduce la voz recibida con atenuación y paneo según la posición del
//!   hablante (o en global si el ajuste está desactivado).
//!
//! Los streams de cpal se quedan en el hilo principal; los callbacks solo
//! tocan buffers compartidos con `Mutex`, nunca el socket ni la simulación.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use glam::Vec3;
use sf_common::math::look_dir;
use sf_common::voice::{
    MAX_VOICE_BYTES, VOICE_FRAME_BYTES, VOICE_FRAME_SAMPLES, VOICE_SAMPLE_RATE,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::settings::{Settings, VoiceMode};

/// Dispositivo de audio con un ID estable de cpal y un nombre legible.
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

/// Enumera micrófonos y salidas. Se llama al arrancar y al abrir Ajustes; no
/// se hace cada frame porque algunos backends tardan.
pub fn enumerate_devices() -> VoiceDevices {
    let host = cpal::default_host();
    let mut out = VoiceDevices::default();
    match host.input_devices() {
        Ok(devices) => {
            for device in devices {
                if let Ok(id) = device.id() {
                    let name = device
                        .description()
                        .map(|d| d.name().to_string())
                        .unwrap_or_else(|_| device.to_string());
                    out.inputs.push(VoiceDevice {
                        id: id.to_string(),
                        name,
                    });
                }
            }
        }
        Err(err) => out.error = Some(format!("No se pudieron listar micrófonos: {err}")),
    }
    match host.output_devices() {
        Ok(devices) => {
            for device in devices {
                if let Ok(id) = device.id() {
                    let name = device
                        .description()
                        .map(|d| d.name().to_string())
                        .unwrap_or_else(|_| device.to_string());
                    out.outputs.push(VoiceDevice {
                        id: id.to_string(),
                        name,
                    });
                }
            }
        }
        Err(err) => out.error = Some(format!("No se pudieron listar salidas: {err}")),
    }
    out.inputs.sort_by(|a, b| a.name.cmp(&b.name));
    out.outputs.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(Default)]
struct CaptureBuffer {
    /// Muestras mono a la frecuencia del dispositivo.
    samples: VecDeque<f32>,
}

struct Speaker {
    /// Muestras ya remuestreadas a la frecuencia de salida.
    queue: VecDeque<f32>,
    last_sample: f32,
    left: f32,
    right: f32,
    pos: Vec3,
    alive: bool,
    last_seen: Instant,
}

impl Default for Speaker {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            last_sample: 0.0,
            left: 0.0,
            right: 0.0,
            pos: Vec3::ZERO,
            alive: true,
            last_seen: Instant::now(),
        }
    }
}

struct Mixer {
    speakers: HashMap<u32, Speaker>,
    rate: u32,
    listener: Vec3,
    yaw: f32,
    positional: bool,
    master: f32,
    voice: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            speakers: HashMap::new(),
            rate: 48_000,
            listener: Vec3::ZERO,
            yaw: 0.0,
            positional: true,
            master: 1.0,
            voice: 1.0,
        }
    }
}

impl Mixer {
    fn recompute_gains(&mut self) {
        for speaker in self.speakers.values_mut() {
            let (left, right) = if self.positional {
                let rel = speaker.pos - self.listener;
                let dist = rel.length();
                let atten = (1.0 - dist / 42.0).clamp(0.0, 1.0).powf(1.6);
                let pan = if dist > 0.01 {
                    let forward = look_dir(self.yaw, 0.0);
                    let right = forward.cross(Vec3::Y).normalize_or_zero();
                    (rel / dist).dot(right).clamp(-1.0, 1.0) * 0.8
                } else {
                    0.0
                };
                let gain = atten * self.voice * self.master;
                (
                    ((1.0 - pan) * 0.5).sqrt() * gain,
                    ((1.0 + pan) * 0.5).sqrt() * gain,
                )
            } else {
                let gain = self.voice * self.master * std::f32::consts::FRAC_1_SQRT_2;
                (gain, gain)
            };
            speaker.left = left;
            speaker.right = right;
        }
    }

    fn push_mono(&mut self, id: u32, samples: &[f32], from_rate: u32) {
        let speaker = self.speakers.entry(id).or_insert_with(|| Speaker {
            last_seen: Instant::now(),
            alive: true,
            ..Default::default()
        });
        speaker.last_seen = Instant::now();
        if samples.is_empty() {
            return;
        }
        let ratio = from_rate as f64 / self.rate.max(1) as f64;
        let mut t = 0.0f64;
        while t < samples.len() as f64 {
            let i = t.floor() as usize;
            let frac = (t - i as f64) as f32;
            let a = if i == 0 {
                speaker.last_sample
            } else {
                samples[i - 1]
            };
            let b = samples.get(i).copied().unwrap_or(a);
            speaker.queue.push_back(a + (b - a) * frac);
            t += ratio;
        }
        speaker.last_sample = *samples.last().unwrap_or(&speaker.last_sample);
        let cap = (self.rate as usize).max(8_000);
        if speaker.queue.len() > cap {
            let excess = speaker.queue.len() - cap;
            speaker.queue.drain(..excess);
        }
    }

    fn write_stereo(&mut self, output: &mut [f32], channels: usize) {
        for frame in output.chunks_mut(channels) {
            let mut left = 0.0;
            let mut right = 0.0;
            for speaker in self.speakers.values_mut() {
                if let Some(sample) = speaker.queue.pop_front() {
                    left += sample * speaker.left;
                    right += sample * speaker.right;
                }
            }
            left = left.clamp(-1.0, 1.0);
            right = right.clamp(-1.0, 1.0);
            match frame.len() {
                0 => {}
                1 => frame[0] = (left + right) * 0.5,
                _ => {
                    frame[0] = left;
                    frame[1] = right;
                    for sample in &mut frame[2..] {
                        *sample = (left + right) * 0.5;
                    }
                }
            }
        }
    }
}

/// Margen de histéresis del micrófono abierto (6 % del nivel RMS).
const MIC_HYSTERESIS: f32 = 0.06;

/// Decide si el micrófono abierto transmite. Una vez activo, el umbral baja
/// `MIC_HYSTERESIS` para no cortar con cada pequeña caída de nivel.
fn should_transmit_open_mic(level: f32, threshold: f32, active: bool) -> bool {
    if active {
        level >= (threshold - MIC_HYSTERESIS).max(0.0)
    } else {
        level >= threshold
    }
}

pub struct VoiceChat {
    enabled: bool,
    mode: VoiceMode,
    threshold: f32,
    mic_gain: f32,
    playback_gain: f32,
    master_gain: f32,
    positional: bool,
    input_id: String,
    output_id: String,

    input_stream: Option<cpal::Stream>,
    output_stream: Option<cpal::Stream>,
    applied: Option<(bool, String, String, bool)>,
    status: String,

    capture: Arc<Mutex<CaptureBuffer>>,
    mixer: Arc<Mutex<Mixer>>,
    mic_level: Arc<AtomicU32>,

    capture_rate: u32,
    /// Cola ya remuestreada a 16 kHz lista para trocear.
    tx_samples: VecDeque<f32>,
    /// Posición del siguiente sample de salida respecto al inicio del bloque
    /// actual. Puede quedar en `[-1, 0)` al final de un bloque para
    /// interpolar la frontera cuando llegue el siguiente.
    resample_pos: f64,
    /// Último sample del bloque anterior, usado solo en esa frontera.
    resample_last: f32,

    level_shown: f32,
    /// Estado del micrófono abierto. La histéresis evita que el ruido de
    /// fondo conecte y desconecte la transmisión alrededor del umbral.
    open_mic_active: bool,
    seq: u32,
    last_poll: Instant,
}

impl Default for VoiceChat {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceChat {
    pub fn new() -> Self {
        Self {
            enabled: false,
            mode: VoiceMode::PushToTalk,
            threshold: 0.5,
            mic_gain: 1.0,
            playback_gain: 1.0,
            master_gain: 1.0,
            positional: true,
            input_id: String::new(),
            output_id: String::new(),
            input_stream: None,
            output_stream: None,
            applied: None,
            status: "Inactivo".to_string(),
            capture: Arc::new(Mutex::new(CaptureBuffer::default())),
            mixer: Arc::new(Mutex::new(Mixer::default())),
            mic_level: Arc::new(AtomicU32::new(0)),
            capture_rate: 48_000,
            tx_samples: VecDeque::new(),
            resample_pos: 0.0,
            resample_last: 0.0,
            level_shown: 0.0,
            open_mic_active: false,
            seq: 0,
            last_poll: Instant::now(),
        }
    }

    /// Sincroniza la configuración y reconstruye los streams solo cuando
    /// cambia algo que los afecta.
    pub fn apply(&mut self, settings: &Settings, devices: &VoiceDevices) {
        self.mode = settings.voice_mode;
        self.threshold = settings.voice_threshold;
        self.mic_gain = settings.mic_volume;
        self.playback_gain = settings.voice_volume;
        self.master_gain = settings.master_volume;
        self.positional = settings.voice_positional;
        {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.positional = self.positional;
                mixer.master = self.master_gain;
                mixer.voice = self.playback_gain;
                mixer.recompute_gains();
            }
        }

        let key = (
            settings.voice_enabled,
            settings.voice_input_id.clone(),
            settings.voice_output_id.clone(),
        );
        // En Android el micrófono necesita permiso en tiempo de ejecución. La
        // comprobación forma parte de la clave: cuando el usuario lo concede,
        // la clave cambia y `apply` reconstruye los streams sin reiniciar.
        #[cfg(target_os = "android")]
        let mic_ok = !settings.voice_enabled || crate::platform::android::ensure_record_audio();
        #[cfg(not(target_os = "android"))]
        let mic_ok = true;
        let key = (key.0, key.1, key.2, mic_ok);
        if self.applied.as_ref() == Some(&key) {
            return;
        }
        self.applied = Some(key);
        self.stop_streams();
        self.enabled = settings.voice_enabled;
        self.input_id = settings.voice_input_id.clone();
        self.output_id = settings.voice_output_id.clone();
        if !self.enabled {
            self.status = "Desactivado".to_string();
            return;
        }
        if devices.inputs.is_empty() && devices.outputs.is_empty() {
            self.status = "Sin dispositivos de audio".to_string();
            return;
        }
        let mut errors = Vec::new();
        if mic_ok {
            if let Err(err) = self.build_input(&self.input_id.clone()) {
                errors.push(format!("micrófono: {err}"));
            }
        } else {
            errors.push("permiso de micrófono pendiente".to_string());
        }
        if let Err(err) = self.build_output(&self.output_id.clone()) {
            errors.push(format!("salida: {err}"));
        }
        if errors.is_empty() {
            self.status = "Activo".to_string();
        } else {
            let message = errors.join("; ");
            self.status = format!("Error: {message}");
        }
    }

    fn stop_streams(&mut self) {
        self.input_stream = None;
        self.output_stream = None;
        self.tx_samples.clear();
        self.resample_pos = 0.0;
        self.resample_last = 0.0;
        self.open_mic_active = false;
        if let Ok(mut capture) = self.capture.lock() {
            capture.samples.clear();
        }
        if let Ok(mut mixer) = self.mixer.lock() {
            mixer.speakers.clear();
        }
        self.mic_level.store(0, Ordering::Relaxed);
    }

    /// Suelta micrófono y salida al suspender la actividad. La siguiente
    /// llamada a `apply` reconstruye los streams porque se olvida la clave
    /// aplicada.
    pub fn suspend(&mut self) {
        self.stop_streams();
        self.applied = None;
        self.status = "Suspendido".to_string();
    }

    fn build_input(&mut self, id: &str) -> Result<(), String> {
        let host = cpal::default_host();
        let device = if id.trim().is_empty() {
            host.default_input_device()
                .ok_or_else(|| "no hay micrófono predeterminado".to_string())?
        } else {
            let parsed = id
                .parse::<cpal::DeviceId>()
                .map_err(|e| format!("ID de micrófono inválido: {e}"))?;
            host.device_by_id(&parsed)
                .ok_or_else(|| "el micrófono ya no está disponible".to_string())?
        };
        let supported = device
            .default_input_config()
            .map_err(|e| format!("configuración de entrada: {e}"))?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        self.capture_rate = config.sample_rate.max(1);
        let channels = config.channels as usize;
        let capture = self.capture.clone();
        let level = self.mic_level.clone();
        let err_fn = |err: cpal::Error| log::warn!("stream de micrófono: {err}");

        let stream = match format {
            SampleFormat::F32 => device.build_input_stream(
                config,
                move |data: &[f32], _: &_| feed_input(data, channels, &capture, &level, |s| s),
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_input_stream(
                config,
                move |data: &[i16], _: &_| {
                    feed_input(data, channels, &capture, &level, |s| s as f32 / 32768.0)
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_input_stream(
                config,
                move |data: &[u16], _: &_| {
                    feed_input(data, channels, &capture, &level, |s| {
                        (s as f32 - 32768.0) / 32768.0
                    })
                },
                err_fn,
                None,
            ),
            other => return Err(format!("formato de entrada no soportado: {other}")),
        }
        .map_err(|e| format!("abrir micrófono: {e}"))?;
        stream
            .play()
            .map_err(|e| format!("iniciar micrófono: {e}"))?;
        self.input_stream = Some(stream);
        if let Ok(mut capture) = self.capture.lock() {
            capture.samples.clear();
        }
        Ok(())
    }

    fn build_output(&mut self, id: &str) -> Result<(), String> {
        let host = cpal::default_host();
        let device = if id.trim().is_empty() {
            host.default_output_device()
                .ok_or_else(|| "no hay salida predeterminada".to_string())?
        } else {
            let parsed = id
                .parse::<cpal::DeviceId>()
                .map_err(|e| format!("ID de salida inválido: {e}"))?;
            host.device_by_id(&parsed)
                .ok_or_else(|| "la salida ya no está disponible".to_string())?
        };
        let supported = device
            .default_output_config()
            .map_err(|e| format!("configuración de salida: {e}"))?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let rate = config.sample_rate.max(1);
        {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.rate = rate;
                mixer.speakers.clear();
            }
        }
        let mixer = self.mixer.clone();
        let err_fn = |err: cpal::Error| log::warn!("stream de salida: {err}");
        let stream = match format {
            SampleFormat::F32 => build_output_stream::<f32>(&device, config, mixer, err_fn)?,
            SampleFormat::I16 => build_output_stream::<i16>(&device, config, mixer, err_fn)?,
            SampleFormat::U16 => build_output_stream::<u16>(&device, config, mixer, err_fn)?,
            other => return Err(format!("formato de salida no soportado: {other}")),
        };
        stream.play().map_err(|e| format!("iniciar salida: {e}"))?;
        self.output_stream = Some(stream);
        Ok(())
    }

    /// Posición/oído del jugador local para el audio posicional.
    pub fn set_listener(&mut self, pos: Vec3, yaw: f32) {
        let Ok(mut mixer) = self.mixer.lock() else {
            return;
        };
        mixer.listener = pos;
        mixer.yaw = yaw;
        mixer.recompute_gains();
    }

    pub fn update_speaker(&mut self, id: u32, pos: Vec3, alive: bool) {
        let Ok(mut mixer) = self.mixer.lock() else {
            return;
        };
        let speaker = mixer.speakers.entry(id).or_default();
        speaker.pos = pos;
        speaker.alive = alive;
        speaker.last_seen = Instant::now();
        mixer.recompute_gains();
    }

    pub fn retain_speakers(&mut self, alive: &[u32]) {
        let Ok(mut mixer) = self.mixer.lock() else {
            return;
        };
        mixer.speakers.retain(|id, _| alive.contains(id));
    }

    /// Decodifica y encola un paquete de voz recibido.
    pub fn push_frame(&mut self, from: u32, _seq: u32, data: &[u8]) {
        if !self.enabled
            || data.is_empty()
            || data.len() > MAX_VOICE_BYTES
            || !data.len().is_multiple_of(2)
        {
            return;
        }
        let samples: Vec<f32> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
            .collect();
        if let Ok(mut mixer) = self.mixer.lock() {
            mixer.push_mono(from, &samples, VOICE_SAMPLE_RATE);
        }
    }

    /// Nivel suavizado del micrófono, 0..1, para la barra de prueba.
    pub fn mic_level(&mut self) -> f32 {
        let raw = f32::from_bits(self.mic_level.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        let now = Instant::now();
        let dt = (now - self.last_poll).as_secs_f32().clamp(0.0, 0.25);
        self.last_poll = now;
        let rate = if raw > self.level_shown { 18.0 } else { 6.0 };
        self.level_shown += (raw - self.level_shown) * (dt * rate).clamp(0.0, 1.0);
        self.level_shown
    }

    /// Devuelve hasta `max_frames` paquetes de 20 ms listos para enviar.
    /// `ptt_down` ya viene resuelto por la app; en modo abierto se usa el
    /// umbral con histéresis.
    pub fn poll_frames(&mut self, ptt_down: bool, max_frames: usize) -> Vec<(u32, Vec<u8>)> {
        let mut out = Vec::new();
        if !self.enabled || self.input_stream.is_none() {
            return out;
        }
        let captured: Vec<f32> = match self.capture.lock() {
            Ok(mut capture) => capture.samples.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        if !captured.is_empty() {
            self.resample_capture(&captured);
        }
        let level = self.mic_level();
        let transmitting = match self.mode {
            VoiceMode::PushToTalk => {
                self.open_mic_active = false;
                ptt_down
            }
            VoiceMode::OpenMic => {
                self.open_mic_active =
                    should_transmit_open_mic(level, self.threshold, self.open_mic_active);
                self.open_mic_active
            }
        };
        if !transmitting {
            self.tx_samples.clear();
            return out;
        }
        while self.tx_samples.len() >= VOICE_FRAME_SAMPLES && out.len() < max_frames {
            let mut pcm = Vec::with_capacity(VOICE_FRAME_BYTES);
            for _ in 0..VOICE_FRAME_SAMPLES {
                let sample = self.tx_samples.pop_front().unwrap_or(0.0) * self.mic_gain;
                let value = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
                pcm.extend_from_slice(&value.to_le_bytes());
            }
            self.seq = self.seq.wrapping_add(1);
            out.push((self.seq, pcm));
        }
        out
    }

    fn resample_capture(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        if self.capture_rate == VOICE_SAMPLE_RATE {
            self.tx_samples.extend(samples.iter().copied());
        } else {
            let step = self.capture_rate as f64 / VOICE_SAMPLE_RATE as f64;
            let len = samples.len() as f64;
            // `resample_pos` es la posición del siguiente sample de salida
            // respecto al inicio de este bloque. Si el bloque anterior terminó
            // entre dos muestras, el valor queda en [-1, 0) y aquí se
            // interpola con `resample_last`, sin duplicar ni saltar muestras.
            let mut t = self.resample_pos;
            while t < len {
                let (a, b, frac) = if t < 0.0 {
                    // Frontera: -1 es el último sample del bloque anterior y
                    // 0 el primero del actual.
                    (self.resample_last, samples[0], (t + 1.0) as f32)
                } else {
                    let i = t.floor() as usize;
                    if i + 1 >= samples.len() {
                        // Falta la muestra siguiente para interpolar; se
                        // pospone al próximo bloque en vez de repetir la
                        // última y romper la continuidad.
                        break;
                    }
                    (samples[i], samples[i + 1], (t - i as f64) as f32)
                };
                self.tx_samples.push_back(a + (b - a) * frac);
                t += step;
            }
            self.resample_pos = t - len;
            self.resample_last = *samples.last().unwrap();
        }
        let cap = VOICE_SAMPLE_RATE as usize; // 1 s de cola máxima
        if self.tx_samples.len() > cap {
            let excess = self.tx_samples.len() - cap;
            self.tx_samples.drain(..excess);
        }
    }

    pub fn status(&self) -> &str {
        &self.status
    }
}

fn feed_input<T: Copy>(
    data: &[T],
    channels: usize,
    capture: &Arc<Mutex<CaptureBuffer>>,
    level: &Arc<AtomicU32>,
    convert: impl Fn(T) -> f32,
) {
    let channels = channels.max(1);
    let Ok(mut buffer) = capture.lock() else {
        return;
    };
    let mut sum = 0.0f32;
    let mut count = 0usize;
    for frame in data.chunks(channels) {
        let sample = frame.iter().map(|s| convert(*s)).sum::<f32>() / frame.len().max(1) as f32;
        let sample = sample.clamp(-1.0, 1.0);
        buffer.samples.push_back(sample);
        sum += sample * sample;
        count += 1;
    }
    // Tope de 2 s: si el hilo principal se atasca, no crece sin límite.
    let cap = 192_000;
    if buffer.samples.len() > cap {
        let excess = buffer.samples.len() - cap;
        buffer.samples.drain(..excess);
    }
    if count > 0 {
        let rms = (sum / count as f32).sqrt().clamp(0.0, 1.0);
        level.store(rms.to_bits(), Ordering::Relaxed);
    }
}

fn build_output_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
    err_fn: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &_| {
                let mut values = vec![0.0f32; data.len()];
                if let Ok(mut mixer) = mixer.lock() {
                    mixer.write_stereo(&mut values, channels);
                }
                for (dst, src) in data.iter_mut().zip(values) {
                    *dst = T::from_sample(src);
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| format!("abrir salida: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_paneo_y_la_atenuacion_responden_a_la_posicion() {
        let mut mixer = Mixer {
            listener: Vec3::ZERO,
            yaw: 0.0,
            positional: true,
            master: 1.0,
            voice: 1.0,
            ..Default::default()
        };
        mixer.speakers.insert(
            1,
            Speaker {
                pos: Vec3::new(6.0, 0.0, 0.0),
                ..Default::default()
            },
        );
        mixer.speakers.insert(
            2,
            Speaker {
                pos: Vec3::new(-6.0, 0.0, 0.0),
                ..Default::default()
            },
        );
        mixer.recompute_gains();
        let right = &mixer.speakers[&1];
        let left = &mixer.speakers[&2];
        assert!(right.right > right.left);
        assert!(left.left > left.right);
        assert!(right.left + right.right > 0.0);
    }

    #[test]
    fn el_remuestreo_continuo_no_duplica_el_ultimo_sample() {
        let mut voice = VoiceChat::new();
        voice.capture_rate = 48_000;
        voice.resample_capture(&[0.0; 480]);
        assert_eq!(voice.tx_samples.len(), 160);
        voice.tx_samples.clear();
        voice.resample_capture(&[1.0; 480]);
        assert_eq!(voice.tx_samples.len(), 160);
        // El primer sample del segundo bloque debe ser el nuevo 1.0, no el
        // último 0.0 del bloque anterior.
        assert_eq!(voice.tx_samples[0], 1.0);
    }

    #[test]
    fn el_remuestreo_interpola_la_frontera_entre_bloques() {
        let mut voice = VoiceChat::new();
        // 44,1 kHz no es múltiplo de 16 kHz: la última muestra de un bloque
        // cae entre dos del siguiente y debe interpolarse, no repetirse.
        voice.capture_rate = 44_100;
        voice.resample_capture(&[0.0; 480]);
        voice.tx_samples.clear();
        voice.resample_capture(&[1.0; 480]);
        let first = voice.tx_samples[0];
        assert!(
            first > 0.0 && first < 1.0,
            "la frontera no se interpoló: {first}"
        );
    }

    #[test]
    fn el_microfono_abierto_tiene_histeresis() {
        assert!(!should_transmit_open_mic(0.49, 0.5, false));
        assert!(should_transmit_open_mic(0.50, 0.5, false));
        // Ya activo, sigue transmitiendo aunque baje un poco del umbral.
        assert!(should_transmit_open_mic(0.47, 0.5, true));
        assert!(!should_transmit_open_mic(0.43, 0.5, true));
        // Con umbral cero el micrófono queda siempre abierto.
        assert!(should_transmit_open_mic(0.0, 0.0, true));
    }

    #[test]
    fn el_audio_global_no_panea() {
        let mut mixer = Mixer {
            positional: false,
            ..Default::default()
        };
        mixer.speakers.insert(
            1,
            Speaker {
                pos: Vec3::new(6.0, 0.0, 0.0),
                ..Default::default()
            },
        );
        mixer.recompute_gains();
        let speaker = &mixer.speakers[&1];
        assert!((speaker.left - speaker.right).abs() < 1e-6);
    }
}
