//! Chat de voz (stub): no captura audio real.

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct VoiceChat {
    pub running: bool,
    pub volume: f32,
    pub threshold: f32,
    pub push_to_talk: bool,
}

#[allow(dead_code)]
impl VoiceChat {
    pub fn new() -> Self {
        Self {
            running: false,
            volume: 1.0,
            threshold: 0.5,
            push_to_talk: false,
        }
    }

    pub fn start(&mut self) {
        self.running = true;
        log::info!("voice chat stub");
    }

    pub fn stop(&mut self) {
        self.running = false;
        log::info!("voice chat stub");
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
    }

    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = threshold.clamp(0.0, 1.0);
    }

    pub fn set_push_to_talk(&mut self, push_to_talk: bool) {
        self.push_to_talk = push_to_talk;
    }

    pub fn status(&self) -> &'static str {
        if self.running {
            "Activo (stub)"
        } else {
            "Inactivo (stub)"
        }
    }
}

impl Default for VoiceChat {
    fn default() -> Self {
        Self::new()
    }
}
