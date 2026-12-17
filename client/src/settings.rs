//! Configuración persistente del cliente.
//!
//! Las opciones están descritas por [`SettingId`]: cada una sabe a qué
//! categoría pertenece, cómo se etiqueta y cómo se ajusta. La UI de Ajustes es
//! genérica y recorre esa descripción, así que añadir una opción nueva no
//! obliga a tocar el renderer.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;
use winit::keyboard::KeyCode;

use crate::touch::{TouchButton, TouchSettings};

/// Acciones que el jugador puede reasignar. El melee con clic izquierdo se
/// mantiene fijo; `F` sigue siendo el atajo de teclado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindAction {
    Forward,
    Back,
    Left,
    Right,
    Jump,
    Sneak,
    Sprint,
    Grenade,
    View,
    PushToTalk,
    LookUp,
    LookDown,
    LookLeft,
    LookRight,
}

impl BindAction {
    pub const ALL: [BindAction; 14] = [
        BindAction::Forward,
        BindAction::Back,
        BindAction::Left,
        BindAction::Right,
        BindAction::Jump,
        BindAction::Sneak,
        BindAction::Sprint,
        BindAction::Grenade,
        BindAction::View,
        BindAction::PushToTalk,
        BindAction::LookUp,
        BindAction::LookDown,
        BindAction::LookLeft,
        BindAction::LookRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BindAction::Forward => "Avanzar",
            BindAction::Back => "Retroceder",
            BindAction::Left => "Izquierda",
            BindAction::Right => "Derecha",
            BindAction::Jump => "Saltar",
            BindAction::Sneak => "Agacharse / deslizar",
            BindAction::Sprint => "Esprintar",
            BindAction::Grenade => "Granada",
            BindAction::View => "Cambiar cámara",
            BindAction::PushToTalk => "Pulsar para hablar",
            BindAction::LookUp => "Mirar arriba",
            BindAction::LookDown => "Mirar abajo",
            BindAction::LookLeft => "Mirar izquierda",
            BindAction::LookRight => "Mirar derecha",
        }
    }

    pub fn key(self, keys: &KeyBindings) -> KeyCode {
        match self {
            BindAction::Forward => keys.forward,
            BindAction::Back => keys.back,
            BindAction::Left => keys.left,
            BindAction::Right => keys.right,
            BindAction::Jump => keys.jump,
            BindAction::Sneak => keys.sneak,
            BindAction::Sprint => keys.sprint,
            BindAction::Grenade => keys.grenade,
            BindAction::View => keys.view,
            BindAction::PushToTalk => keys.push_to_talk,
            BindAction::LookUp => keys.look_up,
            BindAction::LookDown => keys.look_down,
            BindAction::LookLeft => keys.look_left,
            BindAction::LookRight => keys.look_right,
        }
    }

    pub fn set(self, keys: &mut KeyBindings, key: KeyCode) {
        match self {
            BindAction::Forward => keys.forward = key,
            BindAction::Back => keys.back = key,
            BindAction::Left => keys.left = key,
            BindAction::Right => keys.right = key,
            BindAction::Jump => keys.jump = key,
            BindAction::Sneak => keys.sneak = key,
            BindAction::Sprint => keys.sprint = key,
            BindAction::Grenade => keys.grenade = key,
            BindAction::View => keys.view = key,
            BindAction::PushToTalk => keys.push_to_talk = key,
            BindAction::LookUp => keys.look_up = key,
            BindAction::LookDown => keys.look_down = key,
            BindAction::LookLeft => keys.look_left = key,
            BindAction::LookRight => keys.look_right = key,
        }
    }
}

/// Teclas asignadas. Se guardan como `KeyCode` de winit, que serializa a un
/// nombre estable (`"KeyW"`, `"Space"`, `"ControlLeft"`...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyBindings {
    pub forward: KeyCode,
    pub back: KeyCode,
    pub left: KeyCode,
    pub right: KeyCode,
    pub jump: KeyCode,
    pub sneak: KeyCode,
    pub sprint: KeyCode,
    pub grenade: KeyCode,
    pub view: KeyCode,
    pub push_to_talk: KeyCode,
    /// Mirada con teclado: por defecto las flechas, reasignables igual que el
    /// resto (el usuario pidió que fuera configurable).
    pub look_up: KeyCode,
    pub look_down: KeyCode,
    pub look_left: KeyCode,
    pub look_right: KeyCode,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self {
            forward: KeyCode::KeyW,
            back: KeyCode::KeyS,
            left: KeyCode::KeyA,
            right: KeyCode::KeyD,
            jump: KeyCode::Space,
            // El usuario pidió invertir Shift/Ctrl: Shift esprinta y Ctrl
            // agacha/desliza. El remapeo permite volver al esquema anterior.
            sneak: KeyCode::ControlLeft,
            sprint: KeyCode::ShiftLeft,
            grenade: KeyCode::KeyG,
            view: KeyCode::F5,
            push_to_talk: KeyCode::KeyV,
            // La mirada por teclado arranca en las flechas (petición del
            // usuario); el stick derecho del mando es el otro camino.
            look_up: KeyCode::ArrowUp,
            look_down: KeyCode::ArrowDown,
            look_left: KeyCode::ArrowLeft,
            look_right: KeyCode::ArrowRight,
        }
    }
}

