//! Bucle de aplicación.
//!
//! Aquí se unen el reloj de tick fijo, la entrada, la física del jugador, la
//! cámara y el renderer. El render va a la velocidad del monitor; la física
//! solo avanza en pasos de `TICK_DT`, tantos como indique el acumulador.

use crate::chat::ChatState;
use crate::music::MusicPlayer;
use crate::settings::{
    BindAction, MinimapEditorState, SettingId, SettingKind, Settings, SettingsCategory,
    SettingsUiState, TouchEditorState,
};
use crate::ui::{TextFieldId, TextFields};
use crate::voice::{VoiceChat, VoiceDevices, enumerate_devices};
use glam::{Vec2, Vec3};
use sf_common::chat::{COMMANDS, ChatCommand, ChatLine, parse_command};
use sf_common::combat::raycast_player;
use sf_common::consts::{
    MAX_CATCHUP_STEPS, PLAYER_EYE_HEIGHT, PLAYER_SNEAK_EYE_HEIGHT, TICK_DT, TICK_HZ,
    WORLD_CHANGE_GRACE, WORLD_CHANGE_QUEUE, WORLD_RESYNC_COOLDOWN, WORLD_STATE_MAX_PARTS,
};
use sf_common::grenade::Grenade;
use sf_common::lua::{ModAction, ModPose, ModRuntime, ModState};
use sf_common::math::{look_dir, wrap_yaw};
use sf_common::physics::{InputCommand, PlayerState};
use sf_common::protocol::{
    NetBlock, NetFloor, NetHole, PlayerState as NetPlayerState, ServerMsg, Team, WorldStateChunk,
};
use sf_common::seq::is_newer;
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::tuning::WALK_SPEED;
use sf_common::world::{Block, Floor, Material, World};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseScrollDelta, Touch, TouchPhase, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, DeviceEvents};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::WindowId;

use crate::gamepad::{GamepadState, LOOK_PIXELS_PER_SECOND};
use crate::input::InputState;
use crate::loading::{
    LOAD_JOIN_MAP_TIMEOUT, LOAD_STAGE_MIN, LoadOrigin, LoadStage, loading_progress,
};
use crate::platform::{GlWindow, dialog, graphics};
use crate::ragdoll::Ragdoll;
use crate::render::player::PlayerView;
use crate::render::skin::loader::{self, ModCatalog};
use crate::render::{
    MapAction, MinimapEditorAction, ModsAction, Renderer, ScoreboardData, TouchEditorAction,
};
use crate::touch::{LOOK_SENS_MUL, PointerKind, TAP_SLOP, TouchButton, TouchLayout, TouchState};
use crate::view::Camera;
use glow::HasContext;
use sf_common::combat::{HitZone, closest_zone};
use sf_common::protocol::DeathInfo;
use sf_common::tuning::MELEE_COOLDOWN_SECS;

const WINDOW_TITLE: &str = "Strike Fire";
const WINDOW_WIDTH: u32 = 1280;
const WINDOW_HEIGHT: u32 = 720;

/// Ventana para detectar el doble toque de `W` (esprintar).
const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(320);

/// Distancia a la que se coloca la cámara en tercera persona (F5).
const THIRD_PERSON_DISTANCE: f32 = 3.4;
/// Alcance máximo con el que se busca el punto bajo la mira en tercera
/// persona. Si no hay nada delante se apunta a esa distancia.
const AIM_MAX_DISTANCE: f32 = 200.0;

/// Duración del colapso visual al morir. Solo afecta a la cámara, la mano y el
/// modelo; el respawn sigue dependiendo del servidor (3 s).
const DEATH_FALL_SECS: f32 = 1.2;

/// Extra de campo de visión que se abre mientras se desliza, para que el
/// desplazamiento se note en primera persona.
const SLIDE_FOV_KICK: f32 = 5.0;

/// Velocidad mínima para que el cuerpo se oriente hacia el movimiento.
const BODY_TURN_MIN_SPEED: f32 = 0.25;
/// Fracción del ángulo hacia el movimiento que gira el cuerpo; el resto lo
/// compensa la cabeza, así que se sigue mirando donde apunta la cámara.
const BODY_TURN_FACTOR: f32 = 0.55;
/// Guiñada del cuerpo: la de la cámara, desviada hacia la dirección real del
/// movimiento (hacia el lado al que se anda de lado, como en Minecraft).
fn body_target_yaw(camera_yaw: f32, horizontal_velocity: Vec3, speed: f32) -> f32 {
    if speed < BODY_TURN_MIN_SPEED {
        return camera_yaw;
    }
    let forward = look_dir(camera_yaw, 0.0);
    let right = forward.cross(Vec3::Y);
    let ahead = horizontal_velocity.dot(forward) / speed;
    let side = horizontal_velocity.dot(right) / speed;
    // Con `ahead` acotado, caminar hacia atrás no gira el cuerpo de espaldas.
    let offset = (-side).atan2(ahead.max(0.25)) * BODY_TURN_FACTOR;
    wrap_yaw(camera_yaw + offset.to_degrees())
}

/// Componentes del vector de movimiento deseado respecto a la mirada:
/// `(adelante, derecha)`. Un valor negativo en el primero es retroceso.
fn movement_axes(move_dir: Vec2, yaw: f32) -> (f32, f32) {
    let forward = look_dir(yaw, 0.0);
    let right = forward.cross(Vec3::Y);
    (
        (move_dir.x * forward.x + move_dir.y * forward.z).clamp(-1.0, 1.0),
        (move_dir.x * right.x + move_dir.y * right.z).clamp(-1.0, 1.0),
    )
}

/// Amplitud del ciclo de caminar de un remoto, a partir de su velocidad real y
/// de los flags autoritativos. Se usa como objetivo del suavizado.
fn remote_walk_target(p: &NetPlayerState) -> f32 {
    if !p.movement.moving() || !p.movement.on_ground() {
        return 0.0;
    }
    let speed = Vec3::new(p.vel.x, 0.0, p.vel.z).length();
    let base = (speed / WALK_SPEED).clamp(0.0, 1.0);
    if p.movement.sprinting() {
        base.max(1.2)
    } else {
        base
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    FirstPerson,
    ThirdPersonClassic,
    ThirdPersonOverShoulder,
    ThirdPersonFace,
}

impl ViewMode {
    fn toggled(self) -> Self {
        match self {
            ViewMode::FirstPerson => ViewMode::ThirdPersonClassic,
            ViewMode::ThirdPersonClassic => ViewMode::ThirdPersonOverShoulder,
            ViewMode::ThirdPersonOverShoulder => ViewMode::ThirdPersonFace,
            ViewMode::ThirdPersonFace => ViewMode::FirstPerson,
        }
    }

    fn label(self) -> &'static str {
        match self {
            ViewMode::FirstPerson => "primera persona",
            ViewMode::ThirdPersonClassic => "tercera persona",
            ViewMode::ThirdPersonOverShoulder => "tercera persona (hombro)",
            ViewMode::ThirdPersonFace => "tercera persona (cara)",
        }
    }

    fn is_first_person(self) -> bool {
        matches!(self, ViewMode::FirstPerson)
    }

    fn is_reverse(self) -> bool {
        matches!(self, ViewMode::ThirdPersonFace)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppState {
    Menu,
    Loading,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    None,
    Play,
    OpenPlay,
    OpenMods,
    OpenAppearance,
    OpenSettings,
    OpenMinimapEditor,
    OpenTouchEditor,
    Back,
    CreateServer,
    FindServer,
    Connect,
    ScanLan,
    Rebind(usize),
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuScreen {
    Main,
    Play,
    Mods,
    Appearance,
    Settings,
    MinimapEditor,
    TouchEditor,
    CreateServer,
    FindServer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Ffa,
    Teams,
}

impl GameMode {
    pub fn label(self) -> &'static str {
        match self {
            GameMode::Ffa => "Todos contra todos",
            GameMode::Teams => "Por dos equipos",
        }
    }

    /// Modo a partir del texto que el servidor anuncia en la LAN
    /// (`ffa`/`teams`, o ya traducido).
    pub fn from_announce(mode: &str) -> Self {
        if mode.eq_ignore_ascii_case("teams") || mode.contains("equipo") {
            GameMode::Teams
        } else {
            GameMode::Ffa
        }
    }
}

impl MenuScreen {
    /// Nombre de la pantalla para el Rich Presence de Discord.
    pub fn label(self) -> &'static str {
        match self {
            MenuScreen::Main => "Menú principal",
            MenuScreen::Play => "Jugar",
            MenuScreen::Mods => "Mods",
            MenuScreen::Appearance => "Apariencia",
            MenuScreen::Settings => "Ajustes",
            MenuScreen::MinimapEditor => "Editor de minimapa",
            MenuScreen::TouchEditor => "Editor de controles",
            MenuScreen::CreateServer => "Creando servidor",
            MenuScreen::FindServer => "Buscando partida",
        }
    }
}

/// Lo que se sabe del servidor de la sesión en curso: es lo que el Rich
/// Presence de Discord publica mientras se juega. `connect_addr` lo rellena
/// con los metadatos del anuncio LAN (o solo con la dirección) y
/// `start_server` lo sustituye por los del servidor recién creado.
#[derive(Clone, Debug)]
struct GameSession {
    /// Nombre visible (anuncio LAN) o dirección; `None` si no se conoce.
    server: Option<String>,
    /// Mapa, si lo anuncia el servidor o lo eligió el host.
    map: Option<String>,
    /// Modo ya traducido («Por dos equipos»…).
    mode: Option<String>,
    /// Aforo; 0 = desconocido, en cuyo caso no se publica el grupo.
    max_players: u32,
}

/// Estado visible de la conexión de red. Se muestra en el HUD y en las
/// pantallas de carga/búsqueda para que un fallo no parezca un cuelgue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionStatus {
    #[default]
    Offline,
    Connecting,
    Connected,
    Reconnecting,
    Disconnecting,
    Lost,
    Error,
}

impl ConnectionStatus {
    pub fn label(self) -> &'static str {
        match self {
            ConnectionStatus::Offline => "Sin conexión",
            ConnectionStatus::Connecting => "Conectando...",
            ConnectionStatus::Connected => "Conectado",
            ConnectionStatus::Reconnecting => "Reconectando...",
            ConnectionStatus::Disconnecting => "Desconectando...",
            ConnectionStatus::Lost => "Sin conexión",
            ConnectionStatus::Error => "Error de conexión",
        }
    }

    pub fn color(self) -> [f32; 4] {
        match self {
            ConnectionStatus::Offline => [0.65, 0.7, 0.75, 1.0],
            ConnectionStatus::Connecting => [1.0, 0.85, 0.35, 1.0],
            ConnectionStatus::Connected => [0.45, 0.95, 0.55, 1.0],
            ConnectionStatus::Reconnecting | ConnectionStatus::Disconnecting => {
                [1.0, 0.32, 0.30, 1.0]
            }
            ConnectionStatus::Lost => [1.0, 0.35, 0.30, 1.0],
            ConnectionStatus::Error => [1.0, 0.35, 0.35, 1.0],
        }
    }
}

/// Datos del panel F3. La app los rellena solo cuando el panel está abierto.
#[derive(Debug, Clone, Default)]
pub struct DebugInfo {
    pub pos: Vec3,
    pub mem_used_gb: f32,
    pub mem_total_gb: f32,
    pub cpu_percent: f32,
    pub gpu_percent: Option<f32>,
    pub gpu_name: String,
    pub os: String,
    pub arch: String,
    pub opengl_version: String,
    pub opengl_renderer: String,
    pub opengl_vendor: String,
}

/// Estadísticas que consume el HUD.
#[derive(Debug, Default)]
pub struct FrameStats {
    pub fps: u32,
    pub frame_ms: f32,
    pub ticks: u64,
    /// RTT del keepalive, 0 si no hay conexión.
    pub ping_ms: u32,
    /// Intentos de Hello desde el último Welcome.
    pub reconnect_attempt: u32,
    pub connection: ConnectionStatus,
    window_time: f32,
    window_frames: u32,
}

impl FrameStats {
    fn update(&mut self, frame_dt_secs: f32, ticks: u64) {
        self.frame_ms = frame_dt_secs * 1000.0;
        self.ticks = ticks;
        self.window_time += frame_dt_secs;
        self.window_frames += 1;
        if self.window_time >= 0.25 {
            self.fps = (self.window_frames as f32 / self.window_time).round() as u32;
            self.window_time = 0.0;
            self.window_frames = 0;
        }
    }
}

/// Pose suavizada de un jugador remoto. Los snapshots llegan a 60 Hz, pero
/// pueden perderse o llegar desordenados; interpolar en el render evita que el
/// modelo dé saltos sin retrasar la simulación local.
#[derive(Clone, Copy)]
struct RemotePose {
    pos: Vec3,
    yaw: f32,
    /// Guiñada suavizada del cuerpo; se desvía hacia el movimiento lateral.
    body_yaw: f32,
    walk_phase: f32,
    /// Amplitud del ciclo de caminar suavizada, para que parar no corte el
    /// balanceo de golpe.
    walk_amount: f32,
    /// Componentes del movimiento deseadas respecto a la mirada: adelante (+)
    /// o atrás (-) y derecha (+) o izquierda (-). Permiten animar el strafe y
    /// el retroceso sin depender del signo de la velocidad.
    move_forward: f32,
    move_side: f32,
    /// Agachado y deslizándose suavizados, para que los flags del snapshot no
    /// hagan que el modelo salte de golpe entre ticks.
    crouch: f32,
    slide: f32,
    /// Colapso suavizado al morir; el modelo remoto se tumba en vez de
    /// desaparecer de golpe.
    death: f32,
}

/// Acumulador de un `WorldState` troceado. Solo se aplica cuando han llegado
/// todos los fragmentos de la misma revisión.
#[derive(Default)]
struct WorldStateAccumulator {
    revision: u32,
    parts: u16,
    floor: Option<NetFloor>,
    holes: Vec<NetHole>,
    blocks: Vec<NetBlock>,
    seen: Vec<bool>,
    received: usize,
}

impl WorldStateAccumulator {
    fn reset(&mut self, revision: u32, parts: u16) {
        self.revision = revision;
        self.parts = parts;
        self.floor = None;
        self.holes.clear();
        self.blocks.clear();
        self.seen = vec![false; parts as usize];
        self.received = 0;
    }

    /// Incorpora un fragmento. Devuelve `true` cuando ya están todos.
    fn push(&mut self, chunk: WorldStateChunk) -> bool {
        let index = chunk.part as usize;
        if self.parts != chunk.parts || self.seen.len() != chunk.parts as usize {
            self.reset(chunk.revision, chunk.parts);
        }
        if self.seen[index] {
            return false;
        }
        self.seen[index] = true;
        self.received += 1;
        if let Some(floor) = chunk.floor {
            self.floor = Some(floor);
        }
        self.holes.extend(chunk.holes);
        self.blocks.extend(chunk.blocks);
        self.received == self.parts as usize
    }
}

pub struct App {
    gl_window: Option<GlWindow>,
    renderer: Option<Renderer>,
    input: InputState,
    stepper: FixedStepper,
    stats: FrameStats,
    last_frame: Option<Instant>,
    size: (u32, u32),
    pending_resize: Option<(u32, u32)>,
    grabbed: bool,
    world: World,
    /// Revisión local del mundo. Solo avanza con `BlockChanged` contiguos o
    /// al aplicar un `WorldState` completo.
    world_revision: u32,
    /// Fragmentos de un `WorldState` en curso, si hay una resync pendiente.
    world_state: Option<WorldStateAccumulator>,
    /// Cambios de bloque adelantados, acotados por `WORLD_CHANGE_QUEUE`.
    pending_world_changes: Vec<(u32, Vec3, Vec3, String)>,
    /// Instante en que se detectó un hueco entre la revisión local y la del
    /// snapshot. Se usa para esperar `WORLD_CHANGE_GRACE` antes de pedir todo.
    world_gap_since: Option<Instant>,
    world_resync_requested_at: Option<Instant>,
    player: PlayerState,
    camera: Camera,
    view_mode: ViewMode,
    app_state: AppState,
    menu_screen: MenuScreen,
    /// Si Ajustes se abrió desde la pausa, VOLVER/Escape deben regresar a la
    /// pausa y no al menú principal.
    settings_return_pause: bool,
    settings: Settings,
    /// Navegación de Ajustes: categoría, fila seleccionada y desplazamiento
    /// del panel derecho. El renderer la muta al hacer clic; el teclado usa la
    /// misma selección.
    settings_ui: SettingsUiState,
    /// Borrador y arrastre del editor visual del minimapa.
    minimap_editor: MinimapEditorState,
    /// Borrador del editor visual de controles táctiles.
    touch_editor: TouchEditorState,
    /// Catálogo de pieles descubiertas en `mods/`. Se refresca al abrir la
    /// pantalla MODS y con su botón de recarga.
    mod_catalog: ModCatalog,
    /// Fila seleccionada en la lista de mods: 0 = piel predeterminada (solo
    /// APARIENCIA), 1.. = mods instalados.
    mods_selected: usize,
    /// Desplazamiento vertical de la lista de mods, en píxeles.
    mods_scroll: f32,
    /// Generación del catálogo: cambia al recargar para invalidar la vista
    /// previa aunque el índice seleccionado siga igual.
    mods_catalog_serial: u64,
    /// `(generación del catálogo, fila)` del modelo temporal ya cargado en
    /// APARIENCIA. `None` fuerza la recarga.
    preview_loaded: Option<(u64, usize)>,
    /// `id` de la piel de mod realmente cargada. `None` = procedimental.
    active_skin: Option<String>,
    /// Intérprete del `mod.lua` activo (addon o piel con hooks). El servidor
    /// crea el suyo por separado: el cliente solo aplica estética y cámara.
    mod_runtime: Option<ModRuntime>,
    /// Pose que el mod pidió para este frame. Se aplica al modelo local, a las
    /// vistas previas y a la cámara de render.
    mod_pose: ModPose,
    /// Aviso persistente (por ejemplo, el mod guardado ya no existe).
    mods_notice: Option<String>,
    /// Mensaje temporal tras aplicar o recargar, con su tiempo restante y si
    /// la acción salió bien (para colorear el aviso).
    mods_toast: Option<(String, f32, bool)>,
    /// Campos de texto editables (apodo, chat, IP, crear servidor). Comparten
    /// foco para que el cursor y el portapapeles se comporten igual en todos.
    text_fields: TextFields,
    /// Historial, desvanecimiento y autocompletado del chat.
    chat: ChatState,
    /// Dispositivos de audio enumerados; se refrescan al abrir Ajustes.
    voice_devices: VoiceDevices,
    voice_devices_loaded: bool,
    /// Último estado de pantalla completa aplicado a la ventana. Si el ajuste
    /// cambia con +/- o con F11, se sincroniza sin llamar a winit cada frame.
    applied_fullscreen: bool,
    /// Último estado de VSync aplicado a la superficie.
    applied_vsync: bool,
    /// CPU, RAM y GPU refrescadas una vez por segundo.
    system_stats: crate::system::SystemStats,
    system_timer: f32,
    /// Información del driver OpenGL capturada al crear el contexto.
    gl_info: Option<crate::platform::graphics::GlInfo>,
    /// Cuenta atrás del aviso «Desconectando...» antes de volver al menú.
    disconnecting_timer: f32,
    /// Temporizadores de la animación de golpe de cada jugador remoto.
    remote_melee: HashMap<u32, f32>,
    /// Índice de la acción que espera una tecla nueva en Ajustes → Controles.
    rebinding: Option<usize>,
    /// MAYÚS y acento en curso del teclado en pantalla.
    kb: crate::keyboard::KeyboardState,
    /// Dedos activos y distancia entre los dos primeros (zoom del mapa).
    active_touches: Vec<(u64, (f32, f32))>,
    pinch_dist: Option<f32>,
    pub server_max_players: u32,
    pub server_mode: GameMode,
    server_create_selected: usize,
    /// Último error visible al crear un servidor local (falta el binario,
    /// permisos, puerto ocupado...). La UI lo muestra en la pantalla de crear.
    server_error: Option<String>,
    find_servers: Vec<crate::net::LanServer>,
    find_server_selected: usize,
    /// Último error de conexión/búsqueda, visible en la pantalla de servidores.
    find_error: Option<String>,
    /// Búsqueda LAN en segundo plano. La ventana sigue respondiendo mientras
    /// el socket espera respuestas; antes `discover_lan` bloqueaba el hilo de
    /// eventos hasta 1 s y pulsar R varias veces congelaba el juego.
    find_scan: Option<std::sync::mpsc::Receiver<Vec<crate::net::LanServer>>>,
    /// Rich Presence de Discord: solo se publica cuando cambia algo.
    presence: crate::discord::Presence,
    /// Epoch (segundos) en que empezó la partida actual; es el cronómetro
    /// que Discord muestra y se borra al salir de la partida.
    presence_start: Option<i64>,
    /// Lo que se sabe del servidor de la sesión en curso (para Discord).
    session: Option<GameSession>,
    mouse_pos: (f32, f32),
    mouse_left_down: bool,
    /// Dedicados de pantalla táctil: joystick, mirada, botones y puntero de
    /// menú. En escritorio no llegan toques y todo queda a cero.
    touch: TouchState,
    /// Mando de juego (solo escritorio; en Android queda vacío).
    gamepad: GamepadState,
    modifiers: ModifiersState,
    menu_clicked: bool,
    menu_cooldown: f32,
    menu_time: f32,
    /// Tiempo de animación continuo (respiración, balanceo). No se reinicia al
    /// morir para que la respiración no dé un salto.
    anim_time: f32,
    loading_timer: f32,
    /// Origen de la pantalla de carga (arranque del proceso o unión) y etapa
    /// que se está mostrando ahora mismo.
    load_origin: LoadOrigin,
    load_stage: LoadStage,
    /// Segundos llevados en la etapa actual; es lo que mueve la barra.
    load_stage_timer: f32,
    /// `false` mientras la etapa actual no haya ejecutado su trabajo. Cada
    /// etapa trabaja una sola vez, en el primer frame con contexto GL.
    load_stage_started: bool,
    /// Un `WorldState` completo se ha aplicado durante la unión: la etapa
    /// «Cargando mapa…» ya tiene su materia prima.
    join_world_received: bool,
    /// Mod del que faltan por cargar los scripts en la etapa siguiente.
    pending_scripts_id: Option<String>,
    /// Fase del ciclo de caminar/brazos, en radianes.
    walk_phase: f32,
    /// Amplitud del ciclo (0 quieto, 1 caminando, >1 esprintando).
    walk_amount: f32,
    /// Guiñada del cuerpo, suavizada: se desvía hacia el movimiento de lado.
    body_yaw: f32,
    /// Componentes del input local respecto a la mirada, suavizadas para que
    /// cambiar de adelante a atrás o a strafe no invierta el balanceo de golpe.
    move_forward: f32,
    move_side: f32,
    /// 0 quieto, 1 deslizándose (para la pose del modelo).
    slide_amount: f32,
    /// Esprint activado por doble toque de `W`; se suelta al soltar `W`.
    sprint_latched: bool,
    /// Suavizado vertical de la cámara (escalones).
    cam_y_smooth: Option<f32>,
    /// Órbita de la vista "cara" (yaw/pitch independientes del jugador).
    rev_orbit_yaw: f32,
    rev_orbit_pitch: f32,
    dbg_sneak: bool,
    dbg_slide: bool,
    last_w_press: Option<Instant>,
    pub dead: bool,
    pub death_timer: f32,
    pub death_revive_allowed: bool,
    pub death_countdown: f32,
    pub death_cam_dist: f32,
    /// Evita mandar un `Respawn` por frame mientras el servidor responde.
    respawn_requested: bool,
    /// Ángulos fijos capturados al morir. La cámara de muerte no debe
    /// recalcular su dirección a partir del pitch que ella misma modifica.
    death_yaw: f32,
    death_pitch: f32,
    pub grenades: Vec<Grenade>,
    pub next_grenade_id: u32,
    /// Destello de la mira y feedback al recibir un golpe. No controla la
    /// animación del brazo: eso es `melee_anim`.
    pub melee_flash: f32,
    /// Tiempo restante de la animación de golpe (1 → 0). Se separa del flash
    /// para que un golpe recibido no haga que el jugador parezca pegar.
    pub melee_anim: f32,
    /// Cooldown local de ataque, alineado con el del servidor.
    pub melee_cooldown: f32,
    /// Ragdoll del jugador local mientras está muerto (visible en 3.ª persona).
    local_ragdoll: Option<Ragdoll>,
    /// Posición de los pies e impulso con los que nació el ragdoll local. Se
    /// usa para reconocer la explosión que ya viene incluida en `DeathInfo` y
    /// no volver a aplicarle su tirón radial cuando llega `GrenadeExplode`.
    local_death: Option<(Vec3, DeathInfo)>,
    /// Ragdolls de los jugadores remotos, indexados por id.
    remote_ragdolls: HashMap<u32, Ragdoll>,
    pub explosion_flash: f32,
    pub camera_shake: f32,
    pub shake_timer: f32,
    pub net: Option<crate::net::NetClient>,
    /// Todos los jugadores del último snapshot, incluido el local. Es la base
    /// de la tabla de TAB (nombre, ping, bajas, muertes, estado y equipo).
    net_players: Vec<NetPlayerState>,
    /// Último snapshot de los demás jugadores. El jugador local se sigue
    /// simulando en cliente (predicción); los remotos se dibujan tal cual.
    remote_players: Vec<NetPlayerState>,
    remote_poses: HashMap<u32, RemotePose>,
    /// La primera vez que llega un snapshot propio, el cliente se alinea con
    /// el spawn autoritativo del servidor.
    net_aligned: bool,
    /// Generación de Welcome del servidor; si sube (reconexión o reinicio) hay
    /// que volver a alinear la posición local con el spawn nuevo.
    net_generation: u32,
    /// Nombre final que asignó el servidor (puede llevar sufijo si el elegido
    /// estaba ocupado). Se usa en la tabla y en los avisos.
    assigned_name: Option<String>,
    /// Protección breve tras revivir. Los snapshots con health=0 que ya
    /// estaban en vuelo llegarían justo después del Respawn y volverían a
    /// matar al jugador; durante este tiempo se ignoran.
    net_health_grace: f32,
    /// Tras revivir hay que volver a alinearse con el spawn del servidor,
    /// pero solo cuando su snapshot ya refleje al jugador vivo. Si no, un
    /// snapshot viejo con health=0 llevaría la cámara al punto de la muerte.
    net_needs_realign: bool,
    /// Servidor local lanzado desde "Crear servidor". Se conserva para
    /// reutilizarlo o cerrarlo: si no, cada partida dejaba un `sf-server`
    /// huérfano ocupando el puerto 27015.
    server_process: Option<std::process::Child>,
    /// Servidor embebido en un hilo (Android). La parada es una bandera que
    /// el bucle comprueba en cada tick; el hilo termina solo.
    #[cfg(target_os = "android")]
    server_control: Option<std::sync::Arc<sf_server::sim::ServerControl>>,
    #[cfg(target_os = "android")]
    server_thread: Option<std::thread::JoinHandle<sf_server::sim::RunOutcome>>,
    /// Modo cine (F1): baja la mano fuera de cámara y oculta el HUD.
    cinematic: bool,
    cinematic_amount: f32,
    /// Mapa completo (M). Con el mapa abierto se suelta el ratón para poder
    /// pulsar los botones de zoom y salir.
    map_open: bool,
    map_zoom: f32,
    /// Desplazamiento del mapa completo respecto al centro del suelo.
    map_pan: Vec2,
    pub voice: VoiceChat,
    /// Bus de música, independiente del chat de voz.
    pub music: MusicPlayer,
}

