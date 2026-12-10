//! Constantes del chat de voz compartidas por cliente y servidor.
//!
//! El audio viaja como PCM mono con signo de 16 bits a 16 kHz. Cada paquete
//! dura 20 ms (320 muestras, 640 bytes). Mantener estos valores en `common`
//! garantiza que el servidor pueda validar el tamaño y la cadencia sin
//! duplicar números mágicos.

/// Frecuencia de muestreo de la voz en red.
pub const VOICE_SAMPLE_RATE: u32 = 16_000;
/// Muestras por paquete (20 ms).
pub const VOICE_FRAME_SAMPLES: usize = 320;
/// Bytes por paquete: muestras × 2 bytes.
pub const VOICE_FRAME_BYTES: usize = VOICE_FRAME_SAMPLES * 2;
/// Tope defensivo para datagramas de voz (dos paquetes).
pub const MAX_VOICE_BYTES: usize = VOICE_FRAME_BYTES * 2;
/// Paquetes por segundo que genera un micrófono a 20 ms.
pub const VOICE_PACKETS_PER_SEC: f32 = 50.0;
/// Ráfaga máxima aceptada por el servidor antes de descartar voz.
pub const VOICE_BURST_PACKETS: f32 = 12.0;

/// Comprueba que un fragmento de voz tiene un tamaño plausible y está
/// alineado a muestras i16.
pub fn valid_voice_payload(data: &[u8]) -> bool {
    !data.is_empty() && data.len() <= MAX_VOICE_BYTES && data.len().is_multiple_of(2)
}