/// Nombre legible de una tecla para la pantalla de controles.
pub fn key_label(code: KeyCode) -> String {
    match code {
        KeyCode::Space => "Espacio".to_string(),
        KeyCode::ShiftLeft => "Shift izq.".to_string(),
        KeyCode::ShiftRight => "Shift der.".to_string(),
        KeyCode::ControlLeft => "Ctrl izq.".to_string(),
        KeyCode::ControlRight => "Ctrl der.".to_string(),
        KeyCode::AltLeft => "Alt izq.".to_string(),
        KeyCode::AltRight => "Alt der.".to_string(),
        KeyCode::ArrowUp => "Flecha arriba".to_string(),
        KeyCode::ArrowDown => "Flecha abajo".to_string(),
        KeyCode::ArrowLeft => "Flecha izquierda".to_string(),
        KeyCode::ArrowRight => "Flecha derecha".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::Enter => "Enter".to_string(),
        KeyCode::Backspace => "Retroceso".to_string(),
        KeyCode::KeyA => "A".to_string(),
        KeyCode::KeyB => "B".to_string(),
        KeyCode::KeyC => "C".to_string(),
        KeyCode::KeyD => "D".to_string(),
        KeyCode::KeyE => "E".to_string(),
        KeyCode::KeyF => "F".to_string(),
        KeyCode::KeyG => "G".to_string(),
        KeyCode::KeyH => "H".to_string(),
        KeyCode::KeyI => "I".to_string(),
        KeyCode::KeyJ => "J".to_string(),
        KeyCode::KeyK => "K".to_string(),
        KeyCode::KeyL => "L".to_string(),
        KeyCode::KeyM => "M".to_string(),
        KeyCode::KeyN => "N".to_string(),
        KeyCode::KeyO => "O".to_string(),
        KeyCode::KeyP => "P".to_string(),
        KeyCode::KeyQ => "Q".to_string(),
        KeyCode::KeyR => "R".to_string(),
        KeyCode::KeyS => "S".to_string(),
        KeyCode::KeyT => "T".to_string(),
        KeyCode::KeyU => "U".to_string(),
        KeyCode::KeyV => "V".to_string(),
        KeyCode::KeyW => "W".to_string(),
        KeyCode::KeyX => "X".to_string(),
        KeyCode::KeyY => "Y".to_string(),
        KeyCode::KeyZ => "Z".to_string(),
        KeyCode::Digit0 => "0".to_string(),
        KeyCode::Digit1 => "1".to_string(),
        KeyCode::Digit2 => "2".to_string(),
        KeyCode::Digit3 => "3".to_string(),
        KeyCode::Digit4 => "4".to_string(),
        KeyCode::Digit5 => "5".to_string(),
        KeyCode::Digit6 => "6".to_string(),
        KeyCode::Digit7 => "7".to_string(),
        KeyCode::Digit8 => "8".to_string(),
        KeyCode::Digit9 => "9".to_string(),
        KeyCode::F1 => "F1".to_string(),
        KeyCode::F2 => "F2".to_string(),
        KeyCode::F3 => "F3".to_string(),
        KeyCode::F4 => "F4".to_string(),
        KeyCode::F5 => "F5".to_string(),
        KeyCode::F6 => "F6".to_string(),
        KeyCode::F7 => "F7".to_string(),
        KeyCode::F8 => "F8".to_string(),
        KeyCode::F9 => "F9".to_string(),
        KeyCode::F10 => "F10".to_string(),
        KeyCode::F11 => "F11".to_string(),
        KeyCode::F12 => "F12".to_string(),
        other => format!("{other:?}"),
    }
}

/// Modo de captura del micrófono.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VoiceMode {
    /// Solo transmite mientras se mantiene la tecla configurada.
    #[default]
    PushToTalk,
    /// Transmite cuando el nivel supera el umbral.
    OpenMic,
}

impl VoiceMode {
    pub fn label(self) -> &'static str {
        match self {
            VoiceMode::PushToTalk => "Pulsar para hablar",
            VoiceMode::OpenMic => "Micrófono abierto",
        }
    }

    pub fn next(self) -> Self {
        match self {
            VoiceMode::PushToTalk => VoiceMode::OpenMic,
            VoiceMode::OpenMic => VoiceMode::PushToTalk,
        }
    }
}

/// Categorías de la pantalla de Ajustes. El orden es el que se dibuja a la
/// izquierda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    General,
    Video,
    Audio,
    Voice,
    /// Botones virtuales y editor visual (sobre todo táctil).
    TouchControls,
    /// Teclado, ratón y mando: sensibilidad y reasignación de teclas.
    PhysicalControls,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 6] = [
        SettingsCategory::General,
        SettingsCategory::Video,
        SettingsCategory::Audio,
        SettingsCategory::Voice,
        SettingsCategory::TouchControls,
        SettingsCategory::PhysicalControls,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsCategory::General => "General",
            SettingsCategory::Video => "Video",
            SettingsCategory::Audio => "Audio",
            SettingsCategory::Voice => "Chat de voz",
            SettingsCategory::TouchControls => "Controles táctiles",
            SettingsCategory::PhysicalControls => "Controles físicos",
        }
    }

    /// Opciones que se muestran en el panel derecho. Controles físicos añade
    /// debajo sus filas de reasignación de teclas (se dibujan aparte).
    pub fn settings(self) -> &'static [SettingId] {
        match self {
            SettingsCategory::General => &[SettingId::PlayerName, SettingId::DebugPanel],
            // En Android no hay ventanas ni F11: "Pantalla completa" no
            // tiene sentido y solo confunde en Ajustes.
            #[cfg(not(target_os = "android"))]
            SettingsCategory::Video => &[
                SettingId::Fullscreen,
                SettingId::Vsync,
                SettingId::Fov,
                SettingId::ShowFps,
                SettingId::MinimapPosition,
            ],
            #[cfg(target_os = "android")]
            SettingsCategory::Video => &[
                SettingId::Vsync,
                SettingId::Fov,
                SettingId::ShowFps,
                SettingId::MinimapPosition,
            ],
            SettingsCategory::Audio => &[
                SettingId::MasterVolume,
                SettingId::MusicVolume,
                SettingId::VoiceVolume,
            ],
            SettingsCategory::Voice => &[
                SettingId::VoiceEnabled,
                SettingId::VoiceMode,
                SettingId::VoiceInput,
                SettingId::VoiceOutput,
                SettingId::VoicePushToTalk,
                SettingId::VoiceThreshold,
                SettingId::MicVolume,
                SettingId::VoicePositional,
            ],
            SettingsCategory::TouchControls => &[SettingId::TouchEditor],
            SettingsCategory::PhysicalControls => &[SettingId::MouseSensitivity],
        }
    }
}