impl App {
    pub fn new() -> Self {
        let world = World::test_map();
        let player = PlayerState::new(world.spawn());
        let settings = Settings::load();
        let mut text_fields = TextFields::new();
        text_fields
            .get_mut(TextFieldId::Nickname)
            .set_text(settings.player_name.clone());
        text_fields
            .get_mut(TextFieldId::ServerName)
            .set_text("Strike Fire Server");
        text_fields
            .get_mut(TextFieldId::ServerMap)
            .set_text("probe_map");
        let mut camera = Camera::new(player.eye_position(), 0.0, -4.0);
        camera.fov_y_deg = settings.fov;

        let mut music = MusicPlayer::new();
        // Fija la ganancia antes de la primera pista para no sonar un instante
        // al volumen por defecto si el jugador lo tenía bajado. La pista base
        // arranca cuando la ventana ya es visible (`resumed`), no antes.
        music.apply(&settings);

        Self {
            gl_window: None,
            renderer: None,
            input: InputState::new(),
            stepper: FixedStepper::new(TICK_HZ, MAX_CATCHUP_STEPS),
            stats: FrameStats::default(),
            last_frame: None,
            size: (WINDOW_WIDTH, WINDOW_HEIGHT),
            pending_resize: None,
            grabbed: false,
            world,
            world_revision: 0,
            world_state: None,
            pending_world_changes: Vec::new(),
            world_gap_since: None,
            world_resync_requested_at: None,
            player,
            camera,
            view_mode: ViewMode::FirstPerson,
            // La app arranca en la pantalla de carga: las etapas de mapa,
            // texturas y scripts se ejecutan tras crear el renderer.
            app_state: AppState::Loading,
            load_origin: LoadOrigin::Startup,
            load_stage: LoadStage::Map,
            load_stage_timer: 0.0,
            load_stage_started: false,
            join_world_received: false,
            pending_scripts_id: None,
            menu_screen: MenuScreen::Main,
            settings_return_pause: false,
            settings,
            settings_ui: SettingsUiState::default(),
            minimap_editor: MinimapEditorState::default(),
            touch_editor: TouchEditorState::default(),
            mod_catalog: loader::scan_mods(),
            mods_selected: 0,
            mods_scroll: 0.0,
            mods_catalog_serial: 0,
            preview_loaded: None,
            active_skin: None,
            mod_runtime: None,
            mod_pose: ModPose::default(),
            mods_notice: None,
            mods_toast: None,
            text_fields,
            chat: ChatState::new(),
            voice_devices: VoiceDevices::default(),
            voice_devices_loaded: false,
            applied_fullscreen: false,
            applied_vsync: true,
            system_stats: crate::system::SystemStats::new(),
            system_timer: 1.0,
            gl_info: None,
            disconnecting_timer: 0.0,
            remote_melee: HashMap::new(),
            rebinding: None,
            kb: crate::keyboard::KeyboardState::default(),
            active_touches: Vec::new(),
            pinch_dist: None,
            server_max_players: 10,
            server_mode: GameMode::Ffa,
            server_create_selected: 0,
            server_error: None,
            find_servers: Vec::new(),
            find_server_selected: 0,
            find_error: None,
            find_scan: None,
            presence: crate::discord::Presence::new(),
            presence_start: None,
            session: None,
            mouse_pos: (0.0, 0.0),
            mouse_left_down: false,
            touch: TouchState::new(),
            gamepad: GamepadState::default(),
            modifiers: ModifiersState::default(),
            menu_clicked: false,
            menu_cooldown: 0.0,
            menu_time: 0.0,
            anim_time: 0.0,
            loading_timer: 0.0,
            walk_phase: 0.0,
            walk_amount: 0.0,
            body_yaw: 0.0,
            move_forward: 0.0,
            move_side: 0.0,
            slide_amount: 0.0,
            sprint_latched: false,
            cam_y_smooth: None,
            rev_orbit_yaw: 0.0,
            rev_orbit_pitch: 0.2,
            dbg_sneak: false,
            dbg_slide: false,
            last_w_press: None,
            dead: false,
            death_timer: 0.0,
            death_revive_allowed: false,
            death_countdown: 3.0,
            death_cam_dist: 0.0,
            respawn_requested: false,
            death_yaw: 0.0,
            death_pitch: 0.0,
            grenades: Vec::new(),
            next_grenade_id: 1,
            melee_flash: 0.0,
            melee_anim: 0.0,
            melee_cooldown: 0.0,
            local_ragdoll: None,
            local_death: None,
            remote_ragdolls: HashMap::new(),
            explosion_flash: 0.0,
            camera_shake: 0.0,
            shake_timer: 0.0,
            net: None,
            net_players: Vec::new(),
            remote_players: Vec::new(),
            remote_poses: HashMap::new(),
            net_aligned: false,
            net_generation: 0,
            assigned_name: None,
            net_health_grace: 0.0,
            net_needs_realign: false,
            server_process: None,
            #[cfg(target_os = "android")]
            server_control: None,
            #[cfg(target_os = "android")]
            server_thread: None,
            cinematic: false,
            cinematic_amount: 0.0,
            map_open: false,
            map_zoom: 1.0,
            map_pan: Vec2::ZERO,
            voice: VoiceChat::new(),
            music,
        }
    }

    /// Gestiona un fallo de OpenGL o del renderer. Si el proceso ya es el
    /// intento software, el diálogo solo permite cerrar para no entrar en un
    /// bucle de relanzamientos.
    fn graphics_failure(&mut self, event_loop: &ActiveEventLoop, reason: &str) {
        log::error!("requisitos gráficos: {reason}");
        let allow_software = !dialog::software_attempted();
        match dialog::show_graphics_failure(allow_software) {
            dialog::GraphicsChoice::Software => {
                match dialog::restart_with_software() {
                    Ok(()) => log::info!("relanzando el cliente en modo software"),
                    Err(err) => {
                        log::error!("{err}");
                        dialog::show_graphics_failure(false);
                    }
                }
                event_loop.exit();
            }
            dialog::GraphicsChoice::Close => {
                log::info!("cerrando por requisitos gráficos");
                event_loop.exit();
            }
        }
    }

    fn grab_cursor(&mut self) {
        if let Some(gl_window) = &self.gl_window {
            self.grabbed = gl_window.grab_cursor();
        }
    }

    fn release_cursor(&mut self) {
        if let Some(gl_window) = &self.gl_window {
            gl_window.release_cursor();
        }
        self.grabbed = false;
    }

    /// Copia el apodo del campo al ajuste persistente. Se permite vacío
    /// mientras se escribe; el handshake usa el fallback "Jugador".
    fn sync_nickname(&mut self) {
        let text = self
            .text_fields
            .get(TextFieldId::Nickname)
            .text()
            .to_string();
        let value = if text.trim().is_empty() {
            String::new()
        } else {
            sf_common::nickname::sanitize_nickname(&text, "Jugador")
        };
        if self.settings.player_name != value {
            self.settings.player_name = value;
            let _ = self.settings.save();
        }
    }

    fn my_name(&self) -> String {
        self.assigned_name
            .clone()
            .unwrap_or_else(|| self.settings.player_name.clone())
    }

    fn refresh_voice_devices(&mut self) {
        self.voice_devices = enumerate_devices();
        self.voice_devices_loaded = true;
        if let Some(err) = &self.voice_devices.error {
            log::warn!("{err}");
        }
        log::info!(
            "audio: {} micrófono(s), {} salida(s)",
            self.voice_devices.inputs.len(),
            self.voice_devices.outputs.len()
        );
    }

    fn open_chat(&mut self, with_slash: bool) {
        if self.chat.open {
            return;
        }
        self.chat.open();
        let input = self.text_fields.get_mut(TextFieldId::Chat);
        input.clear();
        if with_slash {
            input.insert_text("/");
        }
        self.text_fields.focus(TextFieldId::Chat);
        // Mientras se escribe no debe seguir llegando movimiento ni mirar con
        // el ratón capturado.
        self.input.clear();
        self.release_cursor();
    }

    fn close_chat(&mut self) {
        if !self.chat.open {
            return;
        }
        self.chat.close();
        self.text_fields.blur();
        self.input.clear();
        if self.app_state == AppState::Playing && !self.map_open {
            self.grab_cursor();
        }
    }

    /// Envía el contenido del campo de chat. Los comandos se resuelven en el
    /// cliente cuando son locales (`/connect`, `/disconnect`, `/help`) y el
    /// resto viaja al servidor, que valida permisos.
    fn send_chat(&mut self) {
        let text = self
            .text_fields
            .get(TextFieldId::Chat)
            .text()
            .trim()
            .to_string();
        self.text_fields.get_mut(TextFieldId::Chat).clear();
        if text.is_empty() {
            self.close_chat();
            return;
        }
        self.chat.remember(&text);
        // /help deja el chat abierto para que la ayuda se pueda leer; el
        // resto de comandos y mensajes lo cierran como siempre.
        let keep_open = matches!(parse_command(&text), Some(ChatCommand::Help));
        self.handle_chat_text(&text);
        if !keep_open {
            self.close_chat();
        }
    }

    fn handle_chat_text(&mut self, text: &str) {
        match parse_command(text) {
            Some(ChatCommand::Connect(addr)) => {
                if addr.trim().is_empty() {
                    self.chat.error("Uso: /connect <ip:puerto>");
                    return;
                }
                match addr.parse::<std::net::SocketAddr>() {
                    Ok(addr) => self.connect_addr(addr),
                    Err(err) => {
                        self.chat
                            .error(format!("Dirección inválida '{addr}': {err}"));
                    }
                }
            }
            Some(ChatCommand::Disconnect) => self.request_disconnect(),
            Some(ChatCommand::Server(action)) => {
                if let Some(net) = &self.net {
                    net.send_server_command(action);
                    self.chat.push(ChatLine::command(format!(
                        "Solicitud de {} enviada al servidor.",
                        action.label()
                    )));
                } else {
                    self.chat
                        .error("No hay servidor conectado: no se puede reiniciar ni apagar.");
                }
            }
            Some(ChatCommand::Help) => {
                for spec in COMMANDS {
                    self.chat.system(format!(
                        "{} {} — {}",
                        spec.name, spec.args, spec.description
                    ));
                }
            }
            Some(ChatCommand::Unknown(name)) => {
                self.chat
                    .error(format!("Comando desconocido: /{name} (prueba /help)"));
            }
            None => {
                if let Some(net) = &self.net {
                    net.send_chat(text);
                } else {
                    self.chat
                        .push(ChatLine::player(self.my_name(), text.to_string()));
                }
            }
        }
    }

    /// Inicia una desconexión visible: envía el mensaje limpio al servidor y
    /// deja «Desconectando...» en el HUD durante un instante antes de volver
    /// al menú. Así el cierre no depende del timeout del servidor.
    fn request_disconnect(&mut self) {
        if let Some(net) = self.net.take() {
            net.disconnect();
        }
        self.disconnecting_timer = 0.8;
        self.stats.connection = ConnectionStatus::Disconnecting;
        self.chat.close();
        self.text_fields.blur();
    }

    /// Desconecta y vuelve al menú principal inmediatamente. Si el servidor
    /// era local, se cierra el proceso hijo para no dejarlo ocupando el
    /// puerto.
    fn disconnect_to_menu(&mut self) {
        if let Some(net) = self.net.take() {
            net.disconnect();
        }
        self.finish_disconnect();
    }

    fn finish_disconnect(&mut self) {
        self.disconnecting_timer = 0.0;
        self.net = None;
        self.session = None;
        self.net_players.clear();
        self.remote_players.clear();
        self.remote_poses.clear();
        self.remote_melee.clear();
        self.remote_ragdolls.clear();
        self.grenades.clear();
        self.map_open = false;
        self.cinematic = false;
        self.cinematic_amount = 0.0;
        self.net_aligned = false;
        self.net_generation = 0;
        self.assigned_name = None;
        self.net_needs_realign = false;
        self.reset_world();
        self.dead = false;
        self.death_timer = 0.0;
        self.chat.close();
        self.text_fields.blur();
        self.shutdown_server();
        self.app_state = AppState::Menu;
        self.menu_screen = MenuScreen::Main;
        self.settings_return_pause = false;
        self.menu_cooldown = 0.0;
        self.release_cursor();
    }

    fn chat_players(&self) -> Vec<String> {
        let mut names: Vec<String> = self.net_players.iter().map(|p| p.name.clone()).collect();
        let mine = self.my_name();
        if !names.iter().any(|n| n == &mine) {
            names.push(mine);
        }
        names
    }

    fn chat_servers(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.settings.recent_server.is_empty() {
            out.push(self.settings.recent_server.clone());
        }
        out.extend(self.find_servers.iter().map(|s| s.addr.to_string()));
        out
    }

    /// Ajusta una opción desde el teclado. Devuelve el índice de rebinding si
    /// la opción es una tecla, porque eso lo resuelve el bucle de eventos.
    fn adjust_setting(&mut self, id: SettingId, delta: i32) -> Option<usize> {
        match id.kind() {
            SettingKind::InputDevice | SettingKind::OutputDevice => {
                let (list, current) = if matches!(id, SettingId::VoiceInput) {
                    (
                        &self.voice_devices.inputs,
                        self.settings.voice_input_id.clone(),
                    )
                } else {
                    (
                        &self.voice_devices.outputs,
                        self.settings.voice_output_id.clone(),
                    )
                };
                let next = cycle_voice_device(list, &current, delta);
                if matches!(id, SettingId::VoiceInput) {
                    self.settings.voice_input_id = next;
                } else {
                    self.settings.voice_output_id = next;
                }
            }
            SettingKind::KeyBind(action) => {
                return Some(bind_index(action));
            }
            SettingKind::Action => return None,
            _ => self.settings.adjust(id, delta),
        }
        self.settings.validate();
        let _ = self.settings.save();
        self.settings_ui.saved_timer = 2.0;
        None
    }

    fn open_mods(&mut self) {
        self.rebinding = None;
        self.text_fields.blur();
        self.release_appearance_preview();
        self.menu_screen = MenuScreen::Mods;
        self.refresh_mods();
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
        self.mods_scroll = 0.0;
    }

    /// Entrada del catálogo correspondiente a la fila seleccionada en la
    /// pantalla actual. En APARIENCIA la lista solo contiene el mod activo.
    fn selected_mod_entry(&self) -> Option<&loader::ModEntry> {
        if self.mods_selected == 0 {
            return None;
        }
        if self.menu_screen == MenuScreen::Appearance {
            self.mod_catalog
                .appearance_entries(self.active_skin.as_deref())
                .get(self.mods_selected - 1)
                .copied()
        } else {
            self.mod_catalog.mods.get(self.mods_selected - 1)
        }
    }

    /// Número de mods visibles en la pantalla actual, sin contar la fila de
    /// piel predeterminada de APARIENCIA.
    fn visible_mod_count(&self) -> usize {
        if self.menu_screen == MenuScreen::Appearance {
            self.mod_catalog
                .appearance_entries(self.active_skin.as_deref())
                .len()
        } else {
            self.mod_catalog.mods.len()
        }
    }

    /// Índice de fila (1-based) de un mod dentro de la lista visible; `None`
    /// si ese mod no se muestra en la pantalla actual.
    fn visible_index_of(&self, id: &str) -> Option<usize> {
        if self.menu_screen == MenuScreen::Appearance {
            self.mod_catalog
                .appearance_entries(self.active_skin.as_deref())
                .iter()
                .position(|entry| entry.id() == Some(id))
                .map(|index| index + 1)
        } else {
            self.mod_catalog.index_of(id).map(|index| index + 1)
        }
    }

    /// Vuelve a escanear `mods/`. Conserva la fila seleccionada por `id` si
    /// sigue existiendo; si no, intenta seleccionar la piel activa.
    fn refresh_mods(&mut self) {
        let selected_id = self
            .selected_mod_entry()
            .and_then(|entry| entry.id())
            .map(str::to_string);

        self.mod_catalog = loader::scan_mods();
        self.mods_catalog_serial = self.mods_catalog_serial.wrapping_add(1);
        self.preview_loaded = None;
        let active_fallback = if self.menu_screen == MenuScreen::Appearance {
            // En apariencia el mod activo es la única fila de mod (índice 1).
            (!self
                .mod_catalog
                .appearance_entries(self.active_skin.as_deref())
                .is_empty())
            .then_some(1)
        } else {
            self.active_skin
                .as_deref()
                .and_then(|id| self.mod_catalog.index_of(id))
                .map(|index| index + 1)
        };
        self.mods_selected = selected_id
            .as_deref()
            .and_then(|id| self.visible_index_of(id))
            .or(active_fallback)
            .unwrap_or(0);

        self.mods_notice = match self.settings.skin_mod.as_deref() {
            Some(id) if !id.is_empty() => {
                if self.mod_catalog.find(id).is_some() {
                    if self.active_skin.as_deref() == Some(id) {
                        None
                    } else {
                        // El mod existe pero la última carga falló: se
                        // conserva el aviso del arranque.
                        self.mods_notice.take()
                    }
                } else if let Some(entry) = self.mod_catalog.find_any(id) {
                    Some(format!(
                        "El mod guardado '{}' no es válido: {}",
                        entry.name(),
                        entry.error.as_deref().unwrap_or("mod no válido")
                    ))
                } else {
                    Some(format!("El mod guardado '{id}' ya no está en mods/."))
                }
            }
            _ => self.mods_notice.take(),
        };
        self.normalize_mods_selection();
    }

    /// Ajusta la selección al modo de la pantalla. MODS no muestra la fila
    /// predeterminada, así que su índice válido empieza en 1; APARIENCIA sí la
    /// incluye como primer aspecto.
    fn normalize_mods_selection(&mut self) {
        let count = self.visible_mod_count();
        self.mods_selected = if self.menu_screen == MenuScreen::Appearance {
            self.mods_selected.min(count)
        } else if self.menu_screen == MenuScreen::Mods {
            if count == 0 {
                0
            } else {
                self.mods_selected.clamp(1, count)
            }
        } else {
            self.mods_selected.min(count)
        };
    }

    /// Carga y aplica la fila seleccionada en MODS. Si algo falla, la piel
    /// actual y la selección guardada no cambian.
    fn apply_selected_mod(&mut self) {
        let selected = self.mods_selected;
        if selected > self.visible_mod_count() {
            return;
        }
        // En MODS la fila 0 no existe: aplicar la predeterminada solo tiene
        // sentido desde APARIENCIA.
        if self.menu_screen == MenuScreen::Mods && selected == 0 {
            return;
        }
        let selected_entry = self.selected_mod_entry().cloned();

        if let Some(entry) = &selected_entry
            && let Some(error) = &entry.error
        {
            self.mods_toast = Some((
                format!("No se puede aplicar '{}': {error}", entry.name()),
                5.0,
                false,
            ));
            return;
        }

        let selected_name = selected_entry
            .as_ref()
            .map(|entry| entry.name().to_string())
            .unwrap_or_else(|| "Piel predeterminada".to_string());
        // Aplicar en MODS la fila que ya está activa la desactiva. Así el mod
        // puede apagarse sin tener que recurrir a la fila predeterminada.
        let deactivating = self.menu_screen == MenuScreen::Mods
            && selected_entry.as_ref().is_some_and(|entry| {
                entry
                    .id()
                    .is_some_and(|id| self.active_skin.as_deref() == Some(id))
            });

        let Some(gl_window) = self.gl_window.as_ref() else {
            self.mods_toast = Some(("El renderer todavía no está listo.".to_string(), 4.0, false));
            return;
        };
        let Some(renderer) = self.renderer.as_mut() else {
            self.mods_toast = Some(("El renderer todavía no está listo.".to_string(), 4.0, false));
            return;
        };
        let gl = &gl_window.gl;

        // Un mod puede aportar piel, comportamiento o ambas cosas. El runtime
        // se reemplaza junto con la geometría para que la recarga en caliente
        // no deje hooks del mod anterior.
        let outcome: Result<(Option<String>, Option<ModRuntime>), String> = if deactivating {
            renderer.replace_skin(gl, None).map(|_| (None, None))
        } else if let Some(entry) = &selected_entry {
            loader::load_entry(gl, entry).and_then(
                |loader::LoadedSkin {
                     skin,
                     runtime,
                     active_id,
                     ..
                 }| {
                    renderer.replace_skin(gl, skin)?;
                    Ok((active_id, runtime))
                },
            )
        } else {
            renderer.replace_skin(gl, None).map(|_| (None, None))
        };

        match outcome {
            Ok((active, runtime)) => {
                self.active_skin = active;
                self.mod_runtime = runtime;
                self.mod_pose = ModPose::default();
                self.settings.skin_mod = Some(self.active_skin.clone().unwrap_or_default());
                let save_error = self.settings.save().err();
                let ok = save_error.is_none();
                self.mods_notice = None;
                let mut message = if deactivating {
                    format!("Mod desactivado: {selected_name}")
                } else {
                    let kind = selected_entry
                        .as_ref()
                        .map(|entry| entry.kind().label())
                        .unwrap_or("Piel");
                    format!("{kind} aplicado: {selected_name}")
                };
                if let Some(error) = save_error {
                    message.push_str(&format!(" (no se pudo guardar: {error})"));
                }
                self.mods_toast = Some((message, 4.0, ok));
                if deactivating {
                    log::info!("mod desactivado: {selected_name}");
                } else {
                    log::info!("mod aplicado: {selected_name}");
                }
            }
            Err(error) => {
                self.mods_toast = Some((
                    format!("No se pudo aplicar '{selected_name}': {error}"),
                    5.0,
                    false,
                ));
            }
        }
    }

    /// Libera el modelo temporal de APARIENCIA. Se llama al volver al menú,
    /// para no mantener una segunda piel cargada en GPU indefinidamente.
    fn release_appearance_preview(&mut self) {
        self.preview_loaded = None;
        let (Some(gl_window), Some(renderer)) = (self.gl_window.as_ref(), self.renderer.as_mut())
        else {
            return;
        };
        renderer.clear_preview_skin(&gl_window.gl);
    }

    /// Carga en el panel el aspecto seleccionado sin aplicarlo. La clave evita
    /// recargar la misma piel cada frame; si la entrada es inválida se conserva
    /// la vista anterior y se muestra el motivo.
    fn sync_appearance_preview(&mut self) {
        if self.menu_screen != MenuScreen::Appearance {
            return;
        }
        let key = (self.mods_catalog_serial, self.mods_selected);
        if self.preview_loaded == Some(key) {
            return;
        }
        let entry = self.selected_mod_entry().cloned();
        let (Some(gl_window), Some(renderer)) = (self.gl_window.as_ref(), self.renderer.as_mut())
        else {
            return;
        };
        let (result, name) = match &entry {
            None => (
                renderer.set_preview_skin(&gl_window.gl, None),
                "Piel predeterminada".to_string(),
            ),
            Some(entry) => {
                let name = entry.name().to_string();
                if let Some(error) = &entry.error {
                    (Err(error.clone()), name)
                } else if entry.has_skin() {
                    match loader::load_skin(&gl_window.gl, entry) {
                        Ok(skin) => (renderer.set_preview_skin(&gl_window.gl, Some(skin)), name),
                        Err(error) => (Err(error), name),
                    }
                } else {
                    // Un addon sin geometría se previsualiza con la piel
                    // predeterminada; al aplicarlo solo cambia su lógica.
                    (renderer.set_preview_skin(&gl_window.gl, None), name)
                }
            }
        };
        // La clave se marca también en error para no repetir la carga y el
        // aviso cada frame. RECARGAR LISTA cambia la generación y reintenta.
        self.preview_loaded = Some(key);
        if let Err(error) = result {
            log::warn!("vista previa de '{name}' no disponible: {error}");
            self.mods_toast = Some((
                format!("No se pudo previsualizar '{name}': {error}"),
                5.0,
                false,
            ));
        }
    }