/// Identificador estable de una opción. La UI y el guardado usan esto, no
/// índices posicionales que se rompen al reordenar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingId {
    PlayerName,
    MouseSensitivity,
    /// Panel F3: posición, rendimiento y más. El interruptor vive en General
    /// y también se puede pulsar con F3 o con el botón táctil.
    DebugPanel,
    /// Abre el editor visual de los controles táctiles.
    TouchEditor,
    /// Solo escritorio: en Android no se muestra ni se usa (sin ventanas).
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Fullscreen,
    Vsync,
    Fov,
    ShowFps,
    MinimapPosition,
    MasterVolume,
    MusicVolume,
    VoiceVolume,
    VoiceEnabled,
    VoiceMode,
    VoiceInput,
    VoiceOutput,
    VoicePushToTalk,
    VoiceThreshold,
    MicVolume,
    VoicePositional,
}

/// Cómo se presenta y se ajusta una opción.
#[derive(Debug, Clone, Copy)]
pub enum SettingKind {
    Text,
    Slider,
    Toggle,
    Choice,
    InputDevice,
    OutputDevice,
    KeyBind(BindAction),
    /// Fila con un botón que abre otra pantalla o ejecuta una acción.
    Action,
}

impl SettingId {
    pub fn label(self) -> &'static str {
        match self {
            SettingId::PlayerName => "Nombre",
            SettingId::MouseSensitivity => "Sensibilidad",
            SettingId::DebugPanel => "Panel de depuración (F3)",
            SettingId::TouchEditor => "Editor de controles táctiles",
            SettingId::Fullscreen => "Pantalla completa",
            SettingId::Vsync => "Activar VSync",
            SettingId::Fov => "Campo de visión",
            SettingId::ShowFps => "Mostrar FPS",
            SettingId::MinimapPosition => "Configurar posición de minimapa",
            SettingId::MasterVolume => "Volumen general",
            SettingId::MusicVolume => "Volumen de música",
            SettingId::VoiceVolume => "Volumen de voz recibida",
            SettingId::VoiceEnabled => "Activar chat de voz",
            SettingId::VoiceMode => "Modo de activación",
            SettingId::VoiceInput => "Micrófono",
            SettingId::VoiceOutput => "Salida de audio",
            SettingId::VoicePushToTalk => "Tecla push-to-talk",
            SettingId::VoiceThreshold => "Umbral del micrófono",
            SettingId::MicVolume => "Volumen del micrófono",
            SettingId::VoicePositional => "Audio posicional",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SettingId::PlayerName => "Nombre que se envía al conectar",
            SettingId::MouseSensitivity => "Velocidad del ratón",
            SettingId::DebugPanel => "Posición, rendimiento y más (F3)",
            SettingId::TouchEditor => "Mueve, redimensiona y oculta los botones",
            SettingId::Fullscreen => "Sin bordes (F11)",
            SettingId::Vsync => "Reduce tirones y cortes de pantalla (Recomendado)",
            SettingId::Fov => "Campo de visión vertical",
            SettingId::ShowFps => "Contador de FPS arriba a la izquierda",
            SettingId::MinimapPosition => {
                "Mueve el minimapa en el lugar que más te resulte cómodo."
            }
            SettingId::MasterVolume => "Volumen de todos los sonidos",
            SettingId::MusicVolume => "Música base y pistas de scripts/mods",
            SettingId::VoiceVolume => "Volumen de reproducción",
            SettingId::VoiceEnabled => "Captura y reproduce voz",
            SettingId::VoiceMode => "Push-to-talk o micrófono abierto",
            SettingId::VoiceInput => "Dispositivo de captura",
            SettingId::VoiceOutput => "Dispositivo de reproducción",
            SettingId::VoicePushToTalk => "Mantener para transmitir",
            SettingId::VoiceThreshold => "Sensibilidad del micrófono",
            SettingId::MicVolume => "Ganancia de entrada",
            SettingId::VoicePositional => "Atenúa y panea por distancia",
        }
    }

    pub fn kind(self) -> SettingKind {
        match self {
            SettingId::PlayerName => SettingKind::Text,
            SettingId::MouseSensitivity
            | SettingId::Fov
            | SettingId::MasterVolume
            | SettingId::MusicVolume
            | SettingId::VoiceVolume
            | SettingId::VoiceThreshold
            | SettingId::MicVolume => SettingKind::Slider,
            SettingId::Fullscreen
            | SettingId::Vsync
            | SettingId::ShowFps
            | SettingId::DebugPanel
            | SettingId::VoiceEnabled
            | SettingId::VoicePositional => SettingKind::Toggle,
            SettingId::MinimapPosition | SettingId::TouchEditor => SettingKind::Action,
            SettingId::VoiceMode => SettingKind::Choice,
            SettingId::VoiceInput => SettingKind::InputDevice,
            SettingId::VoiceOutput => SettingKind::OutputDevice,
            SettingId::VoicePushToTalk => SettingKind::KeyBind(BindAction::PushToTalk),
        }
    }

    pub fn is_slider(self) -> bool {
        matches!(self.kind(), SettingKind::Slider)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Nombre que se envía en el handshake. El servidor lo sanea otra vez y
    /// puede añadir un sufijo si ya está en uso.
    pub player_name: String,
    pub mouse_sensitivity: f32,
    pub fov: f32,
    /// Contador de FPS en la esquina superior izquierda.
    pub show_fps: bool,
    /// Panel de depuración F3 (posición, rendimiento...). Vive en ajustes
    /// para que se pueda activar desde General, con F3 o con el botón táctil
    /// sin que haya dos estados que se pisen.
    pub debug_panel: bool,
    pub minimap_x: f32,
    pub minimap_y: f32,
    /// Volumen general (incluye voz, música y efectos).
    pub master_volume: f32,
    /// Volumen independiente del bus de música.
    pub music_volume: f32,
    /// Volumen de reproducción de la voz de otros.
    pub voice_volume: f32,
    /// Ganancia de captura del micrófono.
    pub mic_volume: f32,
    pub voice_enabled: bool,
    pub voice_mode: VoiceMode,
    /// ID estable de cpal (`alsa:hw:0,0`); vacío = dispositivo predeterminado.
    pub voice_input_id: String,
    pub voice_output_id: String,
    pub voice_threshold: f32,
    /// Si es true, la voz se atenúa/panea según la posición del hablante.
    pub voice_positional: bool,
    pub recent_server: String,
    /// Mod de piel activo, por el `id` de su `mod.lua`.
    ///
    /// - `None`: campo ausente en un `settings.json` antiguo. Se conserva el
    ///   comportamiento histórico de cargar el primer mod válido.
    /// - `Some("")`: piel procedimental, sin mods.
    /// - `Some(id)`: ese mod.
    pub skin_mod: Option<String>,
    /// Pantalla completa sin bordes. Se aplica al cambiar el ajuste y al
    /// arrancar; F11 sigue funcionando como atajo.
    pub fullscreen: bool,
    /// Sincronización vertical. Activada reduce tirones y cortes; se puede
    /// desactivar para priorizar la latencia.
    pub vsync: bool,
    /// Teclas de movimiento/combate reasignables.
    pub keys: KeyBindings,
    /// Posición, tamaño y visibilidad de los controles táctiles. Se edita en
    /// el editor visual (Ajustes → Controles táctiles).
    pub touch: TouchSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            player_name: "Jugador".to_string(),
            mouse_sensitivity: 0.095,
            fov: 75.0,
            show_fps: true,
            debug_panel: false,
            minimap_x: 0.85,
            minimap_y: 0.15,
            master_volume: 1.0,
            music_volume: 1.0,
            voice_volume: 1.0,
            mic_volume: 1.0,
            voice_enabled: false,
            voice_mode: VoiceMode::PushToTalk,
            voice_input_id: String::new(),
            voice_output_id: String::new(),
            voice_threshold: 0.5,
            voice_positional: true,
            recent_server: String::new(),
            skin_mod: None,
            fullscreen: false,
            vsync: true,
            keys: KeyBindings::default(),
            touch: TouchSettings::default(),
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

    /// Corrige valores cargados de disco: NaN, infinitos y fuera de rango.
    /// `adjust()` ya recorta, pero un `settings.json` editado a mano podía
    /// meter FOV 100000 o NaN y romper la cámara/HUD.
    pub fn validate(&mut self) {
        fn finite_or(value: f32, fallback: f32) -> f32 {
            if value.is_finite() { value } else { fallback }
        }
        let defaults = Settings::default();
        self.player_name = sf_common::nickname::sanitize_nickname(&self.player_name, "Jugador");
        self.mouse_sensitivity =
            finite_or(self.mouse_sensitivity, defaults.mouse_sensitivity).clamp(0.01, 0.5);
        self.fov = finite_or(self.fov, defaults.fov).clamp(60.0, 110.0);
        self.minimap_x = finite_or(self.minimap_x, defaults.minimap_x).clamp(0.0, 1.0);
        self.minimap_y = finite_or(self.minimap_y, defaults.minimap_y).clamp(0.0, 1.0);
        self.master_volume = finite_or(self.master_volume, defaults.master_volume).clamp(0.0, 1.0);
        self.music_volume = finite_or(self.music_volume, defaults.music_volume).clamp(0.0, 1.0);
        self.voice_volume = finite_or(self.voice_volume, defaults.voice_volume).clamp(0.0, 1.0);
        self.mic_volume = finite_or(self.mic_volume, defaults.mic_volume).clamp(0.0, 1.0);
        self.voice_threshold =
            finite_or(self.voice_threshold, defaults.voice_threshold).clamp(0.0, 1.0);
        self.voice_input_id = self.voice_input_id.trim().to_string();
        self.voice_output_id = self.voice_output_id.trim().to_string();
        if !self.recent_server.is_empty()
            && self.recent_server.parse::<std::net::SocketAddr>().is_err()
        {
            self.recent_server.clear();
        }
        self.touch.validate();
    }

    /// Ajusta una opción numérica o un interruptor. Los dispositivos y las
    /// teclas se gestionan en la UI porque necesitan listas/eventos.
    pub fn adjust(&mut self, id: SettingId, delta: i32) {
        let sign = delta.signum() as f32;
        match id {
            SettingId::MouseSensitivity => {
                self.mouse_sensitivity = (self.mouse_sensitivity + sign * 0.005).clamp(0.01, 0.5);
            }
            SettingId::Fov => self.fov = (self.fov + sign).clamp(60.0, 110.0),
            SettingId::MasterVolume => {
                self.master_volume = (self.master_volume + sign * 0.05).clamp(0.0, 1.0);
            }
            SettingId::MusicVolume => {
                self.music_volume = (self.music_volume + sign * 0.05).clamp(0.0, 1.0);
            }
            SettingId::VoiceVolume => {
                self.voice_volume = (self.voice_volume + sign * 0.05).clamp(0.0, 1.0);
            }
            SettingId::MicVolume => {
                self.mic_volume = (self.mic_volume + sign * 0.05).clamp(0.0, 1.0);
            }
            SettingId::VoiceThreshold => {
                self.voice_threshold = (self.voice_threshold + sign * 0.05).clamp(0.0, 1.0);
            }
            SettingId::Fullscreen => self.fullscreen = !self.fullscreen,
            SettingId::Vsync => self.vsync = !self.vsync,
            SettingId::ShowFps => self.show_fps = !self.show_fps,
            SettingId::DebugPanel => self.debug_panel = !self.debug_panel,
            SettingId::VoiceEnabled => self.voice_enabled = !self.voice_enabled,
            SettingId::VoicePositional => self.voice_positional = !self.voice_positional,
            SettingId::VoiceMode => {
                if delta != 0 {
                    self.voice_mode = self.voice_mode.next();
                }
            }
            SettingId::PlayerName
            | SettingId::MinimapPosition
            | SettingId::TouchEditor
            | SettingId::VoiceInput
            | SettingId::VoiceOutput
            | SettingId::VoicePushToTalk => {}
        }
        self.validate();
    }

    pub fn fraction(&self, id: SettingId) -> f32 {
        match id {
            SettingId::MouseSensitivity => (self.mouse_sensitivity - 0.01) / (0.5 - 0.01),
            SettingId::Fov => (self.fov - 60.0) / (110.0 - 60.0),
            SettingId::MasterVolume => self.master_volume,
            SettingId::MusicVolume => self.music_volume,
            SettingId::VoiceVolume => self.voice_volume,
            SettingId::MicVolume => self.mic_volume,
            SettingId::VoiceThreshold => self.voice_threshold,
            _ => 0.0,
        }
        .clamp(0.0, 1.0)
    }

    /// Fija un ajuste numérico a partir de la posición del clic en la barra.
    pub fn set_fraction(&mut self, id: SettingId, t: f32) {
        let t = t.clamp(0.0, 1.0);
        match id {
            SettingId::MouseSensitivity => {
                self.mouse_sensitivity = ((0.01 + t * (0.5 - 0.01)) / 0.005).round() * 0.005;
            }
            SettingId::Fov => self.fov = (60.0 + t * 50.0).round(),
            SettingId::MasterVolume => self.master_volume = (t * 20.0).round() / 20.0,
            SettingId::MusicVolume => self.music_volume = (t * 20.0).round() / 20.0,
            SettingId::VoiceVolume => self.voice_volume = (t * 20.0).round() / 20.0,
            SettingId::MicVolume => self.mic_volume = (t * 20.0).round() / 20.0,
            SettingId::VoiceThreshold => self.voice_threshold = (t * 20.0).round() / 20.0,
            _ => {}
        }
        self.validate();
    }

    pub fn value(&self, id: SettingId) -> String {
        match id {
            SettingId::PlayerName => self.player_name.clone(),
            SettingId::MouseSensitivity => format!("{:.3}", self.mouse_sensitivity),
            SettingId::Fov => format!("{:.0}", self.fov),
            SettingId::MasterVolume => format!("{:.0}%", self.master_volume * 100.0),
            SettingId::MusicVolume => format!("{:.0}%", self.music_volume * 100.0),
            SettingId::VoiceVolume => format!("{:.0}%", self.voice_volume * 100.0),
            SettingId::MicVolume => format!("{:.0}%", self.mic_volume * 100.0),
            SettingId::VoiceThreshold => format!("{:.0}%", self.voice_threshold * 100.0),
            SettingId::Fullscreen => yes_no(self.fullscreen),
            SettingId::Vsync => yes_no(self.vsync),
            SettingId::ShowFps => yes_no(self.show_fps),
            SettingId::DebugPanel => yes_no(self.debug_panel),
            SettingId::VoiceEnabled => yes_no(self.voice_enabled),
            SettingId::VoicePositional => yes_no(self.voice_positional),
            SettingId::VoiceMode => self.voice_mode.label().to_string(),
            SettingId::MinimapPosition | SettingId::VoiceInput | SettingId::VoiceOutput => {
                String::new()
            }
            SettingId::TouchEditor => String::new(),
            SettingId::VoicePushToTalk => key_label(self.keys.push_to_talk),
        }
    }
}

fn yes_no(value: bool) -> String {
    if value { "Si" } else { "No" }.to_string()
}

/// Estado de navegación de la pantalla de Ajustes. Vive en la app, pero el
/// renderer lo muta al hacer clic; así el teclado y el ratón comparten foco.
#[derive(Debug, Clone)]
pub struct SettingsUiState {
    pub category: SettingsCategory,
    pub selected: usize,
    pub scroll: f32,
    pub saved_timer: f32,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            category: SettingsCategory::General,
            selected: 0,
            scroll: 0.0,
            saved_timer: 0.0,
        }
    }
}

impl SettingsUiState {
    pub fn select_category(&mut self, category: SettingsCategory) {
        if self.category != category {
            self.category = category;
            self.selected = 0;
            self.scroll = 0.0;
        }
    }

    pub fn rows(&self) -> usize {
        match self.category {
            // Sensibilidad arriba, reasignaciones de teclas debajo: la fila
            // seleccionada comparte un único espacio de índices.
            SettingsCategory::PhysicalControls => {
                self.category.settings().len() + BindAction::ALL.len()
            }
            other => other.settings().len(),
        }
    }

    pub fn selected_id(&self) -> Option<SettingId> {
        self.category.settings().get(self.selected).copied()
    }

    /// Índice en `BindAction::ALL` de la fila seleccionada, si es una fila de
    /// reasignación de teclas (no una opción normal).
    pub fn selected_bind(&self) -> Option<usize> {
        if self.category != SettingsCategory::PhysicalControls {
            return None;
        }
        let base = self.category.settings().len();
        // `then_some` evalúa ya la resta: con `selected < base` habría
        // restas sin comprobar en enteros sin signo.
        if self.selected >= base {
            Some(self.selected - base)
        } else {
            None
        }
    }