    fn open_appearance(&mut self) {
        self.rebinding = None;
        self.text_fields.blur();
        self.menu_screen = MenuScreen::Appearance;
        self.refresh_mods();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.reset_appearance_preview();
        }
        self.sync_appearance_preview();
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
        self.mods_scroll = 0.0;
    }

    fn open_minimap_editor(&mut self) {
        self.rebinding = None;
        self.text_fields.blur();
        self.minimap_editor.open(&self.settings);
        self.menu_screen = MenuScreen::MinimapEditor;
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
    }

    fn apply_minimap_editor(&mut self) {
        self.settings.minimap_x = self.minimap_editor.draft_x.clamp(0.0, 1.0);
        self.settings.minimap_y = self.minimap_editor.draft_y.clamp(0.0, 1.0);
        self.settings.validate();
        let _ = self.settings.save();
        self.minimap_editor.toast_timer = 2.0;
        log::info!(
            "minimapa: posición {:.3}, {:.3}",
            self.settings.minimap_x,
            self.settings.minimap_y
        );
    }

    fn close_minimap_editor(&mut self) {
        self.minimap_editor.drag_offset = None;
        self.menu_screen = MenuScreen::Settings;
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
    }

    fn open_touch_editor(&mut self) {
        self.rebinding = None;
        self.text_fields.blur();
        self.touch_editor.open(&self.settings);
        self.menu_screen = MenuScreen::TouchEditor;
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
    }

    fn apply_touch_editor(&mut self) {
        self.settings.touch = self.touch_editor.draft.clone();
        self.settings.validate();
        let _ = self.settings.save();
        self.touch_editor.toast_timer = 2.0;
        log::info!(
            "controles táctiles: tamaño {:.2}, {} botones guardados",
            self.settings.touch.size,
            self.settings.touch.buttons.len()
        );
    }

    fn close_touch_editor(&mut self) {
        self.touch_editor.drag = None;
        self.menu_screen = MenuScreen::Settings;
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
    }

    fn open_map(&mut self) {
        if self.app_state != AppState::Playing || self.dead || self.map_open {
            return;
        }
        self.map_open = true;
        self.map_zoom = 1.0;
        self.map_pan = Vec2::ZERO;
        self.menu_clicked = false;
        self.menu_cooldown = 0.0;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.reset_map_drag();
        }
        self.release_cursor();
    }

    fn close_map(&mut self) {
        if !self.map_open {
            return;
        }
        self.map_open = false;
        self.menu_clicked = false;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.reset_map_drag();
        }
        if self.app_state == AppState::Playing {
            self.grab_cursor();
        }
    }

    /// Alterna la vista (tecla de cámara o botón táctil): el mismo recorrido
    /// que la tecla reasignable, con suavizado y órbita de reversa.
    fn cycle_view(&mut self) {
        self.view_mode = self.view_mode.toggled();
        self.cam_y_smooth = None;
        if self.view_mode.is_reverse() {
            self.rev_orbit_yaw = self.camera.yaw;
            self.rev_orbit_pitch = 0.2;
        }
        log::info!("vista: {}", self.view_mode.label());
    }

    fn toggle_cinematic(&mut self) {
        self.cinematic = !self.cinematic;
        log::info!(
            "modo cine: {}",
            if self.cinematic {
                "activado (F1 para volver)"
            } else {
                "desactivado"
            }
        );
    }

    fn on_keyboard(&mut self, event_loop: &ActiveEventLoop, event: &winit::event::KeyEvent) {
        let pressed = event.state == ElementState::Pressed;
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let code = match event.physical_key {
            PhysicalKey::Code(code) => Some(code),
            _ => None,
        };

        // Con el chat abierto, toda la entrada pertenece al campo de texto:
        // nada de mover al jugador ni disparar mientras se escribe.
        if self.chat.open {
            if pressed {
                if let Some(code) = code {
                    match code {
                        KeyCode::Escape if !event.repeat => {
                            self.close_chat();
                            return;
                        }
                        KeyCode::Enter | KeyCode::NumpadEnter if !event.repeat => {
                            self.send_chat();
                            return;
                        }
                        KeyCode::Tab => {
                            let players = self.chat_players();
                            let servers = self.chat_servers();
                            let input = self.text_fields.get_mut(TextFieldId::Chat);
                            self.chat.complete(input, &players, &servers);
                            return;
                        }
                        KeyCode::PageUp => {
                            self.chat.scroll_by(4);
                            return;
                        }
                        KeyCode::PageDown => {
                            self.chat.scroll_by(-4);
                            return;
                        }
                        KeyCode::ArrowUp if !event.repeat => {
                            let input = self.text_fields.get_mut(TextFieldId::Chat);
                            self.chat.history_prev(input);
                            return;
                        }
                        KeyCode::ArrowDown if !event.repeat => {
                            let input = self.text_fields.get_mut(TextFieldId::Chat);
                            self.chat.history_next(input);
                            return;
                        }
                        _ => {}
                    }
                    if self.text_fields.handle_key(code, ctrl, shift) {
                        return;
                    }
                }
                if let Some(text) = &event.text
                    && !ctrl
                {
                    self.text_fields.insert_text(text);
                }
            }
            return;
        }

        // Atajos de la pausa (Enter/Espacio reanudan, M/Retroceso al menú).
        if pressed && !event.repeat && self.app_state == AppState::Paused {
            match code {
                Some(KeyCode::Enter) | Some(KeyCode::Space) => {
                    self.app_state = AppState::Playing;
                    self.menu_cooldown = 0.0;
                    self.grab_cursor();
                    return;
                }
                Some(KeyCode::KeyM) | Some(KeyCode::Backspace) => {
                    self.app_state = AppState::Menu;
                    self.menu_screen = MenuScreen::Main;
                    self.text_fields.blur();
                    return;
                }
                _ => {}
            }
        }

        // Captura de remapeo: la siguiente tecla (salvo Escape) se asigna a la
        // acción seleccionada y se guarda en settings.json.
        if pressed
            && !event.repeat
            && let Some(index) = self.rebinding
            && let Some(code) = code
        {
            if code == KeyCode::Escape {
                self.rebinding = None;
            } else if let Some(action) = BindAction::ALL.get(index).copied() {
                action.set(&mut self.settings.keys, code);
                let _ = self.settings.save();
                log::info!("tecla de '{}' asignada a {code:?}", action.label());
                self.rebinding = None;
            }
            return;
        }

        // T abre el chat en partida; "/" lo abre con el comando ya empezado.
        if pressed
            && !event.repeat
            && self.app_state == AppState::Playing
            && !self.dead
            && !self.map_open
        {
            if !ctrl && event.text.as_deref() == Some("/") {
                self.open_chat(true);
                return;
            }
            match code {
                Some(KeyCode::KeyT) if !ctrl => {
                    self.open_chat(false);
                    return;
                }
                Some(KeyCode::Slash) if !ctrl => {
                    self.open_chat(true);
                    return;
                }
                _ => {}
            }
        }

        // Campos de texto de los menús (apodo, nombre de servidor, IP...).
        if pressed
            && self.app_state == AppState::Menu
            && self.handle_menu_text(event, code, ctrl, shift)
        {
            return;
        }

        // Navegación de Ajustes/Crear/Buscar con teclado.
        if pressed
            && !event.repeat
            && self.app_state == AppState::Menu
            && self.handle_menu_keys(code)
        {
            return;
        }

        self.input.on_key(event);

        let Some(code) = code else {
            return;
        };
        log::debug!("tecla {code:?} {:?}", event.state);

        // El overlay promete "pulsa cualquier tecla": pasada la protección de
        // 0,5 s, cualquier tecla revive (Escape sigue abriendo la pausa).
        if self.app_state == AppState::Playing
            && self.dead
            && self.death_revive_allowed
            && event.state == ElementState::Pressed
            && !event.repeat
            && code != KeyCode::Escape
        {
            self.request_respawn();
            return;
        }

        if event.state == ElementState::Released {
            if code == self.settings.keys.forward {
                self.sprint_latched = false;
            }
            return;
        }
        if event.repeat {
            return;
        }

        match code {
            KeyCode::Escape => match self.app_state {
                AppState::Playing => {
                    if self.map_open {
                        self.close_map();
                        return;
                    }
                    self.app_state = AppState::Paused;
                    self.menu_cooldown = 0.0;
                    self.release_cursor();
                }
                AppState::Paused => {
                    self.app_state = AppState::Playing;
                    self.menu_cooldown = 0.0;
                    self.grab_cursor();
                }
                AppState::Menu => {
                    // Escape vuelve atrás; solo sale del juego desde el menú
                    // principal. Antes cerraba el proceso desde cualquier menú.
                    if self.menu_screen == MenuScreen::Settings && self.settings_return_pause {
                        self.settings_return_pause = false;
                        self.menu_screen = MenuScreen::Main;
                        self.app_state = AppState::Paused;
                        self.release_cursor();
                    } else if self.menu_screen == MenuScreen::MinimapEditor {
                        self.close_minimap_editor();
                    } else if self.menu_screen == MenuScreen::TouchEditor {
                        self.close_touch_editor();
                    } else if matches!(
                        self.menu_screen,
                        MenuScreen::Play | MenuScreen::CreateServer | MenuScreen::FindServer
                    ) {
                        self.menu_screen = MenuScreen::Play;
                    } else if self.menu_screen != MenuScreen::Main {
                        self.menu_screen = MenuScreen::Main;
                    } else {
                        event_loop.exit();
                    }
                }
                AppState::Loading => {}
            },
            KeyCode::F1 => {
                if self.app_state == AppState::Playing {
                    self.toggle_cinematic();
                }
            }
            KeyCode::F3 => {
                if self.app_state == AppState::Playing {
                    // El estado vive en Ajustes (General) para que el mismo
                    // interruptor sirva para teclado, menú y botón táctil.
                    self.settings.debug_panel = !self.settings.debug_panel;
                }
            }
            KeyCode::KeyM => {
                if self.app_state == AppState::Playing && !self.dead {
                    if self.map_open {
                        self.close_map();
                    } else {
                        self.open_map();
                    }
                }
            }
            KeyCode::F11 => {
                if let Some(gl_window) = &self.gl_window {
                    match gl_window.toggle_fullscreen() {
                        Ok(enabled) => {
                            self.settings.fullscreen = enabled;
                            self.applied_fullscreen = enabled;
                            let _ = self.settings.save();
                            log::info!(
                                "{}",
                                if enabled {
                                    "pantalla completa"
                                } else {
                                    "modo ventana"
                                }
                            );
                        }
                        Err(err) => log::warn!("no se pudo cambiar el modo de pantalla: {err}"),
                    }
                }
            }
            code if code == self.settings.keys.view => {
                self.cycle_view();
            }
            code if code == self.settings.keys.forward => {
                let now = Instant::now();
                if let Some(last) = self.last_w_press
                    && now.duration_since(last) <= DOUBLE_TAP_WINDOW
                {
                    self.sprint_latched = true;
                }
                self.last_w_press = Some(now);
            }
            // Agacharse cancela el esprint de doble toque.
            code if code == self.settings.keys.sneak => self.sprint_latched = false,
            KeyCode::KeyK => {
                if self.app_state == AppState::Playing {
                    if self.dead {
                        if self.death_revive_allowed {
                            self.request_respawn();
                        }
                    } else if self.net.is_some() {
                        // La muerte la decide el servidor; el cliente no puede
                        // cambiar su propia vida sin que el siguiente snapshot
                        // se la devuelva.
                        if let Some(net) = &self.net {
                            net.send_kill();
                        }
                    } else {
                        self.die();
                    }
                }
            }
            KeyCode::KeyF => {
                if self.app_state == AppState::Playing && !self.dead {
                    self.do_melee();
                }
            }
            code if code == self.settings.keys.grenade
                && self.app_state == AppState::Playing
                && !self.dead =>
            {
                self.throw_grenade();
            }
            _ => {}
        }
    }

    /// Campo de texto que corresponde a la pantalla y fila actuales. `None`
    /// cuando la fila seleccionada no es editable con teclado.
    fn menu_text_field(&self) -> Option<TextFieldId> {
        match self.menu_screen {
            MenuScreen::Main => Some(TextFieldId::Nickname),
            MenuScreen::Settings => {
                if self.settings_ui.selected_id() == Some(SettingId::PlayerName) {
                    Some(TextFieldId::Nickname)
                } else {
                    None
                }
            }
            MenuScreen::CreateServer => match self.server_create_selected {
                0 => Some(TextFieldId::ServerName),
                2 => Some(TextFieldId::ServerMap),
                _ => None,
            },
            MenuScreen::FindServer => {
                if self.find_server_selected == self.find_servers.len() {
                    Some(TextFieldId::FindDirect)
                } else {
                    None
                }
            }
            MenuScreen::Play
            | MenuScreen::Mods
            | MenuScreen::Appearance
            | MenuScreen::MinimapEditor
            | MenuScreen::TouchEditor => None,
        }
    }

    /// Procesa texto y teclas de edición para el campo activo del menú.
    /// Devuelve `true` si consumió el evento; las flechas verticales y Escape
    /// sin foco siguen su curso normal para navegar.
    fn handle_menu_text(
        &mut self,
        event: &winit::event::KeyEvent,
        code: Option<KeyCode>,
        ctrl: bool,
        shift: bool,
    ) -> bool {
        let Some(field) = self.menu_text_field() else {
            return false;
        };
        let focused = self.text_fields.focused() == Some(field);

        if code == Some(KeyCode::Escape) && focused {
            self.text_fields.blur();
            return true;
        }

        let has_text = event
            .text
            .as_ref()
            .map(|text| text.chars().any(|c| !c.is_control()))
            .unwrap_or(false);
        let plain_horizontal = matches!(code, Some(KeyCode::ArrowLeft | KeyCode::ArrowRight));
        let backspace = code == Some(KeyCode::Backspace);
        let edit_key = matches!(code, Some(KeyCode::Delete | KeyCode::Home | KeyCode::End))
            || (ctrl
                && matches!(
                    code,
                    Some(KeyCode::KeyA | KeyCode::KeyC | KeyCode::KeyV | KeyCode::KeyX)
                ))
            || ((ctrl || shift) && plain_horizontal);

        // Retroceso sin foco se deja pasar a la navegación del menú (volver
        // atrás): si el campo estuviera vacío, enfocarlo impediría salir de
        // esa fila. Las flechas horizontales solas tampoco roban el foco.
        if !focused && backspace {
            return false;
        }

        if !focused {
            if has_text || edit_key {
                self.text_fields.focus(field);
            } else {
                return false;
            }
        }

        if has_text {
            if !ctrl && let Some(text) = &event.text {
                self.text_fields.insert_text(text);
            }
            if field == TextFieldId::Nickname {
                self.sync_nickname();
            }
            return true;
        }

        if let Some(code) = code {
            if (edit_key || backspace || plain_horizontal)
                && self.text_fields.handle_key(code, ctrl, shift)
            {
                if field == TextFieldId::Nickname {
                    self.sync_nickname();
                }
                return true;
            }
            if matches!(code, KeyCode::Enter | KeyCode::Tab) {
                // Enter/Tab cierran la edición y dejan que el menú actúe
                // (crear servidor, conectar, cambiar de categoría...).
                self.text_fields.blur();
                return false;
            }
        }
        false
    }

    /// Teclas de navegación de las pantallas de menú. Devuelve `true` si la
    /// tecla se consumió.
    fn handle_menu_keys(&mut self, code: Option<KeyCode>) -> bool {
        let Some(code) = code else {
            return false;
        };
        match self.menu_screen {
            MenuScreen::MinimapEditor => match code {
                KeyCode::Escape | KeyCode::Backspace => {
                    self.close_minimap_editor();
                    true
                }
                _ => false,
            },
            MenuScreen::TouchEditor => match code {
                KeyCode::Escape | KeyCode::Backspace => {
                    self.close_touch_editor();
                    true
                }
                _ => false,
            },
            MenuScreen::Mods | MenuScreen::Appearance => {
                let appearance = self.menu_screen == MenuScreen::Appearance;
                match code {
                    KeyCode::ArrowUp => {
                        // En MODS no se puede bajar de la primera fila, que ya
                        // es un mod; APARIENCIA sí permite elegir la default.
                        let min = if appearance {
                            0
                        } else {
                            usize::from(!self.mod_catalog.mods.is_empty())
                        };
                        self.mods_selected = self.mods_selected.saturating_sub(1).max(min);
                        true
                    }
                    KeyCode::ArrowDown => {
                        if self.mods_selected < self.visible_mod_count() {
                            self.mods_selected += 1;
                        }
                        true
                    }
                    KeyCode::KeyR => {
                        self.refresh_mods();
                        true
                    }
                    KeyCode::Enter | KeyCode::Space => {
                        self.apply_selected_mod();
                        true
                    }
                    KeyCode::Backspace => {
                        if appearance {
                            self.release_appearance_preview();
                        }
                        self.menu_screen = MenuScreen::Main;
                        true
                    }
                    _ => false,
                }
            }
            MenuScreen::Settings => {
                match code {
                    KeyCode::Tab => {
                        let index = SettingsCategory::ALL
                            .iter()
                            .position(|category| *category == self.settings_ui.category)
                            .unwrap_or(0);
                        let next = if self.modifiers.shift_key() {
                            (index + SettingsCategory::ALL.len() - 1) % SettingsCategory::ALL.len()
                        } else {
                            (index + 1) % SettingsCategory::ALL.len()
                        };
                        self.settings_ui
                            .select_category(SettingsCategory::ALL[next]);
                    }
                    KeyCode::ArrowUp => self.settings_ui.move_selection(-1),
                    KeyCode::ArrowDown => self.settings_ui.move_selection(1),
                    KeyCode::ArrowLeft => {
                        if let Some(index) = self.settings_ui.selected_bind() {
                            self.rebinding = Some(index);
                        } else if let Some(id) = self.settings_ui.selected_id()
                            && let Some(index) = self.adjust_setting(id, -1)
                        {
                            self.rebinding = Some(index);
                        }
                    }
                    KeyCode::ArrowRight | KeyCode::Enter | KeyCode::Space => {
                        if let Some(index) = self.settings_ui.selected_bind() {
                            self.rebinding = Some(index);
                        } else if let Some(id) = self.settings_ui.selected_id() {
                            if id == SettingId::MinimapPosition {
                                self.open_minimap_editor();
                            } else if id == SettingId::TouchEditor {
                                self.open_touch_editor();
                            } else if let Some(index) = self.adjust_setting(id, 1) {
                                self.rebinding = Some(index);
                            }
                        }
                    }
                    KeyCode::Backspace => {
                        self.text_fields.blur();
                        if self.settings_return_pause {
                            self.settings_return_pause = false;
                            self.menu_screen = MenuScreen::Main;
                            self.app_state = AppState::Paused;
                            self.release_cursor();
                        } else {
                            self.menu_screen = MenuScreen::Main;
                        }
                    }
                    _ => return false,
                }
                true
            }
            MenuScreen::CreateServer => match code {
                KeyCode::ArrowUp => {
                    self.server_create_selected = self.server_create_selected.saturating_sub(1);
                    true
                }
                KeyCode::ArrowDown => {
                    self.server_create_selected = (self.server_create_selected + 1).min(3);
                    true
                }
                KeyCode::Tab => {
                    self.server_create_selected = (self.server_create_selected + 1) % 4;
                    true
                }
                KeyCode::ArrowLeft => {
                    match self.server_create_selected {
                        1 => {
                            self.server_max_players =
                                self.server_max_players.saturating_sub(1).max(1);
                        }
                        3 => {
                            self.server_mode = match self.server_mode {
                                GameMode::Ffa => GameMode::Teams,
                                GameMode::Teams => GameMode::Ffa,
                            };
                        }
                        _ => {}
                    }
                    true
                }
                KeyCode::ArrowRight | KeyCode::Equal | KeyCode::NumpadAdd => {
                    match self.server_create_selected {
                        1 => {
                            self.server_max_players = (self.server_max_players + 1).min(64);
                        }
                        3 => {
                            self.server_mode = match self.server_mode {
                                GameMode::Ffa => GameMode::Teams,
                                GameMode::Teams => GameMode::Ffa,
                            };
                        }
                        _ => {}
                    }
                    true
                }
                KeyCode::Minus | KeyCode::NumpadSubtract => {
                    if self.server_create_selected == 1 {
                        self.server_max_players = self.server_max_players.saturating_sub(1).max(1);
                    }
                    true
                }
                KeyCode::Enter => {
                    self.text_fields.blur();
                    self.start_server();
                    true
                }
                KeyCode::Backspace => {
                    self.text_fields.blur();
                    self.menu_screen = MenuScreen::Play;
                    true
                }
                _ => false,
            },
            MenuScreen::FindServer => match code {
                KeyCode::ArrowUp => {
                    self.find_server_selected = self.find_server_selected.saturating_sub(1);
                    true
                }
                KeyCode::ArrowDown => {
                    let max = self.find_servers.len();
                    if self.find_server_selected < max {
                        self.find_server_selected += 1;
                    }
                    true
                }
                KeyCode::KeyR => {
                    self.scan_lan();
                    true
                }
                KeyCode::Enter => {
                    self.text_fields.blur();
                    self.connect_selected_find_server();
                    true
                }
                KeyCode::Backspace => {
                    self.text_fields.blur();
                    self.menu_screen = MenuScreen::Play;
                    true
                }
                _ => false,
            },
            MenuScreen::Main | MenuScreen::Play => false,
        }
    }

    /// Avanza el reloj y devuelve el `dt` del frame y los pasos que toca simular.
    fn pump_time(&mut self) -> (f64, StepInfo) {
        let now = Instant::now();
        let frame_dt = self
            .last_frame
            .map(|last| (now - last).as_secs_f64())
            .unwrap_or(0.0)
            .min(1.0);
        self.last_frame = Some(now);

        let info = self.stepper.advance(frame_dt);
        (frame_dt, info)
    }

    /// Traduce el teclado a la intención de movimiento del tick.
    fn build_input(&self) -> InputCommand {
        // Con el mapa abierto o el chat desplegado el jugador está
        // consultando/escribiendo, no moviéndose: se manda intención neutra.
        if self.map_open || self.chat.open {
            return InputCommand {
                yaw: self.camera.yaw,
                pitch: self.camera.pitch,
                ..Default::default()
            };
        }
        let keys = &self.settings.keys;
        let axis = |positive: KeyCode, negative: KeyCode| {
            (self.input.is_down(positive) as i32 - self.input.is_down(negative) as i32) as f32
        };
        // El joystick táctil y el stick izquierdo del mando se suman al
        // teclado y se acotan: un dedo al fondo (o el stick a tope) no puede
        // pedir más velocidad que mantener las dos teclas.
        let (touch_side, touch_forward) = self.touch.move_axis;
        let (pad_side, pad_forward) = self.gamepad.move_axis;
        InputCommand {
            forward: (axis(keys.forward, keys.back) + touch_forward + pad_forward).clamp(-1.0, 1.0),
            strafe: (axis(keys.right, keys.left) + touch_side + pad_side).clamp(-1.0, 1.0),
            jump: self.input.is_down(keys.jump)
                || self.touch.is_held(TouchButton::Jump)
                || self.gamepad.is_held(TouchButton::Jump),
            sneak: self.input.is_down(keys.sneak)
                || self.touch.is_held(TouchButton::Sneak)
                || self.gamepad.is_held(TouchButton::Sneak),
            sprint: self.input.is_down(keys.sprint)
                || (self.sprint_latched && self.input.is_down(keys.forward))
                || self.touch.is_held(TouchButton::Sprint)
                || self.gamepad.is_held(TouchButton::Sprint),
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
        }
    }

    fn render_loading(&mut self) {
        if self.grabbed {
            self.release_cursor();
        }
        let (width, height) = self.size;
        let Some(gl_window) = self.gl_window.as_ref() else {
            return;
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Some((w, h)) = self.pending_resize.take() {
            gl_window.resize(w, h);
        }
        unsafe {
            gl_window.gl.viewport(0, 0, width as i32, height as i32);
            gl_window.gl.clear_color(0.05, 0.06, 0.08, 1.0);
            gl_window
                .gl
                .clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        let progress = loading_progress(self.load_origin, self.load_stage, self.load_stage_timer);
        let stage = self.load_stage.label();
        // El estado de conexión solo tiene sentido al unirse; al arrancar no
        // hay red de por medio.
        let status = (self.load_origin == LoadOrigin::Join).then_some(self.stats.connection);
        renderer.draw_loading(&gl_window.gl, width, height, progress, stage, status);
    }

    fn render_menu(&mut self) {
        if self.grabbed {
            self.release_cursor();
        }
        let (width, height) = self.size;

        // Los dispositivos de audio se enumeran al abrir el menú por primera
        // vez y cada vez que se entra en Ajustes; no cada frame.
        if !self.voice_devices_loaded {
            self.refresh_voice_devices();
        }
        self.voice.apply(&self.settings, &self.voice_devices);
        let voice_status = self.voice.status().to_string();
        let mic_level = self.voice.mic_level();

        let Some(gl_window) = self.gl_window.as_ref() else {
            return;
        };
        if let Some((w, h)) = self.pending_resize.take() {
            gl_window.resize(w, h);
        }

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.preview_pose = self.mod_pose;

        // Ajustes usa un fondo oscuro opaco, también cuando se abre desde la
        // pausa: el overlay semitransparente anterior dependía del frame que
        // quedaba en el buffer y podía verse negro. El resto de pantallas de
        // menú comparten el mundo animado del menú principal; la pausa sigue
        // mostrando la escena del juego.
        if matches!(
            self.menu_screen,
            MenuScreen::Settings
                | MenuScreen::Mods
                | MenuScreen::Appearance
                | MenuScreen::MinimapEditor
                | MenuScreen::TouchEditor
        ) {
            renderer.draw_dark_background(&gl_window.gl, width, height);
        } else {
            renderer.draw_menu_background(&gl_window.gl, width, height, self.menu_time);
        }

        // El panel 3D se pinta antes que el HUD del menú. La vista previa del
        // menú principal se puede arrastrar; APARIENCIA usa un panel grande.
        if self.menu_screen == MenuScreen::Main {
            renderer.draw_menu_preview(
                &gl_window.gl,
                width,
                height,
                self.menu_time,
                self.mouse_pos,
                self.menu_clicked,
                self.mouse_left_down,
            );
        }
        // APARIENCIA pinta su vista previa después del HUD de la lista. Así el
        // clic que cambia la selección se procesa antes y el modelo nuevo
        // aparece en el mismo frame.
        let preview_clicked = self.menu_clicked;

        let mut editor_action = MinimapEditorAction::None;
        let mut touch_editor_action = TouchEditorAction::None;
        let mut mods_action = ModsAction::None;
        let action = if self.menu_screen == MenuScreen::CreateServer {
            renderer.draw_create_server(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                &mut self.text_fields,
                &mut self.server_max_players,
                &mut self.server_mode,
                &mut self.server_create_selected,
                self.server_error.as_deref(),
            )
        } else if self.menu_screen == MenuScreen::FindServer {
            renderer.draw_find_server(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                &self.find_servers,
                &mut self.find_server_selected,
                &mut self.text_fields,
                self.find_scan.is_some(),
                self.find_error.as_deref(),
            )
        } else if self.menu_screen == MenuScreen::MinimapEditor {
            editor_action = renderer.draw_minimap_editor(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                self.mouse_left_down,
                &mut self.minimap_editor,
            );
            MenuAction::None
        } else if self.menu_screen == MenuScreen::TouchEditor {
            touch_editor_action = renderer.draw_touch_editor(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                self.mouse_left_down,
                &mut self.touch_editor,
            );
            MenuAction::None
        } else if matches!(self.menu_screen, MenuScreen::Mods | MenuScreen::Appearance) {
            let active_skin = self.active_skin.as_deref();
            let notice = self.mods_notice.as_deref();
            let toast = self
                .mods_toast
                .as_ref()
                .map(|(message, _, ok)| (message.as_str(), *ok));
            mods_action = renderer.draw_mods(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                &self.mod_catalog,
                &mut self.mods_selected,
                &mut self.mods_scroll,
                active_skin,
                notice,
                toast,
                self.menu_screen == MenuScreen::Appearance,
                #[cfg(target_os = "android")]
                !crate::platform::android::has_all_files_access(),
                #[cfg(not(target_os = "android"))]
                false,
            );
            MenuAction::None
        } else {
            renderer.draw_menu(
                &gl_window.gl,
                width,
                height,
                self.menu_time,
                self.mouse_pos,
                self.menu_screen,
                self.menu_clicked,
                self.mouse_left_down,
                &mut self.settings,
                &mut self.settings_ui,
                self.rebinding,
                &mut self.text_fields,
                &self.voice_devices,
                &voice_status,
                mic_level,
                self.gamepad.name.as_deref(),
            )
        };
        // Consumir el clic siempre (evita que hover reactive cambios)
        self.menu_clicked = false;
        if action != MenuAction::None {
            self.menu_cooldown = 0.5;
        }
        if matches!(self.menu_screen, MenuScreen::Main | MenuScreen::Settings) {
            self.sync_nickname();
        }

        match editor_action {
            MinimapEditorAction::None => {}
            MinimapEditorAction::Apply => self.apply_minimap_editor(),
            MinimapEditorAction::Restore => self.minimap_editor.restore_default(),
            MinimapEditorAction::Exit => self.close_minimap_editor(),
        }
        match touch_editor_action {
            TouchEditorAction::None => {}
            TouchEditorAction::Apply => self.apply_touch_editor(),
            TouchEditorAction::Restore => self.touch_editor.restore_default(),
            TouchEditorAction::Exit => self.close_touch_editor(),
        }

        if mods_action != ModsAction::None {
            self.menu_cooldown = 0.5;
        }
        match mods_action {
            ModsAction::None => {}
            ModsAction::Apply => self.apply_selected_mod(),
            ModsAction::Refresh => {
                self.refresh_mods();
                self.mods_scroll = 0.0;
            }
            #[cfg(target_os = "android")]
            ModsAction::Permissions => crate::platform::android::request_storage_access(),
            #[cfg(not(target_os = "android"))]
            ModsAction::Permissions => {}
            ModsAction::Back => {
                if self.menu_screen == MenuScreen::Appearance {
                    self.release_appearance_preview();
                }
                self.menu_screen = MenuScreen::Main;
            }
        }

        if self.menu_screen == MenuScreen::Appearance {
            self.sync_appearance_preview();
            if let (Some(gl_window), Some(renderer)) =
                (self.gl_window.as_ref(), self.renderer.as_mut())
            {
                renderer.draw_appearance_preview(
                    &gl_window.gl,
                    width,
                    height,
                    self.menu_time,
                    self.mouse_pos,
                    preview_clicked,
                    self.mouse_left_down,
                );
            }
        }

        match action {
            MenuAction::None => {}
            MenuAction::Play => {
                self.rebinding = None;
                self.text_fields.blur();
                self.chat.close();
                // Jugar offline: sin red, así que la carga empieza por el
                // mapa en lugar de por la conexión.
                self.start_join_loading();
            }
            MenuAction::OpenPlay => {
                self.text_fields.blur();
                self.menu_screen = MenuScreen::Play;
            }
            MenuAction::OpenMods => {
                self.open_mods();
            }
            MenuAction::OpenAppearance => {
                self.open_appearance();
            }
            MenuAction::OpenSettings => {
                self.rebinding = None;
                self.text_fields.blur();
                self.refresh_voice_devices();
                self.settings_ui.select_category(SettingsCategory::General);
                self.menu_screen = MenuScreen::Settings;
                self.settings_return_pause = self.app_state == AppState::Paused;
            }
            MenuAction::OpenMinimapEditor => {
                self.open_minimap_editor();
            }
            MenuAction::OpenTouchEditor => {
                self.open_touch_editor();
            }
            MenuAction::Back => {
                self.rebinding = None;
                self.text_fields.blur();
                if self.menu_screen == MenuScreen::Settings && self.settings_return_pause {
                    self.settings_return_pause = false;
                    self.menu_screen = MenuScreen::Main;
                    self.app_state = AppState::Paused;
                    self.release_cursor();
                } else if self.menu_screen == MenuScreen::FindServer
                    || self.menu_screen == MenuScreen::CreateServer
                {
                    // Estas pantallas se abren desde "Jugar": VOLVER debe
                    // devolver allí, no saltar al menú principal.
                    self.menu_screen = MenuScreen::Play;
                } else {
                    self.menu_screen = MenuScreen::Main;
                }
            }
            MenuAction::CreateServer => {
                if self.menu_screen == MenuScreen::CreateServer {
                    self.start_server();
                } else {
                    self.text_fields.blur();
                    self.menu_screen = MenuScreen::CreateServer;
                }
            }
            MenuAction::FindServer => {
                self.text_fields.blur();
                self.menu_screen = MenuScreen::FindServer;
            }
            MenuAction::Connect => {
                self.connect_selected_find_server();
            }
            MenuAction::ScanLan => {
                self.scan_lan();
            }
            MenuAction::Rebind(index) => {
                self.rebinding = Some(index);
            }
            MenuAction::Quit => {
                // process::exit no ejecuta Drop: la desconexión limpia tiene
                // que enviarse aquí antes de terminar, igual que el aviso a
                // Discord para que no quede la partida publicada.
                self.presence.shutdown();
                if let Some(net) = self.net.take() {
                    net.disconnect();
                }
                self.shutdown_server();
                std::process::exit(0);
            }
        }

        // Teclado en pantalla: también en el menú, para los campos de texto
        // (apodo, IP, nombre de servidor/mapa). Va el último, por encima de
        // todo lo demás.
        let keyboard = self.keyboard_visible().then(|| self.keyboard_layout());
        if let (Some(gl_window), Some(renderer), Some(kb)) = (
            self.gl_window.as_ref(),
            self.renderer.as_mut(),
            keyboard.as_ref(),
        ) {
            let enter = if self.chat.open { "ENVIAR" } else { "LISTO" };
            renderer.draw_touch_keyboard(&gl_window.gl, width, height, kb, &self.kb, enter);
        }
    }

    /// Cierra el servidor local si sigue vivo. Se usa al salir y al crear
    /// otro servidor para no acumular procesos escuchando en el mismo puerto.
    fn shutdown_server(&mut self) {
        // Servidor embebido (Android): se pide la parada y se espera a que el
        // hilo suelte el puerto UDP antes de poder volver a vincular.
        #[cfg(target_os = "android")]
        {
            if let Some(control) = self.server_control.take() {
                control.request_stop();
            }
            if let Some(thread) = self.server_thread.take() {
                match thread.join() {
                    Ok(outcome) => log::info!("servidor embebido detenido ({outcome:?})"),
                    Err(_) => log::warn!("el hilo del servidor embebido terminó con pánico"),
                }
            }
        }
        if let Some(mut child) = self.server_process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn start_server(&mut self) {
        let name = self
            .text_fields
            .get(TextFieldId::ServerName)
            .text()
            .trim()
            .to_string();
        let name = if name.is_empty() {
            "Strike Fire Server".to_string()
        } else {
            name
        };
        let map = self
            .text_fields
            .get(TextFieldId::ServerMap)
            .text()
            .trim()
            .to_string();
        let map = if map.is_empty() {
            "probe_map".to_string()
        } else {
            map
        };
        log::info!(
            "CREAR SERVIDOR: name={} max_players={} map={} mode={}",
            name,
            self.server_max_players,
            map,
            self.server_mode.label()
        );
        self.server_error = None;
        // Lo que se publica en el Rich Presence mientras dure la sesión.
        let hosting = GameSession {
            server: Some(name.clone()),
            map: Some(map.clone()),
            mode: Some(self.server_mode.label().to_string()),
            max_players: self.server_max_players,
        };
        // Escuchar en todas las interfaces para que otros equipos de la LAN
        // puedan entrar. El cliente local conecta a loopback: anunciar
        // 127.0.0.1 a los demás no funcionaría, y antes el servidor se ataba
        // solo a loopback mientras el descubrimiento publicaba la IP LAN.
        let bind = "0.0.0.0:27015";
        let connect = "127.0.0.1:27015";

        // En Android no hay binario `sf-server` que lanzar: el servidor va
        // embebido en un hilo del propio cliente. La parada es una bandera;
        // `shutdown_server` la levanta y espera al hilo.
        #[cfg(target_os = "android")]
        {
            self.shutdown_server();
            let mode = match self.server_mode {
                GameMode::Ffa => "ffa".to_string(),
                GameMode::Teams => "teams".to_string(),
            };
            let addr: std::net::SocketAddr = match bind.parse() {
                Ok(addr) => addr,
                Err(err) => {
                    let message = format!("Dirección de servidor inválida ({bind}): {err}");
                    log::error!("{message}");
                    self.server_error = Some(message);
                    return;
                }
            };
            let mut control = sf_server::sim::ServerControl::new();
            // Mods del servidor: los mismos que ve el cliente (carpeta
            // interna extraída del APK más la compartida si hay permiso).
            if let Some(shared) = crate::platform::android::shared_mods_dir() {
                control = control.with_mods_dir(shared);
            }
            let control = std::sync::Arc::new(control);
            let thread_control = control.clone();
            let max_players = self.server_max_players;
            let thread = std::thread::Builder::new()
                .name("sf-server".to_string())
                .spawn(move || {
                    // `Restart` pedido por el host: en proceso no se puede
                    // reexec, así que se vuelve a entrar en el bucle con los
                    // mismos argumentos.
                    loop {
                        let outcome = sf_server::sim::run_with_control(
                            addr,
                            name.clone(),
                            map.clone(),
                            mode.clone(),
                            max_players,
                            false,
                            &thread_control,
                        );
                        if thread_control.stopped()
                            || outcome != sf_server::sim::RunOutcome::Restart
                        {
                            return outcome;
                        }
                        log::info!("servidor embebido: reinicio solicitado");
                    }
                });
            match thread {
                Ok(thread) => {
                    log::info!("servidor embebido lanzado en un hilo: {bind}");
                    self.server_control = Some(control);
                    self.server_thread = Some(thread);
                }
                Err(err) => {
                    let message = format!("No se pudo lanzar el servidor embebido: {err}");
                    log::error!("{message}");
                    self.server_error = Some(message);
                    return;
                }
            }
            match connect.parse() {
                Ok(addr) => {
                    self.connect_addr(addr);
                    self.session = Some(hosting);
                }
                Err(err) => {
                    let message = format!("Dirección local inválida ({connect}): {err}");
                    log::error!("{message}");
                    self.server_error = Some(message);
                }
            }
            return;
        }

        // Resto: lanzar el binario `sf-server` como proceso aparte.
        #[cfg(not(target_os = "android"))]
        {
            let mut candidates: Vec<std::path::PathBuf> = Vec::new();
            if let Ok(exe) = std::env::current_exe()
                && let Some(dir) = exe.parent()
            {
                candidates.push(dir.join("sf-server"));
                candidates.push(dir.join("sf-server.exe"));
            }
            candidates.push(std::path::PathBuf::from("target/debug/sf-server"));
            candidates.push(std::path::PathBuf::from("target/release/sf-server"));
            candidates.push(std::path::PathBuf::from("sf-server"));

            self.shutdown_server();
            let mut spawned = false;
            for candidate in candidates {
                if !candidate.exists() {
                    continue;
                }
                let mut command = std::process::Command::new(&candidate);
                command
                    .arg("--name")
                    .arg(&name)
                    .arg("--bind")
                    .arg(bind)
                    .arg("--map")
                    .arg(&map)
                    .arg("--mode")
                    .arg(match self.server_mode {
                        GameMode::Ffa => "ffa",
                        GameMode::Teams => "teams",
                    })
                    .arg("--max-players")
                    .arg(self.server_max_players.to_string());
                // En Windows el cliente es GUI: si el servidor se lanzara como
                // consola, aparecería una ventana negra junto al juego.
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    command.creation_flags(CREATE_NO_WINDOW);
                }
                match command.spawn() {
                    Ok(child) => {
                        log::info!("servidor lanzado: {}", candidate.display());
                        self.server_process = Some(child);
                        spawned = true;
                        break;
                    }
                    Err(err) => log::warn!("no se pudo lanzar {}: {err}", candidate.display()),
                }
            }

            if !spawned {
                let message = "No se encontró sf-server junto al cliente ni en target/. Compila el workspace o coloca sf-server.exe junto a sf-client.exe.";
                log::error!("{message}");
                self.server_error = Some(message.to_string());
                return;
            }

            // Conectar al servidor recién lanzado. Si aún no ha hecho bind, el
            // hilo de red reintenta el Hello periódicamente.
            match connect.parse() {
                Ok(addr) => {
                    self.connect_addr(addr);
                    self.session = Some(hosting);
                }
                Err(err) => {
                    let message = format!("Dirección local inválida ({connect}): {err}");
                    log::error!("{message}");
                    self.server_error = Some(message);
                }
            }
        }
    }

    fn scan_lan(&mut self) {
        // Si ya hay una búsqueda en curso no se lanza otra: repetir R no debe
        // acumular hilos ni bloquear el evento de teclado.
        if self.find_scan.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("lan-scan".to_string())
            .spawn(move || {
                // Algo más de 2 s: el servidor anuncia su presencia cada 2 s,
                // así una sola pulsación no se pierde entre broadcasts.
                let servers = crate::net::discover_lan(2_200);
                let _ = tx.send(servers);
            });
        match handle {
            Ok(_) => self.find_scan = Some(rx),
            Err(err) => log::warn!("no se pudo lanzar la búsqueda LAN: {err}"),
        }
    }

    /// Recoge el resultado de la búsqueda LAN sin bloquear el hilo principal.
    fn poll_lan_scan(&mut self) {
        let outcome = match self.find_scan.as_ref() {
            Some(rx) => rx.try_recv(),
            None => return,
        };
        match outcome {
            Ok(servers) => {
                self.find_servers = servers;
                self.find_scan = None;
                if self.find_server_selected > self.find_servers.len() {
                    self.find_server_selected = self.find_servers.len();
                }
                log::info!(
                    "búsqueda LAN terminada: {} servidor(es)",
                    self.find_servers.len()
                );
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.find_scan = None;
                log::warn!("la búsqueda LAN terminó sin enviar resultados");
            }
        }
    }

    /// Punto de entrada para `--connect`: arranca la red antes de que la
    /// ventana exista, de modo que el evento `resumed` solo tenga que crear el
    /// contexto gráfico.
    pub fn connect_to(&mut self, addr: std::net::SocketAddr) {
        self.connect_addr(addr);
    }

    /// Datos de sesión para unirse a `addr`: los metadatos del anuncio LAN si
    /// la dirección está en la lista de servidores; si no, solo la dirección.
    fn session_for(&self, addr: std::net::SocketAddr) -> GameSession {
        if let Some(found) = self.find_servers.iter().find(|s| s.addr == addr) {
            return GameSession {
                server: Some(found.name.clone()),
                map: Some(found.map.clone()),
                mode: Some(GameMode::from_announce(&found.mode).label().to_string()),
                max_players: found.max_players,
            };
        }
        GameSession {
            server: Some(addr.to_string()),
            map: None,
            mode: None,
            max_players: 0,
        }
    }

    fn connect_addr(&mut self, addr: std::net::SocketAddr) {
        match crate::net::NetClient::connect(addr, &self.settings.player_name) {
            Ok(nc) => {
                self.net = Some(nc);
                self.find_error = None;
                self.net_players.clear();
                self.remote_players.clear();
                self.remote_poses.clear();
                self.remote_ragdolls.clear();
                self.cinematic = false;
                self.cinematic_amount = 0.0;
                self.map_open = false;
                self.grenades.clear();
                self.net_aligned = false;
                self.net_generation = 0;
                self.assigned_name = None;
                self.net_needs_realign = false;
                self.settings.recent_server = addr.to_string();
                let _ = self.settings.save();
                // Lo que se sabe del servidor (anuncio LAN o solo la
                // dirección) alimenta el Rich Presence mientras se juega.
                let session = self.session_for(addr);
                self.session = Some(session);
                self.start_join_loading();
            }
            Err(e) => {
                let message = format!("No se pudo conectar a {addr}: {e}");
                log::warn!("{message}");
                self.find_error = Some(message);
            }
        }
    }

    /// Pone la pantalla de carga en modo unión. Sin red (jugar offline) no
    /// hay nada que conectar, así que se empieza directamente por el mapa.
    fn start_join_loading(&mut self) {
        self.app_state = AppState::Loading;
        self.loading_timer = 0.0;
        self.load_origin = LoadOrigin::Join;
        self.join_world_received = false;
        // Sin red no hay servidor que describir en el Rich Presence.
        if self.net.is_none() {
            self.session = None;
        }
        let stage = if self.net.is_some() {
            LoadStage::Connecting
        } else {
            LoadStage::Map
        };
        self.enter_load_stage(stage);
    }

    /// Cambia a otra etapa de la pantalla de carga y reinicia su reloj. El
    /// trabajo de la etapa se ejecuta en el siguiente tick, cuando ya hay
    /// renderer.
    fn enter_load_stage(&mut self, stage: LoadStage) {
        self.load_stage = stage;
        self.load_stage_timer = 0.0;
        self.load_stage_started = false;
    }

    /// Avanza la pantalla de carga: primero ejecuta el trabajo de la etapa
    /// actual (una sola vez) y, cuando lleva el tiempo mínimo visible, pasa
    /// a la siguiente. Sin renderer todavía no hay nada que hacer.
    fn tick_loading(&mut self, frame_dt: f32) {
        self.load_stage_timer += frame_dt;
        if self.renderer.is_none() {
            return;
        }
        if !self.load_stage_started {
            self.load_stage_started = true;
            self.run_load_stage();
        }
        if self.load_stage_timer < LOAD_STAGE_MIN {
            return;
        }
        match self.load_origin {
            LoadOrigin::Startup => self.tick_startup_load(),
            LoadOrigin::Join => self.tick_join_load(),
        }
    }

    /// Trabajo real de la etapa actual. Se ejecuta una sola vez por etapa:
    /// en la unión el mapa lo manda el servidor y aquí no toca nada.
    fn run_load_stage(&mut self) {
        match self.load_stage {
            LoadStage::Map => {
                if self.load_origin == LoadOrigin::Startup {
                    self.rebuild_world_mesh();
                }
            }
            LoadStage::Textures => {
                let selected = {
                    let Some(gl_window) = self.gl_window.as_ref() else {
                        return;
                    };
                    loader::load_selected_textures(
                        &gl_window.gl,
                        &self.mod_catalog,
                        self.settings.skin_mod.as_deref(),
                    )
                };
                self.active_skin = selected.active_id;
                self.mods_notice = selected.warning;
                self.pending_scripts_id = selected.scripts_id;
                if let (Some(gl_window), Some(renderer)) =
                    (self.gl_window.as_ref(), self.renderer.as_mut())
                    && let Err(err) = renderer.replace_skin(&gl_window.gl, selected.skin)
                {
                    log::error!("no se pudo aplicar la piel: {err}");
                }
            }
            LoadStage::Scripts => {
                let pending = self.pending_scripts_id.take();
                self.mod_runtime =
                    loader::load_selected_scripts(&self.mod_catalog, pending.as_deref());
            }
            // No aparecen en el arranque.
            LoadStage::Connecting => {}
        }
    }

    /// Arranque: mapa, texturas y scripts; al terminar, al menú principal.
    fn tick_startup_load(&mut self) {
        match self.load_stage {
            LoadStage::Map => self.enter_load_stage(LoadStage::Textures),
            LoadStage::Textures => self.enter_load_stage(LoadStage::Scripts),
            LoadStage::Scripts => {
                log::info!("carga inicial completada");
                self.app_state = AppState::Menu;
                self.menu_cooldown = 0.0;
            }
            // No aparece en el arranque.
            LoadStage::Connecting => {}
        }
    }

    /// Unión: la etapa de conexión avanza con el `Welcome` y la del mapa
    /// cuando el mundo llega del servidor (o se agota el margen por si los
    /// fragmentos se pierden). Un mapa base (revisión 0) no traerá
    /// `WorldState`, así que no hay nada que esperar.
    fn tick_join_load(&mut self) {
        match self.load_stage {
            LoadStage::Connecting => {
                if self.net.is_none() || self.net.as_ref().is_some_and(|net| net.id().is_some()) {
                    self.enter_load_stage(LoadStage::Map);
                }
            }
            LoadStage::Map => {
                let server_revision = self
                    .net
                    .as_ref()
                    .map(|net| net.welcome_world_revision())
                    .unwrap_or(0);
                let ready = self.join_world_received
                    || server_revision == 0
                    || self.load_stage_timer > LOAD_JOIN_MAP_TIMEOUT;
                if ready {
                    self.enter_playing();
                }
            }
            // No aparecen al unirse.
            LoadStage::Textures | LoadStage::Scripts => {}
        }
    }

    /// Salta de la pantalla de carga a la partida.
    fn enter_playing(&mut self) {
        self.reset_player();
        self.text_fields.blur();
        self.chat.close();
        self.app_state = AppState::Playing;
        self.menu_cooldown = 0.0;
        self.grab_cursor();
    }

    /// Vuelve a la búsqueda de servidores mostrando el motivo. Se usa cuando
    /// el servidor rechaza la conexión o no responde al Hello.
    fn abort_connection(&mut self, message: String) {
        self.net = None;
        self.net_players.clear();
        self.assigned_name = None;
        self.map_open = false;
        self.cinematic = false;
        self.cinematic_amount = 0.0;
        self.find_error = Some(message);
        self.app_state = AppState::Menu;
        self.menu_screen = MenuScreen::FindServer;
        self.menu_cooldown = 0.0;
        self.release_cursor();
    }

    /// Vuelve al mapa base. Se usa al desconectar y cuando el servidor
    /// reinicia su numeración; los bloques de mods de la sesión anterior no
    /// deben quedar pegados.
    fn reset_world(&mut self) {
        self.world = World::test_map();
        self.world_revision = 0;
        self.world_state = None;
        self.pending_world_changes.clear();
        self.world_gap_since = None;
        self.world_resync_requested_at = None;
        self.rebuild_world_mesh();
    }

    fn rebuild_world_mesh(&mut self) {
        if let (Some(gl_window), Some(renderer)) = (self.gl_window.as_ref(), self.renderer.as_mut())
            && let Err(err) = renderer.replace_world(&gl_window.gl, &self.world)
        {
            log::error!("no se pudo reconstruir el mundo: {err}");
        }
    }

    /// Pide el mundo completo, con un límite de una petición por segundo para
    /// que un hueco persistente no genere tráfico infinito.
    fn request_world_if_due(&mut self) {
        if self
            .world_resync_requested_at
            .is_some_and(|at| at.elapsed() < WORLD_RESYNC_COOLDOWN)
        {
            return;
        }
        if let Some(net) = &self.net {
            log::debug!(
                "hueco de mundo: pido resync con revisión local {}",
                self.world_revision
            );
            net.request_world(self.world_revision);
            self.world_resync_requested_at = Some(Instant::now());
        }
    }

    /// Aplica los `BlockChanged` contiguos de la cola. La revisión es
    /// idempotente: un paquete viejo o duplicado nunca duplica geometría.
    fn apply_pending_world_changes(&mut self) {
        let mut changed = false;
        loop {
            let next = self.world_revision.wrapping_add(1);
            let Some(index) = self
                .pending_world_changes
                .iter()
                .position(|(revision, ..)| *revision == next)
            else {
                break;
            };
            let (revision, min, max, material) = self.pending_world_changes.remove(index);
            let size = max - min;
            let valid = min.is_finite()
                && max.is_finite()
                && size.x > 0.0
                && size.y > 0.0
                && size.z > 0.0
                && size.max_element() <= 32.0
                && min.length_squared() < 512.0 * 512.0;
            let Some(material) = Material::from_name(&material) else {
                log::warn!("bloque de mod con material desconocido; pido resync");
                self.pending_world_changes.clear();
                self.request_world_if_due();
                break;
            };
            if !valid {
                log::warn!("bloque de mod inválido; pido resync");
                self.pending_world_changes.clear();
                self.request_world_if_due();
                break;
            }
            let duplicate = self
                .world
                .blocks
                .iter()
                .any(|b| b.min == min && b.max == max && b.material == material);
            if !duplicate {
                self.world.blocks.push(Block::new(min, max, material));
            }
            self.world_revision = revision;
            self.world_gap_since = None;
            changed = true;
        }
        if changed {
            self.rebuild_world_mesh();
        }
        // Si sigue habiendo cambios adelantados, el hueco no se ha cerrado:
        // pedir el mundo completo sin esperar al siguiente snapshot.
        if !self.pending_world_changes.is_empty() {
            self.world_gap_since.get_or_insert_with(Instant::now);
            self.request_world_if_due();
        }
    }

    /// Incorpora un fragmento de `WorldState`. Solo sustituye el mundo cuando
    /// han llegado todos los fragmentos de la misma revisión.
    fn apply_world_state_chunk(&mut self, chunk: WorldStateChunk) {
        if !chunk.has_valid_shape() {
            log::warn!(
                "WorldState inválido: fragmento {}/{}",
                chunk.part + 1,
                chunk.parts
            );
            return;
        }
        // Una revisión vieja no toca el mundo. La igualdad sí se acepta: el
        // cliente pide resync precisamente cuando su geometría local ya no es
        // de fiar, y reaplicar la misma revisión es idempotente.
        if chunk.revision != self.world_revision && !is_newer(chunk.revision, self.world_revision) {
            return;
        }
        if self
            .world_state
            .as_ref()
            .is_none_or(|state| state.revision != chunk.revision)
        {
            let mut accumulator = WorldStateAccumulator::default();
            accumulator.reset(chunk.revision, chunk.parts);
            self.world_state = Some(accumulator);
        }
        let complete = self
            .world_state
            .as_mut()
            .is_some_and(|state| state.push(chunk));
        if !complete {
            return;
        }
        let Some(state) = self.world_state.take() else {
            return;
        };
        if state.received != state.parts as usize {
            return;
        }
        let Some(floor) = state.floor else {
            log::warn!("WorldState completo sin suelo; se descarta");
            self.request_world_if_due();
            return;
        };
        if !floor.is_valid()
            || state.holes.len() > 256
            || state.blocks.len() > 4096
            || state.parts > WORLD_STATE_MAX_PARTS
        {
            log::warn!("WorldState fuera de límites; se descarta");
            self.request_world_if_due();
            return;
        }
        let mut holes = Vec::with_capacity(state.holes.len());
        for hole in state.holes {
            let Some(hole) = hole.to_hole() else {
                log::warn!("WorldState con hueco inválido; se descarta");
                self.request_world_if_due();
                return;
            };
            holes.push(hole);
        }
        let mut blocks = Vec::with_capacity(state.blocks.len());
        for block in state.blocks {
            let Some(block) = block.to_block() else {
                log::warn!("WorldState con bloque inválido; se descarta");
                self.request_world_if_due();
                return;
            };
            blocks.push(block);
        }

        self.world = World {
            floor: Floor {
                min: floor.min,
                max: floor.max,
                holes,
            },
            blocks,
        };
        self.world_revision = state.revision;
        self.pending_world_changes
            .retain(|(revision, ..)| is_newer(*revision, self.world_revision));
        self.world_gap_since = None;
        self.rebuild_world_mesh();
        // Durante la unión esto es lo que espera la etapa «Cargando mapa…».
        self.join_world_received = true;
        log::info!(
            "mundo resincronizado: revisión {}, {} bloques, {} huecos",
            state.revision,
            self.world.blocks.len(),
            self.world.floor.holes.len()
        );
        // Puede haber cambios posteriores ya en cola.
        self.apply_pending_world_changes();
    }

    /// Detecta un Welcome nuevo (primera conexión, reconexión o servidor
    /// reiniciado) y limpia el estado que pertenece a la sesión anterior. Se
    /// llama antes de procesar eventos para que un `WorldState` de la sesión
    /// nueva se aplique sobre el mapa base y no sobre los mods viejos.
    fn sync_net_session(&mut self) {
        let (my_id, generation, welcome_name) = match &self.net {
            Some(net) => (net.id(), net.generation(), net.welcome_name()),
            None => {
                self.net_players.clear();
                self.remote_players.clear();
                self.remote_poses.clear();
                self.remote_ragdolls.clear();
                self.net_aligned = false;
                self.net_generation = 0;
                self.assigned_name = None;
                self.net_needs_realign = false;
                return;
            }
        };
        if my_id.is_none() {
            return;
        }
        if generation != self.net_generation {
            // Primera conexión, reconexión o servidor reiniciado: la posición
            // local anterior ya no es válida, aunque el id coincida.
            self.net_generation = generation;
            self.net_aligned = false;
            self.remote_poses.clear();
            self.remote_ragdolls.clear();
            // El mapa base y los bloques de mods pertenecen a la sesión
            // anterior. El servidor nuevo reenvía su `WorldState` si hace
            // falta; hasta entonces no se arrastra geometría vieja.
            self.reset_world();
            // Y la etapa «Cargando mapa…» vuelve a esperar ese mundo nuevo.
            self.join_world_received = false;
            if let Some(name) = welcome_name
                && self.assigned_name.as_deref() != Some(name.as_str())
            {
                // El aviso visible llega con PlayerJoined; aquí solo se
                // guarda el nombre autoritativo para TAB y el HUD.
                log::info!("nombre asignado por el servidor: {name}");
                self.assigned_name = Some(name);
            }
        }
    }

    /// Consume el último snapshot: alinea el spawn local una vez y actualiza
    /// la lista de jugadores remotos. Los snapshots son estado, así que solo
    /// interesa el más reciente.
    fn sync_net(&mut self) {
        let Some(net) = &self.net else {
            return;
        };
        let (snapshot, my_id) = (net.latest_snapshot(), net.id());
        let Some(my_id) = my_id else {
            return;
        };
        let Some(snapshot) = snapshot else {
            return;
        };

        // Revisión del mundo: un snapshot nunca adelanta la revisión local.
        // Si el servidor va por delante, se espera el BlockChanged contiguo;
        // un salto mayor o 250 ms sin recibirlo piden un WorldState completo.
        if is_newer(snapshot.world_revision, self.world_revision) {
            self.world_gap_since.get_or_insert_with(Instant::now);
            let jump = snapshot.world_revision.wrapping_sub(self.world_revision);
            if jump > 1
                || self
                    .world_gap_since
                    .is_some_and(|at| at.elapsed() >= WORLD_CHANGE_GRACE)
            {
                self.request_world_if_due();
            }
        } else if snapshot.world_revision == self.world_revision {
            self.world_gap_since = None;
        }

        if let Some(me) = snapshot.players.iter().find(|p| p.id == my_id) {
            let server_dead = me.health <= 0.0;
            if server_dead {
                // La muerte es autoritativa. Si el cliente ya está muerto no
                // se reinicia el temporizador; si aún no lo está, entra en el
                // estado de muerte (salvo el breve margen tras revivir, para
                // descartar snapshots antiguos con health=0).
                if !self.dead && self.net_health_grace <= 0.0 {
                    // El servidor es la autoridad: el ragdoll nace en la
                    // posición y altura de ojos confirmadas en el snapshot.
                    self.player.position = me.pos;
                    self.player.velocity = me.vel;
                    self.player.eye_height = me.eye_height;
                    let info = me.death.unwrap_or(DeathInfo {
                        zone: HitZone::Torso,
                        impulse: Vec3::new(0.0, -1.5, 0.0),
                    });
                    self.die_with(info);
                }
                if self.dead {
                    self.player.health = 0.0;
                    // Si el ragdoll no pudo arrancar con el primer snapshot,
                    // se recupera en cuanto llegue la información de muerte.
                    if self.local_ragdoll.is_none()
                        && let Some(info) = me.death
                    {
                        self.local_death = Some((self.player.position, info));
                        self.local_ragdoll = Some(Ragdoll::from_death(
                            self.player.position,
                            self.body_yaw,
                            self.player.eye_height,
                            info,
                        ));
                    }
                }
            } else {
                if self.dead {
                    // El servidor ya nos ha devuelto vivo en su spawn. No se
                    // usa world.spawn() local: la posición es la del snapshot.
                    self.revive_from_server(me.pos);
                    log::info!("respawn confirmado por el servidor: {:?}", me.pos);
                }
                if !self.net_aligned || self.net_needs_realign {
                    self.player.position = me.pos;
                    self.player.velocity = me.vel;
                    self.camera.position = self.player.eye_position();
                    self.net_aligned = true;
                    self.net_needs_realign = false;
                    log::info!("cliente alineado con el spawn del servidor: {:?}", me.pos);
                }
                // La vida es autoritativa: el daño de melee/granadas del
                // servidor debe reflejarse aunque la posición se prediga.
                if self.net_health_grace <= 0.0 {
                    self.player.health = me.health;
                }
                // El retroceso local se predice al recibir `MeleeHit`. El
                // snapshot solo lo sube, nunca lo cancela con un paquete
                // anterior al golpe. El empuje entre jugadores sí es 100 %
                // autoritativo y se acepta tal cual.
                if me.knockback.length_squared() > self.player.knockback.length_squared() {
                    self.player.knockback = me.knockback;
                }
                self.player.push_vel = me.push_vel;
                // Reconciliación ligera: el cliente predice para responder al
                // instante, pero si el servidor y la predicción divergen mucho
                // (pared, caída, golpe recibido) se acepta su posición.
                if self.net_aligned && !self.dead {
                    let err = me.pos - self.player.position;
                    let horizontal = Vec3::new(err.x, 0.0, err.z).length();
                    if horizontal > 1.25 || err.y.abs() > 0.75 {
                        log::debug!(
                            "reconciliación: error=({horizontal:.2}, {:.2})",
                            err.y.abs()
                        );
                        self.player.position = me.pos;
                        self.player.velocity = me.vel;
                        self.camera.position = self.player.eye_position();
                    }
                }
            }
        }

        // Se conserva la lista completa para TAB (incluye nombre, ping, bajas,
        // equipo del jugador local); los remotos se filtran para el render.
        self.net_players = snapshot.players.clone();
        self.remote_players = snapshot
            .players
            .into_iter()
            .filter(|p| p.id != my_id)
            .collect();

        // La pose de cada remoto se crea aquí y se suaviza en un solo sitio
        // (`smooth_remotes`) para no encadenar dos interpolaciones.
        for p in &self.remote_players {
            if self.remote_poses.contains_key(&p.id) {
                continue;
            }
            let speed = Vec3::new(p.vel.x, 0.0, p.vel.z).length();
            let (move_forward, move_side) = movement_axes(p.move_dir, p.yaw);
            self.remote_poses.insert(
                p.id,
                RemotePose {
                    pos: p.pos,
                    yaw: p.yaw,
                    body_yaw: body_target_yaw(p.yaw, Vec3::new(p.vel.x, 0.0, p.vel.z), speed),
                    walk_phase: 0.0,
                    walk_amount: remote_walk_target(p),
                    move_forward,
                    move_side,
                    crouch: if p.movement.sneaking() { 1.0 } else { 0.0 },
                    slide: if p.movement.sliding() { 1.0 } else { 0.0 },
                    death: if p.health <= 0.0 { 1.0 } else { 0.0 },
                },
            );
        }
    }

    /// Procesa una sola vez por frame los eventos que el hilo de red conservó
    /// (impactos, granadas). Las granadas online nacen y explotan por orden del
    /// servidor; en local las simula el propio cliente y aquí no llega nada.
    /// El daño nunca se aplica en este punto: viene autorizado en el snapshot.
    fn handle_net_events(&mut self) {
        let events = match &self.net {
            Some(net) => net.drain_events(),
            None => return,
        };
        let my_id = self.net.as_ref().and_then(|n| n.id());
        let mut server_down = false;
        for ev in events {
            match ev {
                ServerMsg::Chat { line } => {
                    self.chat.push(line);
                }
                ServerMsg::ScriptLog { log } => {
                    // Los errores de scripts Lua van en rojo al chat, que es
                    // donde se leen los mensajes de sistema.
                    self.chat.push(log.to_chat());
                }
                ServerMsg::ServerShutdown { restart } => {
                    if restart {
                        self.chat.system(
                            "El servidor se está reiniciando; se reconectará automáticamente.",
                        );
                    } else {
                        self.chat.system("El servidor se ha apagado.");
                        server_down = true;
                    }
                }
                ServerMsg::GrenadeSpawn { id, origin, dir } => {
                    if !self.grenades.iter().any(|g| g.id == id) {
                        self.grenades.push(Grenade::new(id, origin, dir));
                    }
                }
                ServerMsg::GrenadeExplode { id, pos } => {
                    // La explosión es idempotente por id: una repetición no
                    // debe encender dos veces el flash.
                    let first = if let Some(g) = self.grenades.iter_mut().find(|g| g.id == id) {
                        let first = !g.exploded;
                        g.pos = pos;
                        g.exploded = true;
                        g.flash = g.flash.max(0.5);
                        first
                    } else {
                        // Si se perdió el spawn por UDP, al menos se ve la
                        // explosión; sin esto la granada remota sería invisible.
                        self.grenades.push(Grenade {
                            id,
                            pos,
                            vel: Vec3::ZERO,
                            rot: glam::Quat::IDENTITY,
                            ang_vel: Vec3::ZERO,
                            fuse: 0.0,
                            exploded: true,
                            flash: 0.5,
                        });
                        true
                    };
                    if first {
                        self.explosion_flash = 1.0;
                        self.shake_timer = 0.5;
                        self.camera_shake = 0.5;
                        let include_local = self.dead && !self.local_death_matches_explosion(pos);
                        self.apply_explosion_impulse(pos, include_local);
                    }
                }
                ServerMsg::BlockChanged {
                    revision,
                    min,
                    max,
                    material,
                } => {
                    // Un paquete viejo o duplicado no puede hacer retroceder
                    // la revisión. Los adelantados esperan en una cola corta.
                    if !is_newer(revision, self.world_revision) {
                        continue;
                    }
                    if self.pending_world_changes.len() >= WORLD_CHANGE_QUEUE {
                        self.pending_world_changes.remove(0);
                    }
                    self.pending_world_changes
                        .push((revision, min, max, material));
                    self.apply_pending_world_changes();
                }
                ServerMsg::WorldState(chunk) => {
                    self.apply_world_state_chunk(chunk);
                }
                ServerMsg::Teleport { id, pos } => {
                    if Some(id) == my_id && !self.dead {
                        self.player.position = pos;
                        self.player.velocity = Vec3::ZERO;
                        self.camera.position = self.player.eye_position();
                        self.net_aligned = true;
                        self.net_needs_realign = false;
                        log::info!("teletransporte autoritativo a {pos:?}");
                    }
                }
                ServerMsg::PlayerJoined { id, name, team } => {
                    if Some(id) == my_id {
                        log::info!("conectado como {name}");
                    } else {
                        // Entradas y salidas son mensajes de sistema: van al
                        // chat, no a la esquina de los FPS (eso es de
                        // depuración). Sin etiqueta de equipo en FFA, donde
                        // «(FFA)» no aportaba nada.
                        let team = match team {
                            Team::None => String::new(),
                            other => format!(" ({})", other.label()),
                        };
                        self.chat.system(format!("{name} se ha conectado{team}"));
                    }
                }
                ServerMsg::PlayerLeft { id, name } => {
                    if Some(id) != my_id {
                        self.chat.system(format!("{name} se ha desconectado"));
                    }
                }
                ServerMsg::MeleeSwing { attacker } => {
                    if Some(attacker) != my_id {
                        self.remote_melee.insert(attacker, 1.0);
                    }
                }
                ServerMsg::MeleeHit {
                    attacker,
                    target,
                    dmg,
                    zone,
                    knockback,
                } => {
                    if Some(attacker) == my_id {
                        // Pequeño golpe de cámara al acertar; el daño real
                        // llega en el siguiente snapshot.
                        self.camera_shake = self.camera_shake.max(0.12);
                        self.shake_timer = self.shake_timer.max(0.12);
                    }
                    if Some(target) == my_id {
                        // Golpe recibido: parpadeo del HUD, sacudida y
                        // predicción local del retroceso. La posición sigue
                        // siendo del servidor; esto solo suaviza la respuesta.
                        self.melee_flash = 0.35;
                        self.shake_timer = self.shake_timer.max(0.25);
                        self.camera_shake = self.camera_shake.max(0.25);
                        if !self.dead {
                            self.player.apply_knockback(knockback);
                        }
                    }
                    log::debug!(
                        "melee: atacante={} objetivo={} daño={} zona={}",
                        attacker,
                        target,
                        dmg,
                        zone.label()
                    );
                }
                _ => {}
            }
        }
        if server_down {
            self.disconnect_to_menu();
        }
    }

    /// Suaviza las poses remotas entre snapshots y conserva la fase de caminar
    /// de cada jugador. No retrasa la simulación local ni la vida.
    fn smooth_remotes(&mut self, dt: f32) {
        if self.remote_players.is_empty() {
            self.remote_poses.clear();
            self.remote_ragdolls.clear();
            return;
        }
        let ids: Vec<u32> = self.remote_players.iter().map(|p| p.id).collect();
        self.remote_poses.retain(|id, _| ids.contains(id));

        let dt = dt.clamp(0.0, 0.1);
        let k = 1.0 - (-22.0 * dt).exp();
        let yaw_k = 1.0 - (-18.0 * dt).exp();
        let pose_k = (dt * 12.0).clamp(0.0, 1.0);
        let anim_k = 1.0 - (-10.0 * dt).exp();
        let body_k = 1.0 - (-12.0 * dt).exp();
        // La posición y la mirada salen del buffer interpolado a 30 Hz; el
        // resto de la pose conserva su suavizado para piernas y cuerpo.
        let interpolated = self.net.as_ref().and_then(|net| net.sample_snapshot());
        for p in &self.remote_players {
            let animated = interpolated
                .as_ref()
                .and_then(|sample| sample.players.iter().find(|player| player.id == p.id));
            let anim = animated.unwrap_or(p);
            let speed = Vec3::new(anim.vel.x, 0.0, anim.vel.z).length();
            let target_crouch = if anim.movement.sneaking() { 1.0 } else { 0.0 };
            let target_slide = if anim.movement.sliding() { 1.0 } else { 0.0 };
            let target_death = if p.health <= 0.0 { 1.0 } else { 0.0 };
            let target_walk = remote_walk_target(anim);
            let (target_forward, target_side) = movement_axes(anim.move_dir, anim.yaw);
            if let Some(pose) = self.remote_poses.get_mut(&p.id) {
                if animated.is_some() {
                    // `SnapshotBuffer` ya interpola y salta los teleports.
                    pose.pos = anim.pos;
                    pose.yaw = anim.yaw;
                } else if (p.pos - pose.pos).length() > 6.0 {
                    // Sin buffer (primer snapshot): no se interpola a través
                    // del mapa en un respawn/teleport.
                    pose.pos = p.pos;
                    pose.yaw = p.yaw;
                    pose.body_yaw = p.yaw;
                } else {
                    pose.pos += (p.pos - pose.pos) * k;
                    pose.yaw = wrap_yaw(pose.yaw + wrap_yaw(p.yaw - pose.yaw) * yaw_k);
                }
                pose.walk_amount += (target_walk - pose.walk_amount) * anim_k;
                pose.move_forward += (target_forward - pose.move_forward) * anim_k;
                pose.move_side += (target_side - pose.move_side) * anim_k;
                let body_target =
                    body_target_yaw(pose.yaw, Vec3::new(anim.vel.x, 0.0, anim.vel.z), speed);
                pose.body_yaw =
                    wrap_yaw(pose.body_yaw + wrap_yaw(body_target - pose.body_yaw) * body_k);
                pose.crouch += (target_crouch - pose.crouch) * pose_k;
                pose.slide += (target_slide - pose.slide) * pose_k;
                pose.death += (target_death - pose.death) * pose_k;
                if speed > 0.05 && anim.movement.on_ground() {
                    pose.walk_phase = (pose.walk_phase + speed * dt * 1.9) % std::f32::consts::TAU;
                }
            }
        }
    }

    /// ¿El ragdoll local nació con el impulso de esta misma explosión?
    ///
    /// El servidor crea el ragdoll con `DeathInfo { impulse: radial * fuerza +
    /// Y * 3 }` y manda `GrenadeExplode` por separado. Si el evento llega
    /// después del snapshot que ya arrancó el ragdoll, aplicar otra vez el
    /// impulso radial duplicaría el empujón de la misma granada.
    fn local_death_matches_explosion(&self, pos: Vec3) -> bool {
        let Some((feet, info)) = self.local_death else {
            return false;
        };
        self.dead && self.death_timer <= 0.5 && explosion_matches_death(feet, info, pos)
    }

    /// Empuja los ragdolls cercanos por la onda expansiva. `include_local`
    /// evita duplicar el impulso cuando la explosión acaba de crear el ragdoll
    /// local con su propio `DeathInfo`.
    fn apply_explosion_impulse(&mut self, pos: Vec3, include_local: bool) {
        let radius = Grenade::EXPLOSION_RADIUS;
        let strength = 7.0;
        if include_local && let Some(ragdoll) = &mut self.local_ragdoll {
            ragdoll.apply_radial_impulse(pos, radius, strength);
        }
        for ragdoll in self.remote_ragdolls.values_mut() {
            ragdoll.apply_radial_impulse(pos, radius, strength);
        }
    }

    /// Avanza el ragdoll local y los remotos. Los cuerpos muertos se quedan
    /// simulando mientras el servidor no confirme el respawn; al revivir se
    /// eliminan para que el modelo vuelva a su pose normal.
    fn update_ragdolls(&mut self, dt: f32) {
        if self.dead {
            if let Some(ragdoll) = &mut self.local_ragdoll {
                ragdoll.step(&self.world, dt);
            }
        } else {
            self.local_ragdoll = None;
            self.local_death = None;
        }

        let dead: Vec<(u32, Vec3, f32, f32, DeathInfo)> = self
            .remote_players
            .iter()
            .filter_map(|p| {
                if p.health > 0.0 {
                    return None;
                }
                let info = p.death?;
                let pose = self.remote_poses.get(&p.id).copied();
                let feet = pose.map(|pose| pose.pos).unwrap_or(p.pos);
                let yaw = pose.map(|pose| pose.yaw).unwrap_or(p.yaw);
                Some((p.id, feet, yaw, p.eye_height, info))
            })
            .collect();
        self.remote_ragdolls
            .retain(|id, _| dead.iter().any(|(dead_id, ..)| dead_id == id));
        for (id, feet, yaw, eye_height, info) in dead {
            let ragdoll = self
                .remote_ragdolls
                .entry(id)
                .or_insert_with(|| Ragdoll::from_death(feet, yaw, eye_height, info));
            ragdoll.step(&self.world, dt);
        }
    }

    fn connect_selected_find_server(&mut self) {
        if self.find_server_selected < self.find_servers.len() {
            let addr = self.find_servers[self.find_server_selected].addr;
            self.connect_addr(addr);
        } else {
            let direct = self
                .text_fields
                .get(TextFieldId::FindDirect)
                .text()
                .trim()
                .to_string();
            if let Ok(addr) = direct.parse::<std::net::SocketAddr>() {
                self.connect_addr(addr);
            }
        }
    }

    fn reset_player(&mut self) {
        let spawn = self.world.spawn();
        self.reset_player_at(spawn);
    }

    fn reset_player_at(&mut self, spawn: Vec3) {
        self.player = PlayerState::new(spawn);
        self.camera = Camera::new(self.player.eye_position(), 0.0, -4.0);
        self.camera.fov_y_deg = self.settings.fov;
        self.body_yaw = 0.0;
        self.walk_phase = 0.0;
        self.walk_amount = 0.0;
        self.move_forward = 0.0;
        self.move_side = 0.0;
        self.slide_amount = 0.0;
        self.sprint_latched = false;
        self.cam_y_smooth = None;
        self.dead = false;
        self.death_timer = 0.0;
        self.death_revive_allowed = false;
        self.death_countdown = 3.0;
        self.death_cam_dist = 0.0;
        self.respawn_requested = false;
        self.death_yaw = 0.0;
        self.death_pitch = 0.0;
        self.grenades.clear();
        self.local_ragdoll = None;
        self.local_death = None;
        self.melee_anim = 0.0;
        self.melee_cooldown = 0.0;
    }

    fn die(&mut self) {
        self.die_with(DeathInfo {
            zone: HitZone::Torso,
            impulse: Vec3::new(0.0, -1.5, 0.0),
        });
    }

    /// Muerte con la información autoritativa del servidor (o una estimación
    /// local si se juega sin red). Arranca el ragdoll una sola vez.
    fn die_with(&mut self, info: DeathInfo) {
        if self.dead {
            return;
        }
        self.dead = true;
        self.death_timer = 0.0;
        self.death_revive_allowed = false;
        self.death_countdown = 3.0;
        self.death_cam_dist = 0.0;
        self.respawn_requested = false;
        self.death_yaw = self.camera.yaw;
        self.death_pitch = self.camera.pitch.clamp(-60.0, 45.0);
        self.player.health = 0.0;
        self.melee_anim = 0.0;
        let feet = self.player.position;
        self.local_death = Some((feet, info));
        self.local_ragdoll = Some(Ragdoll::from_death(
            feet,
            self.body_yaw,
            self.player.eye_height,
            info,
        ));
    }

    /// Progreso del colapso visual (0 vivo, 1 en el suelo), con una curva que
    /// frena al final. No altera el estado de muerte ni el respawn.
    fn death_amount(&self) -> f32 {
        if !self.dead {
            return 0.0;
        }
        let t = (self.death_timer / DEATH_FALL_SECS).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Respawn offline: no hay servidor al que pedir permiso.
    fn revive_local(&mut self) {
        if !self.dead {
            return;
        }
        self.player.health = 100.0;
        self.reset_player();
    }

    /// Respawn confirmado por el servidor. La posición viene del snapshot, no
    /// de una suposición local: así morir en el pozo no devuelve al pozo.
    fn revive_from_server(&mut self, spawn: Vec3) {
        self.player.health = 100.0;
        self.reset_player_at(spawn);
        self.net_health_grace = 0.75;
        self.net_needs_realign = false;
        self.net_aligned = true;
    }

    fn request_respawn(&mut self) {
        if !self.dead || self.respawn_requested {
            return;
        }
        if let Some(net) = &self.net {
            net.send_respawn();
            self.respawn_requested = true;
        } else {
            self.revive_local();
        }
    }

    /// Punto del mundo que queda bajo el centro de la pantalla. Se lanza desde
    /// la cámara contra el escenario y las cajas de los jugadores visibles.
    /// En tercera persona la cámara está detrás del jugador, así que este punto
    /// es el que hay que usar para que la mira y el golpe coincidan.
    fn crosshair_point(&self, max_distance: f32) -> Vec3 {
        let origin = self.camera.position;
        let dir = self.camera.forward();
        let mut distance = max_distance.max(0.01);

        // Un impacto casi nulo significa que la cámara está dentro de una
        // pared; no sirve como punto de mira y se conserva la distancia
        // máxima (la dirección sigue siendo la de la cámara).
        if let Some(hit) = self.world.raycast(origin, dir, distance)
            && hit > 0.1
        {
            distance = hit;
        }
        for p in &self.remote_players {
            if p.health <= 0.0 {
                continue;
            }
            // Se usan las poses suavizadas: son las que el jugador ve.
            let (feet, yaw) = self
                .remote_poses
                .get(&p.id)
                .map(|pose| (pose.pos, pose.yaw))
                .unwrap_or((p.pos, p.yaw));
            if let Some(hit) = raycast_player(feet, yaw, p.eye_height, origin, dir, distance)
                && hit.distance > 0.01
            {
                distance = hit.distance;
            }
        }

        origin + dir * distance
    }

    /// Origen y dirección del rayo de puntería. En primera persona coincide
    /// con la cámara y en tercera nace en el ojo y pasa por el punto bajo la
    /// mira: así el melee y los disparos alcanzan lo que se ve en el centro.
    fn aim_ray(&self) -> (Vec3, Vec3) {
        let origin = self.player.eye_position();
        // La vista "cara" mira al jugador desde delante: se ataca hacia donde
        // él mira de verdad, no hacia la cámara.
        if self.view_mode.is_first_person() || self.view_mode.is_reverse() {
            return (origin, self.camera.forward());
        }
        let forward = self.camera.forward();
        let point = self.crosshair_point(AIM_MAX_DISTANCE);
        (origin, aim_direction(origin, point, forward))
    }

    fn do_melee(&mut self) {
        if self.dead || self.melee_cooldown > 0.0 {
            return;
        }
        let (origin, dir) = self.aim_ray();
        // El daño y el alcance son autoridad del servidor. El cliente solo
        // reproduce la animación; el servidor valida distancia, cooldown y
        // zona impactada. El cooldown local evita enviar ráfagas inútiles.
        self.melee_cooldown = MELEE_COOLDOWN_SECS;
        self.melee_anim = 1.0;
        self.melee_flash = 1.0;
        if let Some(net) = &self.net {
            net.send_melee(origin, dir);
        }
    }

    fn throw_grenade(&mut self) {
        let (origin, dir) = self.aim_ray();
        if let Some(net) = &self.net {
            // Online manda el servidor: la granada aparece cuando llega el
            // evento GrenadeSpawn y explota cuando lo dice su simulación.
            net.send_grenade(origin, dir);
        } else {
            let id = self.next_grenade_id;
            self.next_grenade_id += 1;
            self.grenades.push(Grenade::new(id, origin, dir));
        }
    }

    /// Sincroniza el ajuste de pantalla completa con la ventana. Se llama una
    /// vez por frame; si no cambió no hace nada.
    fn apply_fullscreen_setting(&mut self) {
        if self.settings.fullscreen == self.applied_fullscreen {
            return;
        }
        if let Some(gl_window) = &self.gl_window {
            match gl_window.set_fullscreen(self.settings.fullscreen) {
                Ok(()) => {
                    self.applied_fullscreen = self.settings.fullscreen;
                    log::info!(
                        "modo de pantalla: {}",
                        if self.settings.fullscreen {
                            "pantalla completa"
                        } else {
                            "ventana"
                        }
                    );
                }
                Err(err) => {
                    log::warn!("no se pudo aplicar el modo de pantalla: {err}");
                    // Revertir el ajuste para que no se reintente cada frame.
                    self.settings.fullscreen = self.applied_fullscreen;
                }
            }
        }
    }

    /// Sincroniza VSync con la superficie. Si el driver lo rechaza, el ajuste
    /// se revierte y se informa por log; no se reintenta cada frame.
    fn apply_vsync_setting(&mut self) {
        if self.settings.vsync == self.applied_vsync {
            return;
        }
        if let Some(gl_window) = &self.gl_window {
            match gl_window.set_vsync(self.settings.vsync) {
                Ok(()) => {
                    self.applied_vsync = self.settings.vsync;
                    log::info!(
                        "vsync: {}",
                        if self.settings.vsync {
                            "activado"
                        } else {
                            "desactivado"
                        }
                    );
                }
                Err(err) => {
                    log::warn!("no se pudo cambiar vsync: {err}");
                    self.settings.vsync = self.applied_vsync;
                }
            }
        }
    }

    /// Ejecuta el `mod.lua` activo una vez por frame. El estado es de solo
    /// lectura para el script; el cliente únicamente acepta estética, cámara y
    /// chat. Las acciones de mundo/teleport quedan reservadas al servidor.
    fn update_mod_pose(&mut self, frame_dt: f32, crouch: f32) {
        if self.mod_runtime.is_none() {
            self.mod_pose = ModPose::default();
            return;
        }
        let player_count = if self.net.is_some() {
            (self.net_players.len() as u32).max(1)
        } else {
            1
        };
        let state = ModState {
            time: self.anim_time as f64,
            dt: frame_dt,
            id: self.net.as_ref().and_then(|net| net.id()).unwrap_or(0),
            name: self.my_name(),
            position: self.player.position,
            velocity: self.player.velocity,
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
            health: self.player.health,
            on_ground: self.player.on_ground,
            walk: self.walk_amount,
            crouch,
            slide: self.slide_amount,
            player_count,
            blocks: Vec::new(),
        };
        let Some(runtime) = self.mod_runtime.as_mut() else {
            return;
        };

        let pose = match runtime.animate(&state) {
            Ok(pose) => pose.unwrap_or_default(),
            Err(error) => {
                log::error!("{error}");
                ModPose::default()
            }
        };
        let blink = match runtime.blink(&state) {
            Ok(blink) => blink.unwrap_or(0.0),
            Err(error) => {
                log::error!("{error}");
                0.0
            }
        };
        let logs = runtime.take_logs();
        let actions = runtime.take_actions();
        self.mod_pose = pose;
        self.mod_pose.blink = self.mod_pose.blink.max(blink).clamp(0.0, 1.0);

        for log in logs {
            match log.level {
                sf_common::script::ScriptLogLevel::Error => {
                    log::error!("[{}] {}", runtime.meta.name, log.message);
                }
                sf_common::script::ScriptLogLevel::Warn => {
                    log::warn!("[{}] {}", runtime.meta.name, log.message);
                }
                sf_common::script::ScriptLogLevel::Info => {
                    log::info!("[{}] {}", runtime.meta.name, log.message);
                }
            }
        }
        for action in actions {
            match action {
                ModAction::Chat(text) => {
                    if let Some(net) = &self.net {
                        net.send_chat(&text);
                    } else {
                        self.chat.push(ChatLine::system(format!("[mod] {text}")));
                    }
                }
                // El cliente no puede alterar el mundo ni teletransportarse.
                ModAction::SetBlock { .. } | ModAction::TeleportPlayer { .. } => {}
            }
        }
    }

    /// Mirada con las teclas de flechas mantenidas, reasignables en
    /// **Controles** (por defecto las flechas del teclado).
    ///
    /// Devuelve el delta en píxeles equivalentes de ratón para `dt` segundos,
    /// con el signo del ratón (derecha = positivo, arriba = negativo) y la
    /// misma velocidad que el stick derecho del mando. El guarda de la mirada
    /// en `render_frame` excluye chat, mapa, muerte y menús, donde las
    /// flechas siguen siendo navegación e historial del chat.
    fn key_look(&self, dt: f32) -> (f32, f32) {
        let keys = &self.settings.keys;
        let mut dx = 0.0;
        let mut dy = 0.0;
        if self.input.is_down(keys.look_left) {
            dx -= 1.0;
        }
        if self.input.is_down(keys.look_right) {
            dx += 1.0;
        }
        if self.input.is_down(keys.look_up) {
            dy -= 1.0;
        }
        if self.input.is_down(keys.look_down) {
            dy += 1.0;
        }
        (
            dx * LOOK_PIXELS_PER_SECOND * dt,
            dy * LOOK_PIXELS_PER_SECOND * dt,
        )
    }

    fn render_frame(&mut self) {
        self.poll_lan_scan();
        let (frame_dt, info) = self.pump_time();
        let frame_dt = (frame_dt as f32).min(0.1);
        self.anim_time += frame_dt;
        self.chat.tick(frame_dt);
        self.text_fields.tick(frame_dt);
        // Teclado en pantalla: MAYÚS/acentos se reinician en cuanto se oculta
        // y la geometría se calcula una vez por frame, antes de tomar los
        // préstamos del renderer, para apoyar el chat sobre él y dibujarlo
        // encima de todo.
        let keyboard_shown = self.keyboard_visible();
        if !keyboard_shown {
            self.kb = crate::keyboard::KeyboardState::default();
        }
        let keyboard = keyboard_shown.then(|| self.keyboard_layout());
        // Rich Presence de Discord: antes de los retornos tempranos, para que
        // el menú, la carga y la pausa también se publiquen.
        self.update_presence();
        self.settings_ui.tick(frame_dt);
        self.minimap_editor.tick(frame_dt);
        self.touch_editor.tick(frame_dt);
        self.gamepad.poll(frame_dt);
        if let Some((_, timer, _)) = &mut self.mods_toast {
            *timer -= frame_dt;
            if *timer <= 0.0 {
                self.mods_toast = None;
            }
        }
        self.music.apply(&self.settings);
        self.apply_fullscreen_setting();
        self.apply_vsync_setting();
        self.net_health_grace = (self.net_health_grace - frame_dt).max(0.0);

        // Modo cine: la mano baja/entra suavemente y el HUD se oculta cuando
        // la transición ya es visible.
        let cine_target = if self.cinematic { 1.0 } else { 0.0 };
        self.cinematic_amount +=
            (cine_target - self.cinematic_amount) * (frame_dt * 5.0).clamp(0.0, 1.0);
        if (cine_target - self.cinematic_amount).abs() < 0.005 {
            self.cinematic_amount = cine_target;
        }

        self.stats.update(frame_dt, info.tick);
        self.stats.ping_ms = self.net.as_ref().map(|n| n.ping_ms()).unwrap_or(0);
        self.stats.reconnect_attempt = self.net.as_ref().map(|n| n.attempts()).unwrap_or(0);
        self.stats.connection = if self.disconnecting_timer > 0.0 {
            ConnectionStatus::Disconnecting
        } else {
            match &self.net {
                Some(net) if net.id().is_some() => ConnectionStatus::Connected,
                Some(net) if net.was_connected() => ConnectionStatus::Reconnecting,
                Some(net) if net.elapsed() < std::time::Duration::from_secs(4) => {
                    ConnectionStatus::Connecting
                }
                Some(_) => ConnectionStatus::Lost,
                None if self.find_error.is_some() => ConnectionStatus::Error,
                None => ConnectionStatus::Offline,
            }
        };
        self.menu_cooldown = (self.menu_cooldown - frame_dt).max(0.0);
        self.system_timer -= frame_dt;
        if self.system_timer <= 0.0 {
            self.system_stats.refresh();
            self.system_timer = 1.0;
        }
        if self.disconnecting_timer > 0.0 {
            self.disconnecting_timer = (self.disconnecting_timer - frame_dt).max(0.0);
            if self.disconnecting_timer == 0.0 {
                self.finish_disconnect();
                return;
            }
        }

        if self.app_state == AppState::Loading {
            self.loading_timer += frame_dt;
            self.render_loading();
            let rejected = self.net.as_ref().and_then(|net| net.take_reject());
            if let Some(reason) = rejected {
                log::warn!("conexión rechazada: {reason}");
                self.abort_connection(reason);
            } else {
                if self.load_origin == LoadOrigin::Join {
                    // Con red, la partida no empieza hasta recibir el Welcome
                    // (o hasta agotar 4 s); antes se entraba a jugar a los
                    // 0.6 s y el jugador caía/movía antes de que el servidor
                    // lo conociera. Los eventos se procesan aquí porque el
                    // `WorldState` es la materia prima de la etapa
                    // «Cargando mapa…»; los snapshots siguen pospuestos al
                    // primer frame en partida, como hasta ahora.
                    self.sync_net_session();
                    self.handle_net_events();
                    let connected = self.net.as_ref().is_some_and(|net| net.id().is_some());
                    if self.net.is_some() && !connected && self.loading_timer > 4.0 {
                        log::warn!("sin Welcome tras 4 s; se vuelve a la búsqueda");
                        self.abort_connection(
                            "Sin respuesta del servidor (4 s). Comprueba la IP y el firewall."
                                .to_string(),
                        );
                    }
                }
                // Tras un rechazo o un aborto la app ya no está cargando.
                if self.app_state == AppState::Loading {
                    self.tick_loading(frame_dt);
                }
            }
            if let Some(gl_window) = &self.gl_window {
                let _ = gl_window.swap_buffers();
            }
            self.input.take_mouse_delta();
            return;
        }

        if self.app_state == AppState::Menu {
            self.menu_cooldown = (self.menu_cooldown - frame_dt).max(0.0);
            self.menu_time += frame_dt;
            // La vista previa también es un `PlayerView`: el mod activo debe
            // animarla (respiración, parpadeo) aunque no se esté jugando.
            self.update_mod_pose(frame_dt, 0.0);
            self.render_menu();
            if let Some(gl_window) = &self.gl_window {
                let _ = gl_window.swap_buffers();
            }
            self.input.take_mouse_delta();
            return;
        }

        self.voice.apply(&self.settings, &self.voice_devices);

        // Audio posicional: el oído sigue a la cámara y cada jugador remoto
        // actualiza su posición para atenuar/pantear su voz.
        self.voice
            .set_listener(self.player.eye_position(), self.camera.yaw);
        let remote_ids: Vec<u32> = self.remote_players.iter().map(|p| p.id).collect();
        // La voz usa la pose renderizada (interpolada), no la posición del
        // último snapshot, para no adelantarse al modelo.
        let speakers: Vec<(u32, Vec3, bool)> = self
            .remote_players
            .iter()
            .map(|p| {
                let pos = self
                    .remote_poses
                    .get(&p.id)
                    .map(|pose| pose.pos)
                    .unwrap_or(p.pos);
                (p.id, pos, p.health > 0.0)
            })
            .collect();
        for (id, pos, alive) in speakers {
            self.voice.update_speaker(id, pos, alive);
        }
        self.voice.retain_speakers(&remote_ids);
        if let Some(net) = &self.net {
            for (from, seq, data) in net.drain_voice() {
                self.voice.push_frame(from, seq, &data);
            }
            let ptt = self.app_state == AppState::Playing
                && !self.chat.open
                && !self.map_open
                && (self.input.is_down(self.settings.keys.push_to_talk)
                    || self.touch.is_held(TouchButton::Talk));
            for (seq, data) in self.voice.poll_frames(ptt, 3) {
                net.send_voice(seq, &data);
            }
        }

        // La mirada con el dedo se aplica una vez por frame, antes de mandar
        // la intención al servidor. Si no toca (o no corresponde: muerte,
        // mapa, chat) el delta se descarta en vez de acumularse. El stick
        // derecho del mando y las teclas de flechas del teclado entran por el
        // mismo camino, ya convertidos en píxeles equivalentes de ratón.
        let (touch_dx, touch_dy) = self.touch.take_look_delta();
        let (pad_dx, pad_dy) = self.gamepad.take_look_delta();
        let (key_dx, key_dy) = self.key_look(frame_dt);
        let (look_dx, look_dy) = (touch_dx + pad_dx + key_dx, touch_dy + pad_dy + key_dy);
        if (look_dx != 0.0 || look_dy != 0.0)
            && self.app_state == AppState::Playing
            && !self.dead
            && !self.map_open
            && !self.chat.open
        {
            self.camera.look_delta(
                look_dx,
                look_dy,
                self.settings.mouse_sensitivity * LOOK_SENS_MUL,
            );
        }

        // Bordes de pulsación del mando: mismas acciones que los botones
        // táctiles (golpe, granada, pausa, mapa, vista, panel).
        for button in self.gamepad.take_pressed() {
            self.touch_action(button);
        }

        // Física autoritativa en pasos fijos. El render usa el último estado
        // simulado; la interpolación con `alpha` llegará con la red (Paso 5).
        let input = self.build_input();
        // Enviar la intención de movimiento y consumir el último snapshot. En
        // pausa o muerte se manda una intención neutra: el servidor sigue
        // simulando y, si no, el jugador continuaría andando con la última
        // entrada recibida mientras el cliente está quieto.
        // Un input por tick de simulación, no por frame de render: en un
        // monitor de 144 Hz se repetiría la misma intención sin necesidad.
        if info.steps > 0
            && let Some(net) = &self.net
        {
            let cmd = if self.app_state == AppState::Playing && !self.dead {
                input
            } else {
                InputCommand {
                    yaw: self.camera.yaw,
                    pitch: self.camera.pitch,
                    ..Default::default()
                }
            };
            net.send_input(&cmd);
        }
        // La generación se detecta antes de aplicar eventos de red: si el
        // servidor reinició, el mundo base se limpia y los `WorldState` que
        // vienen en la misma tanda se aplican sobre el mapa vacío. Los
        // eventos van antes que el snapshot para que un `BlockChanged` ya
        // recibido cierre el hueco antes de pedir una resync completa.
        self.sync_net_session();
        self.handle_net_events();
        self.sync_net();
        self.smooth_remotes(frame_dt);
        if self.app_state == AppState::Playing {
            self.update_ragdolls(frame_dt);
        }
        if !self.dead {
            if input.sneak != self.dbg_sneak {
                self.dbg_sneak = input.sneak;
                log::debug!(
                    "sneak={} speed={:.2} on_ground={} sliding={} slide_timer={:.2}",
                    input.sneak,
                    self.player.horizontal_speed(),
                    self.player.on_ground,
                    self.player.sliding,
                    self.player.slide_timer
                );
            }
            if self.player.sliding != self.dbg_slide {
                self.dbg_slide = self.player.sliding;
                log::debug!(
                    "sliding={} speed={:.2} timer={:.2}",
                    self.player.sliding,
                    self.player.horizontal_speed(),
                    self.player.slide_timer
                );
            }
        }
        if self.app_state == AppState::Playing {
            if self.net.is_none() && !self.dead && self.player.health <= 0.0 {
                self.die();
            }
            if self.dead {
                self.death_timer += frame_dt;
                // El aviso dura 3 s en total. A partir de 0,5 s se puede pedir
                // el respawn; a los 3 s se pide automáticamente. En online la
                // vida solo cambia cuando el servidor confirma el respawn.
                self.death_revive_allowed = self.death_timer >= 0.5;
                self.death_countdown = (3.0 - self.death_timer).clamp(0.0, 3.0);
                if self.death_timer >= 3.0 {
                    self.request_respawn();
                }
                if self.respawn_requested && self.death_timer > 5.0 {
                    // Si el datagrama se perdió, permitir reintentar.
                    self.respawn_requested = false;
                }
            } else {
                for _ in 0..info.steps {
                    let events = self.player.step(&self.world, &input, TICK_DT);
                    let fall = sf_common::tuning::fall_damage(events.fall_distance);
                    if self.net.is_none() {
                        if fall > 0.0 {
                            self.player.health = (self.player.health - fall).max(0.0);
                            self.camera_shake = self.camera_shake.max(0.25);
                            self.shake_timer = self.shake_timer.max(0.25);
                        }
                        if events.fell_out {
                            self.die();
                            break;
                        }
                        if self.player.health <= 0.0 {
                            self.die();
                            break;
                        }
                    } else if fall > 0.0 {
                        // Solo feedback visual: el daño lo aplica el servidor.
                        self.camera_shake = self.camera_shake.max(0.2);
                        self.shake_timer = self.shake_timer.max(0.2);
                    }
                }
            }
        }

        // Animación: la fase avanza con la distancia recorrida, la amplitud se
        // suaviza para que el ciclo no salte al frenar o despegar.

        if self.app_state == AppState::Playing {
            let mut explosions = Vec::new();
            for g in &mut self.grenades {
                if g.step(&self.world, frame_dt) {
                    explosions.push(g.pos);
                }
            }
            for pos in explosions {
                let was_dead = self.dead;
                self.explosion_flash = 1.0;
                self.shake_timer = 0.5;
                self.camera_shake = 0.5;
                // Online la vida es del servidor: el daño ya vendrá en el
                // snapshot. Aplicarlo también aquí lo duplicaría.
                if self.net.is_none() && !self.dead {
                    // Mismo centro y distancia que usa el servidor: el daño
                    // offline debe coincidir con el online.
                    let center = self.player.position + Vec3::Y * 0.9;
                    let dist = (center - pos).length();
                    if dist <= Grenade::EXPLOSION_RADIUS {
                        let dmg = 60.0 * (1.0 - dist / Grenade::EXPLOSION_RADIUS);
                        self.player.health = (self.player.health - dmg).max(0.0);
                        if self.player.health <= 0.0 {
                            // La zona y el impulso se calculan igual que en el
                            // servidor para que el ragdoll local arranque del
                            // punto de la explosión.
                            let (zone, _) = closest_zone(
                                self.player.position,
                                self.body_yaw,
                                self.player.eye_height,
                                pos,
                            );
                            let radial = (center - pos).normalize_or_zero();
                            let strength = 6.0 + 8.0 * (1.0 - dist / Grenade::EXPLOSION_RADIUS);
                            self.die_with(DeathInfo {
                                zone,
                                impulse: radial * strength + Vec3::Y * 3.0,
                            });
                        }
                    }
                }
                // El impulso es puramente visual y puede aplicarse en la
                // explosión predicha: si el evento del servidor llega después,
                // `first` ya será falso y no se duplica. Si el servidor se
                // adelanta, su evento aplica el impulso y la granada local deja
                // de simularse en el mismo tick.
                self.apply_explosion_impulse(pos, was_dead);
            }
            self.grenades.retain(|g| !(g.exploded && g.flash <= 0.0));
        }
        self.melee_flash = (self.melee_flash - frame_dt * 3.2).max(0.0);
        self.melee_cooldown = (self.melee_cooldown - frame_dt).max(0.0);
        self.melee_anim = (self.melee_anim - frame_dt / 0.40).max(0.0);
        for timer in self.remote_melee.values_mut() {
            *timer = (*timer - frame_dt / 0.40).max(0.0);
        }
        self.remote_melee.retain(|_, timer| *timer > 0.0);
        self.explosion_flash = (self.explosion_flash - frame_dt * 2.0).max(0.0);

        let speed = self.player.horizontal_speed();
        let target_amount = if self.player.on_ground {
            (speed / WALK_SPEED).clamp(0.0, 1.35)
        } else {
            0.0
        };
        self.walk_amount += (target_amount - self.walk_amount) * (frame_dt * 10.0).clamp(0.0, 1.0);
        if self.app_state == AppState::Playing && speed > 0.05 {
            // Fase más lenta que antes: con 3.4 el ciclo parecía vibrar. El
            // balanceo gana amplitud y pierde frecuencia.
            self.walk_phase = (self.walk_phase + speed * frame_dt * 1.9) % std::f32::consts::TAU;
        }
        // Dirección relativa a la mirada para el balanceo de piernas y brazos.
        // Se suaviza para que el cambio de adelante a atrás no invierta la pose
        // de golpe.
        let wish = input.wish_dir();
        let cam_forward = look_dir(self.camera.yaw, 0.0);
        let cam_right = cam_forward.cross(Vec3::Y);
        let target_forward = wish.dot(cam_forward).clamp(-1.0, 1.0);
        let target_side = wish.dot(cam_right).clamp(-1.0, 1.0);
        let move_k = 1.0 - (-12.0 * frame_dt).exp();
        self.move_forward += (target_forward - self.move_forward) * move_k;
        self.move_side += (target_side - self.move_side) * move_k;
        let sprinting = speed > WALK_SPEED * 1.08 && self.player.on_ground && !self.player.sneaking;
        let target_fov = self.settings.fov + if sprinting { 5.0 } else { 0.0 };
        self.camera.fov_y_deg +=
            (target_fov - self.camera.fov_y_deg) * (frame_dt * 8.0).clamp(0.0, 1.0);
        let crouch = ((PLAYER_EYE_HEIGHT - self.player.eye_height)
            / (PLAYER_EYE_HEIGHT - PLAYER_SNEAK_EYE_HEIGHT))
            .clamp(0.0, 1.0);

        // Los hooks del mod ven el estado ya suavizado (paso, agachado,
        // deslizamiento y cámara) y devuelven la pose de este frame.
        self.update_mod_pose(frame_dt, crouch);

        // El cuerpo se desvía hacia la dirección real del movimiento: andando
        // de lado gira hacia ese lado y la cabeza (que sigue a la cámara)
        // compensa. Quieto vuelve a mirar hacia donde mira la cámara.
        let horizontal = Vec3::new(self.player.velocity.x, 0.0, self.player.velocity.z);
        let speed_now = horizontal.length();
        let body_target = body_target_yaw(self.camera.yaw, horizontal, speed_now);
        let turn = wrap_yaw(body_target - self.body_yaw);
        self.body_yaw = wrap_yaw(self.body_yaw + turn * (frame_dt * 12.0).clamp(0.0, 1.0));

        // Pose del deslizamiento suavizada: no salta al empezar ni al acabar.
        let slide_target = if self.player.sliding { 1.0 } else { 0.0 };
        self.slide_amount += (slide_target - self.slide_amount) * (frame_dt * 14.0).clamp(0.0, 1.0);

        // Cámara: en los ojos (con bobbing) o detrás del modelo (F5).
        let eye = self.player.eye_position();
        let death = self.death_amount();
        if self.dead {
            // Colapso: la cámara baja hasta el suelo y se ladea. La dirección
            // de mirada queda fijada al morir; el horizonte se inclina con
            // `roll`, no girando la vista.
            let fall = death;
            let flat = look_dir(self.death_yaw, 0.0);
            let right = Vec3::new(-flat.z, 0.0, flat.x);
            if self.view_mode.is_first_person() {
                let ground = self.player.position.y + 0.22;
                let mut pos = eye + right * (0.34 * fall) + flat * (0.16 * fall);
                pos.y = eye.y + (ground - eye.y) * fall;
                self.camera.position = pos;
                self.camera.yaw = self.death_yaw;
                self.camera.pitch = (self.death_pitch - 9.0 * fall).clamp(-85.0, 85.0);
                self.camera.roll = 72.0 * fall;
            } else {
                // En tercera persona la cámara se retira, baja y acompaña la
                // caída del modelo con un ladeo más suave.
                self.death_cam_dist +=
                    (3.4 - self.death_cam_dist) * (frame_dt * 3.0).clamp(0.0, 1.0);
                let dir = look_dir(self.death_yaw, self.death_pitch);
                let mut pos = eye - dir * self.death_cam_dist;
                pos += right * (0.7 * fall);
                pos.y = (pos.y - 0.9 * fall).max(self.player.position.y + 0.35);
                self.camera.position = pos;
                self.camera.yaw = self.death_yaw;
                let target = self.player.position + Vec3::Y * (1.0 - 0.55 * fall);
                let to_body = target - pos;
                let horiz = (to_body.x * to_body.x + to_body.z * to_body.z)
                    .sqrt()
                    .max(1e-3);
                self.camera.pitch = to_body.y.atan2(horiz).to_degrees();
                self.camera.roll = 12.0 * fall;
            }
        } else {
            self.camera.roll = 0.0;
            match self.view_mode {
                ViewMode::FirstPerson => {
                    let smooth_y = match self.cam_y_smooth {
                        Some(v) => v + (eye.y - v) * (frame_dt * 14.0).clamp(0.0, 1.0),
                        None => eye.y,
                    };
                    self.cam_y_smooth = Some(smooth_y);
                    let eye_smooth = Vec3::new(eye.x, smooth_y, eye.z);
                    let right = camera_right(self.camera.yaw);
                    let bob = right * (self.walk_phase.sin() * 0.035 * self.walk_amount)
                        + Vec3::Y
                            * (-(self.walk_phase * 2.0).sin().abs() * 0.05 * self.walk_amount);
                    // Respiración en reposo: `sin(tiempo * v) * r`, se apaga al
                    // caminar para no competir con el balanceo.
                    let idle = (1.0 - self.walk_amount.clamp(0.0, 1.0)).max(0.0);
                    let breathe = (self.anim_time * 1.7).sin() * 0.012 * idle;
                    self.camera.position =
                        eye_smooth + bob + Vec3::Y * breathe - Vec3::Y * (0.1 * self.slide_amount);
                }
                mode => {
                    self.camera.position =
                        third_person_camera(mode, eye, self.camera.yaw, self.camera.pitch);
                }
            }
        }

        // Vibración de explosión: los campos ya existían pero nunca se usaban.
        if self.shake_timer > 0.0 {
            self.shake_timer = (self.shake_timer - frame_dt).max(0.0);
            let falloff = (self.shake_timer / 0.5).clamp(0.0, 1.0);
            let amp = self.camera_shake * falloff * 0.06;
            let t = self.stats.ticks as f32;
            self.camera.position +=
                Vec3::new(t.sin() * amp, (t * 1.7).cos() * amp, (t * 2.3).sin() * amp);
            if self.shake_timer <= 0.0 {
                self.camera_shake = 0.0;
            }
        }

        self.camera.fov_y_deg = self.settings.fov + SLIDE_FOV_KICK * self.slide_amount;

        let view_yaw = self.camera.yaw;
        // En vista "cara" el cuerpo siempre sigue a la camara (mira de frente).
        let view_body_yaw = if self.view_mode.is_reverse() {
            self.camera.yaw
        } else {
            self.body_yaw
        };
        let view = PlayerView {
            feet: self.player.position,
            yaw_deg: view_yaw,
            body_yaw_deg: view_body_yaw,
            pitch_deg: self.camera.pitch,
            walk_phase: self.walk_phase,
            walk_amount: self.walk_amount,
            move_forward: self.move_forward,
            move_side: self.move_side,
            crouch,
            slide: self.slide_amount,
            // En primera persona la mano sigue dibujándose durante el
            // colapso para que resbale fuera del encuadre.
            first_person: self.view_mode.is_first_person(),
            air: if self.player.on_ground {
                0.0
            } else {
                (self.player.velocity.y / 6.0).clamp(-1.0, 1.0)
            },
            melee: self.melee_anim,
            health: self.player.health,
            death,
            ragdoll: self.local_ragdoll.as_ref().map(|ragdoll| ragdoll.pose()),
            mod_pose: self.mod_pose,
        };

        let (width, height) = self.size;
        let Some(gl_window) = self.gl_window.as_ref() else {
            return;
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        if let Some((w, h)) = self.pending_resize.take() {
            gl_window.resize(w, h);
        }
        if width == 0 || height == 0 {
            return;
        }

        // Vista "cara": la cámara mira al jugador (guiñada opuesta) y apunta
        // a su cabeza (pitch fijo), sin perder el pitch real del jugador.
        let saved_yaw = self.camera.yaw;
        let saved_pitch = self.camera.pitch;
        if !self.dead && self.view_mode.is_reverse() {
            self.camera.yaw = wrap_yaw(self.camera.yaw + 180.0);
        }
        // Solo la vista "cara" encuadra la cabeza del jugador. En tercera
        // persona normal la cámara mantiene la mirada del ratón para que el
        // centro de la pantalla sea siempre la dirección de apuntado.
        if !self.dead && self.view_mode.is_reverse() {
            let to_head = eye - self.camera.position;
            let horiz = (to_head.x * to_head.x + to_head.z * to_head.z).sqrt();
            self.camera.pitch = to_head.y.atan2(horiz).to_degrees();
        }

        let show_scoreboard =
            self.input.is_down(KeyCode::Tab) && !self.map_open && self.cinematic_amount < 0.05;
        let grenade_visuals: Vec<crate::render::GrenadeVisual> = self
            .grenades
            .iter()
            .filter(|g| !g.exploded)
            .map(|g| crate::render::GrenadeVisual {
                pos: g.pos,
                rot: g.rot,
            })
            .collect();
        let remote_views: Vec<PlayerView> = self
            .remote_players
            .iter()
            .map(|p| {
                let pose = self.remote_poses.get(&p.id).copied().unwrap_or(RemotePose {
                    pos: p.pos,
                    yaw: p.yaw,
                    body_yaw: p.yaw,
                    walk_phase: 0.0,
                    walk_amount: remote_walk_target(p),
                    move_forward: movement_axes(p.move_dir, p.yaw).0,
                    move_side: movement_axes(p.move_dir, p.yaw).1,
                    crouch: if p.movement.sneaking() { 1.0 } else { 0.0 },
                    slide: if p.movement.sliding() { 1.0 } else { 0.0 },
                    death: if p.health <= 0.0 { 1.0 } else { 0.0 },
                });
                // El estado de movimiento viene explícito del servidor: los
                // flags evitan deducir el slide o el agachado de la velocidad.
                PlayerView {
                    feet: pose.pos,
                    yaw_deg: pose.yaw,
                    body_yaw_deg: pose.body_yaw,
                    pitch_deg: p.pitch,
                    walk_phase: pose.walk_phase,
                    walk_amount: pose.walk_amount,
                    move_forward: pose.move_forward,
                    move_side: pose.move_side,
                    crouch: pose.crouch,
                    slide: pose.slide,
                    first_person: false,
                    air: if p.movement.on_ground() {
                        0.0
                    } else {
                        (p.vel.y / 6.0).clamp(-1.0, 1.0)
                    },
                    melee: self.remote_melee.get(&p.id).copied().unwrap_or(0.0),
                    health: p.health,
                    death: pose.death,
                    ragdoll: self
                        .remote_ragdolls
                        .get(&p.id)
                        .map(|ragdoll| ragdoll.pose()),
                    mod_pose: sf_common::lua::ModPose::default(),
                }
            })
            .collect();
        let scoreboard = ScoreboardData {
            players: &self.net_players,
            my_id: self.net.as_ref().and_then(|net| net.id()),
            my_name: self
                .assigned_name
                .as_deref()
                .unwrap_or(&self.settings.player_name),
            my_ping: self.stats.ping_ms,
            my_health: self.player.health,
        };
        // La cámara del mod es solo de presentación: no modifica la mirada
        // real del jugador ni se guarda en el estado de red.
        let mut render_camera = self.camera;
        let mod_camera = self.mod_pose.camera;
        render_camera.yaw = wrap_yaw(render_camera.yaw + mod_camera.yaw);
        render_camera.pitch = sf_common::math::clamp_pitch(render_camera.pitch + mod_camera.pitch);
        render_camera.roll += mod_camera.roll;
        render_camera.fov_y_deg = (render_camera.fov_y_deg + mod_camera.fov).clamp(20.0, 120.0);
        if mod_camera.dist != 0.0 {
            render_camera.position +=
                look_dir(render_camera.yaw, render_camera.pitch) * mod_camera.dist;
        }
        renderer.preview_pose = self.mod_pose;
        // Controles táctiles: solo en partida viva y sin mapa desplegado.
        // El overlay se pinta dentro del HUD, así que el modo cine (F1) lo
        // oculta automáticamente al apagar el HUD.
        renderer.touch_overlay = if self.touch.seen
            && self.app_state == AppState::Playing
            && !self.dead
            && !self.map_open
        {
            let (screen_w, screen_h) = (width as f32, height as f32);
            Some(self.touch.overlay(
                screen_w,
                screen_h,
                crate::render::ui_scale(screen_w, screen_h),
                &self.settings.touch,
            ))
        } else {
            None
        };
        // El panel F3 solo se construye cuando está abierto; si el driver no
        // expone la GPU, `gpu_percent` queda en None y se muestra «GPU N/D».
        let debug_info = self.settings.debug_panel.then(|| DebugInfo {
            pos: self.player.position,
            mem_used_gb: self.system_stats.mem_used_gb,
            mem_total_gb: self.system_stats.mem_total_gb,
            cpu_percent: self.system_stats.cpu_percent,
            gpu_percent: self.system_stats.gpu_percent,
            gpu_name: self.system_stats.gpu_name.clone(),
            os: self.system_stats.os.clone(),
            arch: self.system_stats.arch.clone(),
            opengl_version: self
                .gl_info
                .as_ref()
                .map(|info| info.version.clone())
                .unwrap_or_default(),
            opengl_renderer: self
                .gl_info
                .as_ref()
                .map(|info| info.renderer.clone())
                .unwrap_or_default(),
            opengl_vendor: self
                .gl_info
                .as_ref()
                .map(|info| info.vendor.clone())
                .unwrap_or_default(),
        });
        renderer.frame_with_combat(
            &gl_window.gl,
            width,
            height,
            &render_camera,
            &view,
            &remote_views,
            &self.stats,
            show_scoreboard,
            &self.settings,
            self.server_mode,
            &grenade_visuals,
            self.melee_flash,
            self.melee_anim,
            self.explosion_flash,
            self.anim_time,
            scoreboard,
            self.cinematic_amount,
            self.map_open,
            self.view_mode.is_reverse(),
            debug_info.as_ref(),
        );

        if self.dead && self.cinematic_amount < 0.05 {
            let n = self.death_countdown.ceil().clamp(0.0, 3.0) as i32;
            renderer.draw_death_overlay(&gl_window.gl, width, height, self.death_revive_allowed, n);
        }

        // Mapa completo (M): overlay con zoom y botones. Se dibuja encima de
        // la escena y se lleva el clic de este frame.
        let mut close_map_after = false;
        if self.map_open {
            let action = renderer.draw_full_map(
                &gl_window.gl,
                width,
                height,
                &view,
                &self.net_players,
                self.net.as_ref().and_then(|net| net.id()),
                self.map_zoom,
                &mut self.map_pan,
                self.mouse_pos,
                self.menu_clicked,
                self.mouse_left_down,
                self.view_mode.is_reverse(),
            );
            self.menu_clicked = false;
            match action {
                MapAction::ZoomIn => self.map_zoom = (self.map_zoom * 1.25).clamp(1.0, 4.0),
                MapAction::ZoomOut => self.map_zoom = (self.map_zoom / 1.25).clamp(1.0, 4.0),
                MapAction::Close => close_map_after = true,
                MapAction::None => {}
            }
        }

        let pause_action = if self.app_state == AppState::Paused {
            let action = {
                let gl = &gl_window.gl;
                renderer.draw_pause_menu(gl, width, height, self.mouse_pos, self.menu_clicked)
            };
            // Consumir siempre el clic: si se hace clic en una zona vacía, el
            // flag no debe quedar latente y activar el siguiente hover.
            self.menu_clicked = false;
            Some(action)
        } else {
            None
        };

        if !self.dead && self.view_mode.is_reverse() {
            self.camera.yaw = saved_yaw;
        }
        if !self.dead && !self.view_mode.is_first_person() {
            self.camera.pitch = saved_pitch;
        }

        // Chat estilo Minecraft: historial abajo a la izquierda, se despliega
        // con T o "/" y se oculta durante el mapa o el modo cine.
        self.text_fields.clear_layouts();
        let chat_visible =
            self.app_state == AppState::Playing && !self.map_open && self.cinematic_amount < 0.05;
        let kb_top = keyboard.as_ref().map(|kb| kb.rect.1);
        if chat_visible {
            let connected = self
                .net
                .as_ref()
                .map(|net| net.id().is_some())
                .unwrap_or(false);
            let input = self.text_fields.get_mut(TextFieldId::Chat);
            renderer.draw_chat(
                &gl_window.gl,
                width,
                height,
                &self.chat,
                input,
                "",
                connected,
                kb_top,
            );
        }
        // El teclado va el último: por encima de chat, menús y overlay.
        if let Some(kb) = &keyboard {
            let enter = if self.chat.open { "ENVIAR" } else { "LISTO" };
            renderer.draw_touch_keyboard(&gl_window.gl, width, height, kb, &self.kb, enter);
        }

        if let Err(err) = gl_window.swap_buffers() {
            log::error!("swap_buffers: {err}");
        }

        if let Some(action) = pause_action {
            match action {
                MenuAction::Play => {
                    self.app_state = AppState::Playing;
                    self.settings_return_pause = false;
                    self.grab_cursor();
                }
                MenuAction::OpenSettings => {
                    self.text_fields.blur();
                    self.settings_ui.select_category(SettingsCategory::General);
                    self.refresh_voice_devices();
                    self.app_state = AppState::Menu;
                    self.menu_screen = MenuScreen::Settings;
                    self.settings_return_pause = true;
                }
                MenuAction::Back | MenuAction::Quit => {
                    // Un único camino de salida: envía `Disconnect`, deja
                    // «Desconectando...» en el HUD y, al terminar el margen,
                    // limpia todo y vuelve al menú. Antes esta rama soltaba
                    // el NetClient en el acto y no mostraba el estado.
                    self.request_disconnect();
                    self.app_state = AppState::Paused;
                    self.settings_return_pause = false;
                }
                _ => {}
            }
        }

        self.input.take_mouse_delta();
        // El clic es de un solo frame: si ninguna capa lo consumió (chat,
        // mapa, pausa), no debe quedar latente para el siguiente overlay.
        self.menu_clicked = false;
        if close_map_after {
            self.close_map();
        }
    }
    /// Punto inicial de un clic o toque sobre los menús. Devuelve `true` si
    /// el punto cayó en un campo de texto, que entonces toma foco y cursor.
    fn press_menu_at(&mut self, shift: bool) -> bool {
        // Los campos de texto se dibujan cada frame y guardan su geometría:
        // un clic dentro coloca el cursor y enfoca sin activar el botón que
        // hubiera debajo.
        let hit_field = (self.app_state == AppState::Menu || self.chat.open)
            && self.text_fields.press_at(self.mouse_pos, shift).is_some();
        // El apodo de Ajustes vive en General: si se pulsa su campo,
        // selecciona también la fila para que el teclado sepa qué ajuste
        // editar (el foco del campo por sí solo no basta).
        if hit_field
            && self.menu_screen == MenuScreen::Settings
            && self.text_fields.focused() == Some(TextFieldId::Nickname)
        {
            self.settings_ui.select_category(SettingsCategory::General);
            if let Some(index) = SettingsCategory::General
                .settings()
                .iter()
                .position(|id| *id == SettingId::PlayerName)
            {
                self.settings_ui.selected = index;
            }
        }
        hit_field
    }

    /// ¿El servidor de la partida lo lanzó este mismo cliente?
    fn hosting(&self) -> bool {
        #[cfg(target_os = "android")]
        return self.server_control.is_some() || self.server_thread.is_some();
        #[cfg(not(target_os = "android"))]
        self.server_process.is_some()
    }

    /// Publica en Discord lo que está haciendo el jugador. Solo manda cuando
    /// cambia algo, así que se puede llamar en cada frame.
    fn update_presence(&mut self) {
        let playing = matches!(self.app_state, AppState::Playing | AppState::Paused);
        if playing {
            self.presence_start
                .get_or_insert_with(crate::discord::now_secs);
        } else {
            self.presence_start = None;
        }
        let start = self.presence_start;
        let players = if self.net.is_some() {
            (self.net_players.len() as u32).max(1)
        } else {
            1
        };
        let session = self.session.as_ref();
        let server = session.and_then(|s| s.server.as_deref());
        let info = match self.app_state {
            AppState::Menu => crate::discord::info(
                &crate::discord::Scene::Menu {
                    screen: self.menu_screen.label(),
                },
                start,
            ),
            AppState::Loading => crate::discord::info(
                &crate::discord::Scene::Loading {
                    stage: self.load_stage.label(),
                    server,
                },
                start,
            ),
            AppState::Playing | AppState::Paused => {
                let m = crate::discord::Match {
                    map: session.and_then(|s| s.map.as_deref()),
                    server,
                    mode: session.and_then(|s| s.mode.as_deref()),
                    players,
                    max_players: session.map_or(0, |s| s.max_players),
                    hosting: self.hosting(),
                    dead: self.dead,
                    map_open: self.map_open,
                    chat_open: self.chat.open,
                };
                let scene = if self.app_state == AppState::Paused {
                    crate::discord::Scene::Paused(m)
                } else {
                    crate::discord::Scene::Playing(m)
                };
                crate::discord::info(&scene, start)
            }
        };
        self.presence.update(info);
    }

    /// ¿Debe mostrarse el teclado en pantalla? Solo con un campo enfocado,
    /// en el chat o en un menú, y tras el primer toque: en escritorio sin
    /// táctil manda el teclado físico y no debe aparecer. Los ajustes abiertos
    /// desde la pausa cambian a `Menu`, así que este caso los cubre.
    fn keyboard_visible(&self) -> bool {
        self.touch.seen
            && self.text_fields.focused().is_some()
            && (self.chat.open || self.app_state == AppState::Menu)
    }

    /// Geometría del teclado para el tamaño actual. La app y el renderer la
    /// calculan con los mismos datos, igual que con `TouchLayout`.
    fn keyboard_layout(&self) -> crate::keyboard::KeyboardLayout {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        crate::keyboard::KeyboardLayout::with_size(w, h, crate::render::ui_scale(w, h))
    }

    /// Pulsación del teclado en pantalla: escribe, borra o actúa sobre el
    /// chat según lo que decida `KeyboardState::press`.
    fn keyboard_key(&mut self, key: crate::keyboard::Key) {
        use crate::keyboard::Press;
        match self.kb.press(key) {
            Press::Text(text) => {
                self.text_fields.insert_text(&text);
            }
            Press::Backspace => {
                self.text_fields
                    .handle_key(KeyCode::Backspace, false, false);
            }
            Press::Enter if self.chat.open => self.send_chat(),
            Press::Close if self.chat.open => self.close_chat(),
            Press::Enter | Press::Close => self.text_fields.blur(),
            Press::State => {}
        }
    }

    /// Traduce un toque de la pantalla a la intención del jugador o del menú.
    ///
    /// En partida el joystick vive abajo a la izquierda, el resto de la
    /// pantalla gira la cámara y los botones virtuales responden al toque; en
    /// los menús el toque hace de ratón: clic al soltar sin moverse y
    /// arrastre para desplazar listas, girar la vista previa o mover el mapa.
    fn on_touch(&mut self, event: Touch) {
        let (width, height) = (self.size.0 as f32, self.size.1 as f32);
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let layout = TouchLayout::with_settings(
            width,
            height,
            crate::render::ui_scale(width, height),
            &self.settings.touch,
        );
        let pos = (event.location.x as f32, event.location.y as f32);
        self.touch.seen = true;
        // Registro de dedos activos para el zoom del mapa con dos dedos.
        match event.phase {
            TouchPhase::Started => self.active_touches.push((event.id, pos)),
            TouchPhase::Moved => {
                if let Some(entry) = self
                    .active_touches
                    .iter_mut()
                    .find(|(id, _)| *id == event.id)
                {
                    entry.1 = pos;
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.active_touches.retain(|(id, _)| *id != event.id);
                if self.active_touches.len() < 2 {
                    self.pinch_dist = None;
                }
            }
        }
        match event.phase {
            TouchPhase::Started => self.touch_started(&layout, event.id, pos),
            TouchPhase::Moved => self.touch_moved(&layout, event.id, pos),
            TouchPhase::Ended | TouchPhase::Cancelled => self.touch_ended(event.id, pos),
        }
    }

    /// Clasifica el inicio de un toque según lo que haya debajo.
    fn touch_started(&mut self, layout: &TouchLayout, id: u64, pos: (f32, f32)) {
        self.mouse_pos = pos;
        // Cargando no hay nada que tocar; ignorar el dedo evita dejar un clic
        // latente que la primera pantalla de menú activaría sola.
        if self.app_state == AppState::Loading {
            return;
        }
        // El teclado en pantalla se lleva los toques de su zona antes que
        // cualquier otra capa (chat abierto o campo de menú enfocado).
        if self.keyboard_visible()
            && let Some(key) = self.keyboard_layout().hit(pos.0, pos.1)
        {
            self.keyboard_key(key);
            return;
        }
        let playing = self.app_state == AppState::Playing;
        if playing && !self.dead && !self.map_open && !self.chat.open {
            if let Some(button) = layout.hit_button(pos.0, pos.1) {
                if button.is_hold() {
                    self.touch.button_down(id, button);
                } else {
                    self.touch_action(button);
                }
                return;
            }
            if layout.in_joystick_zone(pos.0, pos.1) {
                self.touch.joy_start(id, pos);
                return;
            }
            self.touch.look_start(id, pos);
            return;
        }

        // Menús, pausa, mapa, chat y muerte: un solo dedo como puntero.
        if self.touch.pointer_active() {
            return;
        }
        // El mapa, el editor y los arrastres del ratón (slider y vista previa)
        // empiezan al pulsar, no al soltar; si no, arrastrarlos sería imposible.
        let in_menu = self.app_state == AppState::Menu;
        let consumed = self.map_open
            || (in_menu
                && (self.menu_screen == MenuScreen::MinimapEditor
                    || self.menu_screen == MenuScreen::TouchEditor
                    || self
                        .renderer
                        .as_ref()
                        .is_some_and(|renderer| renderer.hit_settings_slider(pos))
                    || self.menu_preview_hit(pos)));
        let kind = if consumed {
            if self.menu_cooldown <= 0.0 {
                self.menu_clicked = true;
            }
            PointerKind::Consumed
        } else if self.press_menu_at(false) {
            PointerKind::Text
        } else {
            // Un toque fuera de un campo de texto saca el foco del campo.
            if self.app_state == AppState::Menu && self.text_fields.menu_focus().is_some() {
                self.text_fields.blur();
            }
            PointerKind::Free
        };
        self.mouse_left_down = true;
        self.touch.pointer_start(id, pos, kind);
    }

    /// ¿Está el punto dentro de la vista previa 3D, que gira con el dedo?
    fn menu_preview_hit(&self, pos: (f32, f32)) -> bool {
        if self.app_state != AppState::Menu {
            return false;
        }
        let (width, height) = (self.size.0, self.size.1);
        let rect = match self.menu_screen {
            MenuScreen::Main => crate::render::menu_preview_rect(width, height),
            MenuScreen::Appearance => crate::render::appearance_preview_rect(width, height),
            _ => return false,
        };
        pos.0 >= rect.0 && pos.0 <= rect.0 + rect.2 && pos.1 >= rect.1 && pos.1 <= rect.1 + rect.3
    }

    /// Mueve un dedo activo: mirada, joystick o puntero de menú.
    fn touch_moved(&mut self, layout: &TouchLayout, id: u64, pos: (f32, f32)) {
        // Con dos dedos sobre el mapa se hace zoom en lugar de arrastrar:
        // el factor es la variación de la distancia entre dedos, con el
        // mismo rango que la rueda del ratón (1x..4x).
        if self.map_open {
            if self.active_touches.len() >= 2 {
                let (a, b) = (self.active_touches[0].1, self.active_touches[1].1);
                let dist = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
                if let Some(prev) = self.pinch_dist
                    && prev > 1.0
                    && dist > 1.0
                {
                    let factor = (dist / prev).clamp(0.85, 1.2);
                    self.map_zoom = (self.map_zoom * factor).clamp(1.0, 4.0);
                }
                self.pinch_dist = Some(dist);
                return;
            }
            self.pinch_dist = None;
        }
        if self.touch.look_move(id, pos) {
            return;
        }
        if self.touch.joy_move(id, pos, layout.joy.2) {
            return;
        }
        let Some(movement) = self.touch.pointer_move(id, pos) else {
            return;
        };
        self.mouse_pos = pos;
        match movement.kind {
            PointerKind::Text => self.text_fields.drag_to(pos),
            // El mapa, la vista previa y los sliders los arrastra el renderer
            // con `mouse_pos` y `mouse_left_down`, igual que con el ratón.
            PointerKind::Consumed => {}
            PointerKind::Free => {
                if movement.moved >= TAP_SLOP {
                    self.apply_touch_scroll(movement.dy);
                }
            }
        }
    }

    /// Desplaza con el dedo las listas que en escritorio usa la rueda: 30 px
    /// de dedo equivalen a una línea de rueda, con el mismo sentido.
    fn apply_touch_scroll(&mut self, dy: f32) {
        if dy == 0.0 {
            return;
        }
        if self.chat.open {
            self.chat.scroll_by((-dy / 10.0).round() as i32);
        } else if self.app_state == AppState::Menu {
            match self.menu_screen {
                MenuScreen::Settings => {
                    self.settings_ui.scroll = (self.settings_ui.scroll - dy).max(0.0);
                }
                MenuScreen::Mods | MenuScreen::Appearance => {
                    self.mods_scroll = (self.mods_scroll - dy).max(0.0);
                }
                _ => {}
            }
        }
    }

    /// Levanta un dedo: cierra joystick, mirada, botones o el puntero.
    fn touch_ended(&mut self, id: u64, pos: (f32, f32)) {
        if let Some(end) = self.touch.pointer_end(id) {
            self.mouse_pos = pos;
            self.mouse_left_down = false;
            self.text_fields.release_drag();
            // El clic se resuelve al soltar: si el dedo se movió, fue un
            // arrastre (scroll, mapa, lista) y no debe pulsar nada.
            if end.tap && self.menu_cooldown <= 0.0 {
                if self.app_state == AppState::Playing && self.dead {
                    // La muerte revive con cualquier tecla tras la protección;
                    // aquí el equivalente es un toque limpio.
                    if self.death_revive_allowed {
                        self.request_respawn();
                    }
                } else {
                    self.menu_clicked = true;
                }
            }
        }
        self.touch.joy_end(id);
        self.touch.look_end(id);
        self.touch.button_up(id);
    }

    /// Acción de un botón virtual de un solo toque. Los de mantenimiento
    /// (salto, agacharse, esprint) ya se han pulsado en `touch_started`.
    fn touch_action(&mut self, button: TouchButton) {
        let playing = self.app_state == AppState::Playing && !self.dead;
        match button {
            TouchButton::Melee => {
                if playing {
                    self.do_melee();
                }
            }
            TouchButton::Grenade => {
                if playing {
                    self.throw_grenade();
                }
            }
            TouchButton::Pause => {
                if playing && !self.map_open {
                    self.app_state = AppState::Paused;
                    self.menu_cooldown = 0.0;
                    self.release_cursor();
                }
            }
            TouchButton::Map => {
                if playing {
                    if self.map_open {
                        self.close_map();
                    } else {
                        self.open_map();
                    }
                }
            }
            TouchButton::Camera => {
                if playing {
                    self.cycle_view();
                }
            }
            TouchButton::Debug => {
                if playing {
                    // Mismo estado que la tecla F3 y el ajuste de General.
                    self.settings.debug_panel = !self.settings.debug_panel;
                }
            }
            TouchButton::Chat => {
                if playing && !self.map_open {
                    if self.chat.open {
                        self.close_chat();
                    } else {
                        self.open_chat(false);
                    }
                }
            }
            TouchButton::Jump | TouchButton::Sneak | TouchButton::Sprint | TouchButton::Talk => {}
        }
    }
}

/// Derecha de la cámara a partir solo de la guiñada. No se usa la dirección
/// completa porque al mirar casi recto arriba o abajo su componente horizontal
/// se vuelve diminuta y cambia de signo en el límite: el hombro saltaría al
/// otro lado y el balanceo de la mano desaparecería.
fn camera_right(yaw_deg: f32) -> Vec3 {
    look_dir(yaw_deg, 0.0).cross(Vec3::Y)
}

/// Posición de la cámara de tercera persona para una vista. Se calcula en un
/// solo sitio para poder comprobar que no hay saltos al llegar a la vertical.
fn third_person_camera(view: ViewMode, eye: Vec3, yaw_deg: f32, pitch_deg: f32) -> Vec3 {
    let forward = look_dir(yaw_deg, pitch_deg);
    let position = match view {
        ViewMode::ThirdPersonClassic => eye - forward * THIRD_PERSON_DISTANCE + Vec3::Y * 0.35,
        ViewMode::ThirdPersonOverShoulder => {
            eye - forward * (THIRD_PERSON_DISTANCE * 0.6)
                + camera_right(yaw_deg) * 0.7
                + Vec3::Y * 0.5
        }
        ViewMode::ThirdPersonFace => eye + forward * THIRD_PERSON_DISTANCE + Vec3::Y * 0.3,
        ViewMode::FirstPerson => eye,
    };
    Vec3::new(position.x, position.y.max(0.3), position.z)
}

/// Dirección desde el ojo hasta el punto bajo la mira. Si el punto coincide
/// con el ojo (dato degenerado), se conserva la dirección de la cámara.
fn aim_direction(eye: Vec3, point: Vec3, forward: Vec3) -> Vec3 {
    let dir = (point - eye).normalize_or_zero();
    if dir.length_squared() < 0.5 {
        forward
    } else {
        dir
    }
}

/// Índice de una acción en `BindAction::ALL`, compartido con el renderer para
/// que el rebinding use el mismo orden.
fn bind_index(action: BindAction) -> usize {
    BindAction::ALL
        .iter()
        .position(|candidate| *candidate == action)
        .unwrap_or(0)
}

/// Cicla entre el dispositivo predeterminado (cadena vacía) y los
/// dispositivos enumerados.
fn cycle_voice_device(devices: &[crate::voice::VoiceDevice], current: &str, delta: i32) -> String {
    if devices.is_empty() {
        return current.to_string();
    }
    let mut ids: Vec<String> = Vec::with_capacity(devices.len() + 1);
    ids.push(String::new());
    ids.extend(devices.iter().map(|device| device.id.clone()));
    let position = ids.iter().position(|id| id == current).unwrap_or(0) as i32;
    let len = ids.len() as i32;
    let next = (position + delta.signum()).rem_euclid(len);
    ids[next as usize].clone()
}

impl Drop for App {
    fn drop(&mut self) {
        self.music.stop();
        // Si la ventana se cierra por otra vía, la desconexión limpia sigue
        // enviándose antes de matar el servidor local.
        if let Some(net) = self.net.take() {
            net.disconnect();
        }
        self.shutdown_server();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gl_window.is_some() {
            return;
        }

        let gl_window = match GlWindow::new(
            event_loop,
            WINDOW_TITLE,
            WINDOW_WIDTH,
            WINDOW_HEIGHT,
            self.settings.vsync,
        ) {
            Ok(gl_window) => gl_window,
            Err(err) => {
                self.graphics_failure(event_loop, &err);
                return;
            }
        };

        let info = match graphics::check(&gl_window.gl) {
            Ok(info) => info,
            Err(err) => {
                self.graphics_failure(event_loop, &err);
                return;
            }
        };
        log::info!(
            "{}: {} — {} — GLSL {} — {}",
            if info.gles { "OpenGL ES" } else { "OpenGL" },
            info.version,
            info.renderer,
            info.glsl,
            info.vendor
        );
        if info.software_hint() {
            log::info!("renderizador software detectado");
        }
        self.gl_info = Some(info.clone());

        // Primer arranque: solo se crean los recursos mínimos para pintar la
        // pantalla de carga (mundo vacío y piel procedural); el mapa, las
        // texturas y los scripts los cargan sus etapas. Al reanudar desde el
        // menú o una partida —Android destruye la superficie al pasar a
        // segundo plano— no hay pantalla de carga y se carga todo de una vez.
        let staged_load =
            self.app_state == AppState::Loading && self.load_origin == LoadOrigin::Startup;
        let (world, skin) = if staged_load {
            (World::empty(), None)
        } else {
            let selected = loader::load_selected_textures(
                &gl_window.gl,
                &self.mod_catalog,
                self.settings.skin_mod.as_deref(),
            );
            self.active_skin = selected.active_id;
            self.mods_notice = selected.warning;
            self.mod_runtime =
                loader::load_selected_scripts(&self.mod_catalog, selected.scripts_id.as_deref());
            (self.world.clone(), selected.skin)
        };

        let renderer = match Renderer::new(&gl_window.gl, &world, skin) {
            Ok(renderer) => renderer,
            Err(err) => {
                self.graphics_failure(
                    event_loop,
                    &format!("no se pudo inicializar el renderer: {err}"),
                );
                return;
            }
        };
        if staged_load {
            // Si la superficie se destruyó a mitad de la carga, las etapas
            // empiezan de nuevo: todas son idempotentes.
            self.enter_load_stage(LoadStage::Map);
        }

        let size = gl_window.window.inner_size();
        self.size = (size.width, size.height);
        // La ventana permanece oculta hasta que OpenGL y los shaders están
        // listos; así un fallo solo muestra el diálogo nativo.
        gl_window.show_window();
        // Al reanudar, el sistema puede haber restaurado las barras: se ocultan
        // de nuevo para que el juego ocupe toda la pantalla.
        #[cfg(target_os = "android")]
        crate::platform::android::apply_immersive();
        self.music.play_base();
        self.grabbed = gl_window.grab_cursor();

        event_loop.listen_device_events(DeviceEvents::Always);

        if self.settings.fullscreen
            && let Err(err) = gl_window.set_fullscreen(true)
        {
            log::warn!("no se pudo aplicar pantalla completa: {err}");
        }
        self.applied_fullscreen = self.settings.fullscreen;
        self.applied_vsync = self.settings.vsync;

        self.gl_window = Some(gl_window);
        self.renderer = Some(renderer);
        self.last_frame = Some(Instant::now());

        log::info!(
            "mundo: {} bloques — tick fijo a {TICK_HZ} Hz — WASD mover, Espacio saltar, Shift/doble W esprintar, Ctrl agacharse/deslizar, F5 vista, F11 pantalla completa (remapeable en Ajustes → Controles)",
            self.world.blocks.len()
        );
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        // Android puede destruir la superficie y el contexto al pasar a
        // segundo plano. Hay que soltar todos los recursos GL antes de que la
        // ventana nativa desaparezca; se recrean en el siguiente `resumed`.
        if self.gl_window.is_none() && self.renderer.is_none() {
            return;
        }
        log::info!("suspendiendo: se liberan contexto y audio");
        self.release_cursor();
        let _ = self.settings.save();
        self.music.suspend();
        self.voice.suspend();
        // El renderer contiene texturas, buffers y programas del contexto
        // actual. Se suelta antes que el propio contexto.
        self.renderer = None;
        self.gl_window = None;
        self.preview_loaded = None;
        self.pending_resize = None;
        self.gl_info = None;
        self.last_frame = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                log::info!("cerrando");
                // Aviso limpio al servidor para que elimine la sesión al
                // instante, sin esperar el timeout, y apague si éramos host.
                self.presence.shutdown();
                if let Some(net) = self.net.take() {
                    net.disconnect();
                }
                self.shutdown_server();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                self.size = (size.width, size.height);
                self.pending_resize = Some((size.width, size.height));
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(gl_window) = &self.gl_window {
                    let size = gl_window.window.inner_size();
                    self.size = (size.width, size.height);
                    self.pending_resize = Some((size.width, size.height));
                }
            }
            WindowEvent::Focused(false) => {
                self.input.clear();
                self.sprint_latched = false;
                self.touch.clear_active();
                self.active_touches.clear();
                self.pinch_dist = None;
                self.release_cursor();
            }
            WindowEvent::Focused(true) => {
                // Al recuperar el foco (volver de un diálogo de permisos o de
                // segundo plano) el sistema puede mostrar las barras otra vez.
                #[cfg(target_os = "android")]
                crate::platform::android::apply_immersive();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } if !self.grabbed
                && self.app_state == AppState::Playing
                && !self.map_open
                && !self.chat.open =>
            {
                self.grab_cursor()
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::KeyboardInput { event, .. } => self.on_keyboard(event_loop, &event),
            WindowEvent::Touch(touch) => self.on_touch(touch),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = (position.x as f32, position.y as f32);
                if self.mouse_left_down {
                    self.text_fields.drag_to(self.mouse_pos);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y.round() as i32,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y / 30.0).round() as i32,
                };
                if self.map_open {
                    if lines != 0 {
                        let factor = 1.2_f32.powi(lines);
                        self.map_zoom = (self.map_zoom * factor).clamp(1.0, 4.0);
                    }
                } else if self.chat.open {
                    if lines != 0 {
                        self.chat.scroll_by(lines * 3);
                    }
                } else if self.app_state == AppState::Menu
                    && self.menu_screen == MenuScreen::Settings
                {
                    self.settings_ui.scroll =
                        (self.settings_ui.scroll - lines as f32 * 34.0).max(0.0);
                } else if self.app_state == AppState::Menu
                    && matches!(self.menu_screen, MenuScreen::Mods | MenuScreen::Appearance)
                {
                    self.mods_scroll = (self.mods_scroll - lines as f32 * 42.0).max(0.0);
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => {
                self.mouse_left_down = true;
                if self.app_state == AppState::Playing && self.grabbed && !self.dead {
                    self.do_melee();
                } else if (self.app_state != AppState::Playing || !self.grabbed)
                    && self.menu_cooldown <= 0.0
                {
                    // Los campos de texto se dibujan cada frame y guardan su
                    // geometría: un clic dentro coloca el cursor y enfoca sin
                    // activar el botón que hubiera debajo.
                    let shift = self.modifiers.shift_key();
                    let hit_field = self.press_menu_at(shift);
                    if !hit_field {
                        self.menu_clicked = true;
                        // Un clic fuera de un campo de texto saca el foco
                        // del campo de menú.
                        if self.app_state == AppState::Menu
                            && self.text_fields.menu_focus().is_some()
                        {
                            self.text_fields.blur();
                        }
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: winit::event::MouseButton::Left,
                ..
            } => {
                self.mouse_left_down = false;
                self.text_fields.release_drag();
            }
            WindowEvent::RedrawRequested => self.render_frame(),
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta } = event
            && self.grabbed
            && !self.dead
        {
            self.camera.look_delta(
                delta.0 as f32,
                delta.1 as f32,
                self.settings.mouse_sensitivity,
            );
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gl_window) = &self.gl_window {
            gl_window.window.request_redraw();
        }
    }
}

/// ¿El `DeathInfo` del jugador corresponde a una granada que explotó en `pos`?
///
/// El servidor calcula el impulso letal como `radial * fuerza + Y * 3`, con
/// `fuerza` entre 6 y 14 y `radial` apuntando desde la explosión al centro del
/// cuerpo (`pies + Y * 0.9`). Melee y caídas no tienen esa componente radial.
fn explosion_matches_death(feet: Vec3, info: DeathInfo, pos: Vec3) -> bool {
    let center = feet + Vec3::Y * 0.9;
    let delta = center - pos;
    if delta.length() > Grenade::EXPLOSION_RADIUS {
        return false;
    }
    let radial = info.impulse - Vec3::Y * 3.0;
    if radial.length() < 5.0 {
        return false;
    }
    delta.normalize_or_zero().dot(radial.normalize_or_zero()) > 0.92
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_common::tuning::MELEE_RANGE;

    /// El `GrenadeExplode` que llega después del snapshot no debe volver a
    /// empujar al ragdoll local que ya nació con el impulso de esa granada,
    /// pero sí debe empujarlo si murió por otra causa.
    #[test]
    fn la_misma_explosion_no_se_aplica_dos_veces_al_ragdoll_local() {
        let feet = Vec3::new(0.0, 0.0, 8.0);
        let pos = Vec3::new(1.5, 0.2, 8.5);
        let center = feet + Vec3::Y * 0.9;
        let dist = (center - pos).length();
        let strength = 6.0 + 8.0 * (1.0 - dist / Grenade::EXPLOSION_RADIUS);
        let radial = (center - pos).normalize();
        let granada = DeathInfo {
            zone: HitZone::Torso,
            impulse: radial * strength + Vec3::Y * 3.0,
        };
        assert!(
            explosion_matches_death(feet, granada, pos),
            "la granada que mató debe reconocerse"
        );
        assert!(
            !explosion_matches_death(
                feet,
                granada,
                pos + Vec3::new(Grenade::EXPLOSION_RADIUS + 1.0, 0.0, 0.0)
            ),
            "una explosión fuera del radio no es la misma"
        );
        let melee = DeathInfo {
            zone: HitZone::Torso,
            impulse: Vec3::new(0.0, 2.0, -7.0),
        };
        assert!(
            !explosion_matches_death(feet, melee, Vec3::new(0.0, 0.2, 8.5)),
            "una muerte por melee no debe confundirse con esta explosión"
        );
        let caida = DeathInfo {
            zone: HitZone::Torso,
            impulse: Vec3::NEG_Y * 2.5,
        };
        assert!(
            !explosion_matches_death(feet, caida, Vec3::new(0.0, 0.2, 8.5)),
            "una muerte por caída no debe confundirse con esta explosión"
        );
    }

    #[test]
    fn el_acumulador_de_mundo_espera_todos_los_fragmentos() {
        let floor = NetFloor {
            min: Vec2::new(-10.0, -10.0),
            max: Vec2::new(10.0, 10.0),
        };
        let chunk = |part, parts, floor| WorldStateChunk {
            revision: 3,
            part,
            parts,
            floor,
            holes: Vec::new(),
            blocks: vec![NetBlock {
                min: Vec3::new(0.0, 0.0, 0.0),
                max: Vec3::new(1.0, 1.0, 1.0),
                material: "stone".into(),
            }],
        };
        let mut accumulator = WorldStateAccumulator::default();
        assert!(!accumulator.push(chunk(1, 2, None)));
        assert!(
            !accumulator.push(chunk(1, 2, None)),
            "un duplicado no cuenta"
        );
        assert_eq!(accumulator.received, 1);
        assert!(accumulator.push(chunk(0, 2, Some(floor))));
        assert_eq!(accumulator.received, 2);
        assert!(accumulator.floor.is_some());
        assert_eq!(accumulator.blocks.len(), 2);
    }

    /// La cámara al hombro está a la derecha del ojo. Un rayo que sale de la
    /// cámara y pasa por el centro de la pantalla no sale del ojo: hay que
    /// converger en el punto de impacto para que el golpe alcance al objetivo
    /// que se ve bajo la mira.
    #[test]
    fn la_mira_al_hombro_converge_en_el_objetivo() {
        let eye = Vec3::new(0.0, 1.6, 8.0);
        let camera = Vec3::new(0.7, 2.1, 10.04);
        let feet = Vec3::new(0.7, 0.0, 6.0);
        let forward = (Vec3::new(0.7, 1.0, 6.0) - camera).normalize();

        let seen = raycast_player(feet, 0.0, PLAYER_EYE_HEIGHT, camera, forward, 20.0)
            .expect("la cámara ve al jugador en el centro");
        let point = camera + forward * seen.distance;
        let dir = aim_direction(eye, point, forward);
        let hit = raycast_player(feet, 0.0, PLAYER_EYE_HEIGHT, eye, dir, MELEE_RANGE)
            .expect("el rayo desde el ojo alcanza al mismo jugador");
        assert_eq!(hit.zone, seen.zone);
    }

    /// Antes se usaba la dirección cámara → cabeza; con la cámara al hombro
    /// esa dirección pasa a la izquierda del objetivo que se ve centrado.
    #[test]
    fn la_direccion_camara_cabeza_falla_al_hombro() {
        let eye = Vec3::new(0.0, 1.6, 8.0);
        let camera = Vec3::new(0.7, 2.1, 10.04);
        let feet = Vec3::new(0.7, 0.0, 6.0);
        let old_dir = (eye - camera).normalize();
        assert!(
            raycast_player(feet, 0.0, PLAYER_EYE_HEIGHT, eye, old_dir, MELEE_RANGE).is_none(),
            "la dirección antigua no debe alcanzar al objetivo centrado"
        );
    }

    /// Al llegar al límite vertical, la componente horizontal de la mirada se
    /// hace diminuta y cambiaba de signo. La cámara al hombro debe conservar
    /// su desplazamiento lateral y no saltar al otro lado.
    #[test]
    fn la_camara_al_hombro_no_salta_en_la_vertical() {
        let eye = Vec3::new(1.0, 1.6, 2.0);
        for yaw in [0.0, 37.0, -120.0, 179.0] {
            for (near, exact) in [(89.99, 90.0), (-89.99, -90.0)] {
                let before = third_person_camera(ViewMode::ThirdPersonOverShoulder, eye, yaw, near);
                let at_pole =
                    third_person_camera(ViewMode::ThirdPersonOverShoulder, eye, yaw, exact);
                assert!(
                    (before - at_pole).length() < 0.01,
                    "yaw {yaw}, pitch {near}→{exact}: {before:?} → {at_pole:?}"
                );
            }
        }
    }
}