    pub fn move_selection(&mut self, delta: i32) {
        let count = self.rows();
        if count == 0 {
            return;
        }
        let next = (self.selected as i32 + delta).clamp(0, count as i32 - 1) as usize;
        self.selected = next;
    }

    pub fn tick(&mut self, dt: f32) {
        self.saved_timer = (self.saved_timer - dt).max(0.0);
    }
}

/// Borrador del editor visual del minimapa. La posición se guarda normalizada
/// al aplicar; el arrastre solo mueve este borrador.
#[derive(Debug, Clone)]
pub struct MinimapEditorState {
    pub draft_x: f32,
    pub draft_y: f32,
    /// Desplazamiento entre el puntero y la esquina del minimapa mientras se
    /// arrastra, en píxeles de pantalla.
    pub drag_offset: Option<[f32; 2]>,
    pub toast_timer: f32,
}

impl Default for MinimapEditorState {
    fn default() -> Self {
        let defaults = Settings::default();
        Self {
            draft_x: defaults.minimap_x,
            draft_y: defaults.minimap_y,
            drag_offset: None,
            toast_timer: 0.0,
        }
    }
}

impl MinimapEditorState {
    /// Prepara el editor con la posición guardada actual.
    pub fn open(&mut self, settings: &Settings) {
        self.draft_x = settings.minimap_x;
        self.draft_y = settings.minimap_y;
        self.drag_offset = None;
        self.toast_timer = 0.0;
    }

    /// Vuelve al borrador a la posición predeterminada sin guardar.
    pub fn restore_default(&mut self) {
        let defaults = Settings::default();
        self.draft_x = defaults.minimap_x;
        self.draft_y = defaults.minimap_y;
        self.drag_offset = None;
    }

    pub fn tick(&mut self, dt: f32) {
        self.toast_timer = (self.toast_timer - dt).max(0.0);
    }
}

/// Control editable en el editor visual: el joystick o un botón virtual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchTarget {
    Joystick,
    Button(TouchButton),
}

impl TouchTarget {
    /// Todos los objetivos, en el orden en que se listan en el editor.
    pub fn all() -> impl Iterator<Item = TouchTarget> {
        std::iter::once(TouchTarget::Joystick)
            .chain(TouchButton::ALL.iter().copied().map(TouchTarget::Button))
    }

    pub fn label(self) -> &'static str {
        match self {
            TouchTarget::Joystick => "Joystick",
            TouchTarget::Button(button) => button.label(),
        }
    }
}

/// Borrador del editor visual de controles táctiles. El borrador se parte de
/// los ajustes guardados al abrir y solo se escribe en `Settings` al aplicar.
#[derive(Debug, Clone)]
pub struct TouchEditorState {
    pub draft: TouchSettings,
    /// Objeto seleccionado para resaltarlo en la lista lateral.
    pub selected: Option<TouchTarget>,
    /// Arrastre en curso: el objetivo y el desplazamiento entre el puntero y
    /// el centro del control, en píxeles de pantalla reales.
    pub drag: Option<(TouchTarget, [f32; 2])>,
    pub toast_timer: f32,
}

impl Default for TouchEditorState {
    fn default() -> Self {
        Self {
            draft: TouchSettings::default(),
            selected: None,
            drag: None,
            toast_timer: 0.0,
        }
    }
}

impl TouchEditorState {
    /// Prepara el editor con los ajustes guardados actuales.
    pub fn open(&mut self, settings: &Settings) {
        self.draft = settings.touch.clone();
        self.selected = None;
        self.drag = None;
        self.toast_timer = 0.0;
    }

    /// Vuelve el borrador a la configuración de fábrica sin guardarlo.
    pub fn restore_default(&mut self) {
        self.draft = TouchSettings::default();
        self.selected = None;
        self.drag = None;
    }

    pub fn tick(&mut self, dt: f32) {
        self.toast_timer = (self.toast_timer - dt).max(0.0);
    }
}

pub fn load() -> Settings {
    match fs::read_to_string("settings.json") {
        Ok(contents) => {
            let mut settings: Settings = serde_json::from_str(&contents).unwrap_or_default();
            settings.validate();
            settings
        }
        Err(_) => Settings::default(),
    }
}

pub fn save(settings: &Settings) -> io::Result<()> {
    let json = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    write_atomic(Path::new("settings.json"), json.as_bytes())
}

/// Escribe a un temporal completo y sincronizado y luego lo renombra. En
/// Unix el renombrado sustituye el destino de forma atómica; en Windows, si
/// el destino ya existe, se borra justo antes del renombrado.
fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) => {
            // `rename` de Windows no reemplaza un archivo existente.
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path)
        }
        Err(error) => {
            let _ = fs::remove_file(&tmp);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valida_nan_y_fuera_de_rango() {
        let mut s = Settings {
            mouse_sensitivity: f32::NAN,
            fov: 500.0,
            minimap_x: -3.0,
            minimap_y: f32::INFINITY,
            music_volume: f32::NAN,
            voice_volume: 2.0,
            voice_threshold: -1.0,
            mic_volume: f32::NAN,
            recent_server: "no es una dirección".to_string(),
            ..Default::default()
        };
        s.validate();
        assert_eq!(s.mouse_sensitivity, Settings::default().mouse_sensitivity);
        assert_eq!(s.fov, 110.0);
        assert_eq!(s.minimap_x, 0.0);
        assert_eq!(s.minimap_y, Settings::default().minimap_y);
        assert_eq!(s.music_volume, Settings::default().music_volume);
        assert_eq!(s.voice_volume, 1.0);
        assert_eq!(s.voice_threshold, 0.0);
        assert_eq!(s.mic_volume, Settings::default().mic_volume);
        assert!(s.recent_server.is_empty());
    }

    #[test]
    fn conserva_valores_validos() {
        let mut s = Settings {
            mouse_sensitivity: 0.2,
            fov: 90.0,
            recent_server: "127.0.0.1:27015".to_string(),
            ..Default::default()
        };
        s.validate();
        assert_eq!(s.mouse_sensitivity, 0.2);
        assert_eq!(s.fov, 90.0);
        assert_eq!(s.recent_server, "127.0.0.1:27015");
    }

    #[test]
    fn las_teclas_sobreviven_al_json() {
        let mut s = Settings::default();
        s.keys.sprint = KeyCode::ShiftRight;
        s.keys.sneak = KeyCode::KeyC;
        s.keys.push_to_talk = KeyCode::KeyB;
        let json = serde_json::to_string(&s).expect("serializa");
        assert!(json.contains("ShiftRight"));
        assert!(json.contains("KeyC"));
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert_eq!(back.keys.sprint, KeyCode::ShiftRight);
        assert_eq!(back.keys.sneak, KeyCode::KeyC);
        assert_eq!(back.keys.push_to_talk, KeyCode::KeyB);
        assert_eq!(back.keys.forward, KeyCode::KeyW);
    }

    #[test]
    fn la_mirada_por_teclado_empieza_en_las_flechas_y_es_reasignable() {
        let keys = KeyBindings::default();
        assert_eq!(keys.look_up, KeyCode::ArrowUp);
        assert_eq!(keys.look_down, KeyCode::ArrowDown);
        assert_eq!(keys.look_left, KeyCode::ArrowLeft);
        assert_eq!(keys.look_right, KeyCode::ArrowRight);

        // Las cuatro acciones existen en la lista de controles y escriben
        // sobre el campo que luego lee la cámara.
        for action in [
            BindAction::LookUp,
            BindAction::LookDown,
            BindAction::LookLeft,
            BindAction::LookRight,
        ] {
            assert!(
                BindAction::ALL.contains(&action),
                "{} debe aparecer en Controles",
                action.label()
            );
        }
        let mut keys = KeyBindings::default();
        BindAction::LookRight.set(&mut keys, KeyCode::KeyI);
        assert_eq!(BindAction::LookRight.key(&keys), KeyCode::KeyI);
        assert_eq!(keys.look_right, KeyCode::KeyI);

        // Un settings.json anterior (sin esos campos) conserva las flechas:
        // `#[serde(default)]` rellena con los valores por defecto.
        let antiguo = r#"{"player_name":"Viejo"}"#;
        let back: Settings = serde_json::from_str(antiguo).expect("deserializa antiguo");
        assert_eq!(back.keys.look_up, KeyCode::ArrowUp);
        assert_eq!(back.keys.look_down, KeyCode::ArrowDown);
        assert_eq!(back.keys.look_left, KeyCode::ArrowLeft);
        assert_eq!(back.keys.look_right, KeyCode::ArrowRight);
    }

    #[test]
    fn la_piel_elegida_sobrevive_al_json_y_el_campo_antiguo_es_none() {
        let mut s = Settings::default();
        assert_eq!(s.skin_mod, None);
        s.skin_mod = Some("mod_de_prueba".to_string());
        let json = serde_json::to_string(&s).expect("serializa");
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert_eq!(back.skin_mod.as_deref(), Some("mod_de_prueba"));

        // Un settings.json sin el campo debe conservar el modo histórico:
        // auto-seleccionar el primer mod válido.
        let antiguo = r#"{"player_name":"Viejo"}"#;
        let back: Settings = serde_json::from_str(antiguo).expect("deserializa antiguo");
        assert_eq!(back.skin_mod, None);
    }

    #[test]
    fn la_piel_predeterminada_se_guarda_como_cadena_vacia() {
        let s = Settings {
            skin_mod: Some(String::new()),
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("serializa");
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert_eq!(back.skin_mod.as_deref(), Some(""));
    }

    #[test]
    fn cada_categoria_tiene_ids_unicos_y_navegables() {
        for category in SettingsCategory::ALL {
            let mut state = SettingsUiState {
                category,
                ..Default::default()
            };
            state.move_selection(1);
            state.move_selection(-1);
            assert!(state.selected < state.rows().max(1));
            let mut seen = std::collections::HashSet::new();
            for id in category.settings() {
                assert!(seen.insert(*id), "id duplicado en {:?}", category);
            }
        }
    }

    #[test]
    fn los_sliders_recorren_todo_el_rango() {
        let mut s = Settings::default();
        for id in [
            SettingId::MouseSensitivity,
            SettingId::Fov,
            SettingId::MasterVolume,
            SettingId::MusicVolume,
            SettingId::VoiceVolume,
            SettingId::MicVolume,
            SettingId::VoiceThreshold,
        ] {
            s.set_fraction(id, 0.0);
            assert!((s.fraction(id) - 0.0).abs() < 0.06, "{id:?}");
            s.set_fraction(id, 1.0);
            assert!((s.fraction(id) - 1.0).abs() < 0.06, "{id:?}");
        }
    }

    #[test]
    fn la_musica_se_guarda_aparte_del_volumen_general() {
        let s = Settings {
            master_volume: 0.4,
            music_volume: 0.65,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("serializa");
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert_eq!(back.master_volume, 0.4);
        assert_eq!(back.music_volume, 0.65);
        assert!(
            SettingsCategory::Audio
                .settings()
                .contains(&SettingId::MusicVolume)
        );
    }

    #[test]
    fn vsync_por_defecto_y_persistencia() {
        let s = Settings::default();
        assert!(s.vsync, "VSync debe venir activado de fábrica");
        let json = serde_json::to_string(&s).expect("serializa");
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert!(back.vsync);

        // Los settings.json antiguos no tienen el campo: deben recibir el
        // valor por defecto (activado), no desactivarse.
        let antiguo = r#"{"player_name":"Viejo"}"#;
        let back: Settings = serde_json::from_str(antiguo).expect("deserializa antiguo");
        assert!(back.vsync);

        let s = Settings {
            vsync: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&s).expect("serializa");
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert!(!back.vsync);
    }

    #[test]
    fn pantalla_completa_y_vsync_estan_en_video() {
        let video = SettingsCategory::Video.settings();
        assert!(video.contains(&SettingId::Fullscreen));
        assert!(video.contains(&SettingId::Vsync));
        assert!(
            !SettingsCategory::General
                .settings()
                .contains(&SettingId::Fullscreen)
        );
        assert_eq!(
            SettingId::Vsync.description(),
            "Reduce tirones y cortes de pantalla (Recomendado)"
        );
        // En Android no hay ventanas: el ajuste no aparece en la categoría.
        #[cfg(target_os = "android")]
        assert!(!video.contains(&SettingId::Fullscreen));
    }

    #[test]
    fn la_sensibilidad_vive_en_controles_fisicos_y_f3_en_general() {
        let fisicos = SettingsCategory::PhysicalControls.settings();
        assert!(fisicos.contains(&SettingId::MouseSensitivity));
        assert!(
            !SettingsCategory::General
                .settings()
                .contains(&SettingId::MouseSensitivity)
        );
        let general = SettingsCategory::General.settings();
        assert!(general.contains(&SettingId::DebugPanel));
        assert!(matches!(SettingId::DebugPanel.kind(), SettingKind::Toggle));
        // Controles físicos: la opción ocupa la primera fila y las teclas
        // siguen debajo en el mismo espacio de índices.
        let mut state = SettingsUiState {
            category: SettingsCategory::PhysicalControls,
            ..Default::default()
        };
        assert_eq!(state.rows(), fisicos.len() + BindAction::ALL.len());
        assert_eq!(state.selected_id(), Some(SettingId::MouseSensitivity));
        assert_eq!(state.selected_bind(), None);
        state.move_selection(1);
        assert_eq!(state.selected_id(), None);
        assert_eq!(state.selected_bind(), Some(0));
    }

    #[test]
    fn la_posicion_del_minimapa_es_una_accion() {
        assert!(matches!(
            SettingId::MinimapPosition.kind(),
            SettingKind::Action
        ));
        assert!(
            SettingsCategory::Video
                .settings()
                .contains(&SettingId::MinimapPosition)
        );
    }

    #[test]
    fn el_editor_del_minimapa_restaura_sin_tocar_ajustes() {
        let s = Settings {
            minimap_x: 0.2,
            minimap_y: 0.9,
            ..Default::default()
        };
        let mut editor = MinimapEditorState::default();
        editor.open(&s);
        assert_eq!(editor.draft_x, 0.2);
        assert_eq!(editor.draft_y, 0.9);
        editor.draft_x = 0.5;
        editor.restore_default();
        assert_eq!(editor.draft_x, Settings::default().minimap_x);
        assert_eq!(editor.draft_y, Settings::default().minimap_y);
        assert_eq!(s.minimap_x, 0.2);
    }

    #[test]
    fn el_editor_tactil_se_abre_en_un_borrador_y_se_guarda() {
        use crate::touch::TouchButtonCfg;
        let mut s = Settings::default();
        s.touch.size = 1.25;
        s.touch.set_cfg(
            TouchButton::Jump,
            TouchButtonCfg {
                dx: 0.05,
                dy: -0.1,
                visible: true,
            },
        );
        let mut editor = TouchEditorState::default();
        editor.open(&s);
        assert_eq!(editor.draft.size, 1.25);
        // El borrador no toca los ajustes hasta Aplicar.
        editor.draft.size = 0.7;
        assert_eq!(s.touch.size, 1.25);
        editor.restore_default();
        assert_eq!(editor.draft.size, 1.0);

        // Roundtrip por JSON, igual que al guardar en settings.json.
        let json = serde_json::to_string(&s).expect("serializa");
        let back: Settings = serde_json::from_str(&json).expect("deserializa");
        assert_eq!(back.touch.size, 1.25);
        assert_eq!(
            back.touch.cfg(TouchButton::Jump),
            TouchButtonCfg {
                dx: 0.05,
                dy: -0.1,
                visible: true
            }
        );
        // Un settings.json antiguo, sin el campo, sigue cargando.
        let antiguo = r#"{"player_name":"Viejo"}"#;
        let back: Settings = serde_json::from_str(antiguo).expect("deserializa antiguo");
        assert_eq!(back.touch.size, 1.0);
        assert!(back.touch.joy.visible);
    }

    #[test]
    fn el_guardado_sustituye_el_archivo_sin_dejar_temporales() {
        let dir = std::env::temp_dir().join(format!(
            "strike-fire-settings-{}-{}",
            std::process::id(),
            "atomico"
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        write_atomic(&path, b"{\"fov\":90}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"fov\":90}");
        write_atomic(&path, b"{\"fov\":100}").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"fov\":100}");
        assert!(!path.with_extension("json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
