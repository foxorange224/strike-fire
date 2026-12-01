//! Bucle de aplicación.
//!
//! Aquí se unen el reloj de tick fijo, la entrada, la física del jugador, la
//! cámara y el renderer. El render va a la velocidad del monitor; la física
//! solo avanza en pasos de `TICK_DT`, tantos como indique el acumulador.

use std::time::{Duration, Instant};

use glam::Vec3;
use sf_common::consts::{
    MAX_CATCHUP_STEPS, PLAYER_EYE_HEIGHT, PLAYER_SNEAK_EYE_HEIGHT, TICK_DT, TICK_HZ,
};
use sf_common::math::{look_dir, wrap_yaw};
use sf_common::physics::{InputCommand, PlayerState};
use sf_common::tick::{FixedStepper, StepInfo};
use sf_common::tuning::WALK_SPEED;
use crate::settings::Settings;
use crate::voice::VoiceChat;
use sf_common::world::World;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, DeviceEvents};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::WindowId;

use crate::input::InputState;
use crate::platform::GlWindow;
use crate::render::player::PlayerView;
use crate::render::Renderer;
use crate::view::Camera;
use glow::HasContext;

const WINDOW_TITLE: &str = "Strike Fire";
const WINDOW_WIDTH: u32 = 1280;
const WINDOW_HEIGHT: u32 = 720;

/// Ventana para detectar el doble toque de `W` (esprintar).
const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(320);

/// Distancia a la que se coloca la cámara en tercera persona (F5).
const THIRD_PERSON_DISTANCE: f32 = 3.4;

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
pub enum MenuAction { None, Play, OpenPlay, OpenSettings, Back, CreateServer, FindServer, Connect, ScanLan, Quit }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuScreen {
    Main,
    Pause,
    Play,
    Settings,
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
}

/// Estadísticas que consume el HUD.
#[derive(Debug, Default)]
pub struct FrameStats {
    pub fps: u32,
    pub frame_ms: f32,
    pub ticks: u64,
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


#[derive(Debug, Clone)]
pub struct Grenade {
    pub id: u32,
    pub pos: glam::Vec3,
    pub vel: glam::Vec3,
    pub fuse: f32,
    pub exploded: bool,
    pub flash: f32,
}

impl Grenade {
    pub fn new(id: u32, origin: glam::Vec3, dir: glam::Vec3) -> Self {
        Self {
            id,
            pos: origin,
            vel: dir * 12.0 + glam::Vec3::Y * 4.0,
            fuse: 3.0,
            exploded: false,
            flash: 0.0,
        }
    }

    pub fn step(&mut self, dt: f32) {
        if self.exploded {
            self.flash = (self.flash - dt).max(0.0);
            return;
        }
        self.vel.y -= 20.0 * dt;
        self.pos += self.vel * dt;
        if self.pos.y < 0.1 {
            self.pos.y = 0.1;
            self.vel.y = 0.0;
            self.vel.x *= 0.85;
            self.vel.z *= 0.85;
        }
        self.fuse -= dt;
        if self.fuse <= 0.0 {
            self.exploded = true;
            self.flash = 0.5;
        }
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
    player: PlayerState,
    camera: Camera,
    view_mode: ViewMode,
    app_state: AppState,
    menu_screen: MenuScreen,
    settings: Settings,
    settings_selected: usize,
    settings_saved_timer: f32,
    pub server_name: String,
    pub server_max_players: u32,
    pub server_map: String,
    pub server_mode: GameMode,
    server_create_selected: usize,
    find_servers: Vec<(String, std::net::SocketAddr)>,
    find_server_selected: usize,
    find_direct: String,
    find_scanning: bool,
    mouse_pos: (f32, f32),
    menu_clicked: bool,
    menu_cooldown: f32,
    menu_time: f32,
    loading_timer: f32,
    /// Fase del ciclo de caminar/brazos, en radianes.
    walk_phase: f32,
    /// Amplitud del ciclo (0 quieto, 1 caminando, >1 esprintando).
    walk_amount: f32,
    /// Guiñada del cuerpo, suavizada: se desvía hacia el movimiento de lado.
    body_yaw: f32,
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
    pub grenades: Vec<Grenade>,
    pub next_grenade_id: u32,
    pub melee_flash: f32,
    pub explosion_flash: f32,
    pub camera_shake: f32,
    pub shake_timer: f32,
    pub net: Option<crate::net::NetClient>,
    pub voice: VoiceChat,
}

impl App {
    pub fn new() -> Self {
        let world = World::test_map();
        let player = PlayerState::new(world.spawn());
        let settings = Settings::load();
        let mut camera = Camera::new(player.eye_position(), 0.0, -4.0);
        camera.fov_y_deg = settings.fov;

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
            player,
            camera,
            view_mode: ViewMode::FirstPerson,
            app_state: AppState::Menu,
            menu_screen: MenuScreen::Main,
            settings,
            settings_selected: 0,
            settings_saved_timer: 0.0,
            server_name: "Strike Fire Server".to_string(),
            server_max_players: 10,
            server_map: "probe_map".to_string(),
            server_mode: GameMode::Ffa,
            server_create_selected: 0,
            find_servers: Vec::new(),
            find_server_selected: 0,
            find_direct: String::new(),
            find_scanning: false,
            mouse_pos: (0.0, 0.0),
            menu_clicked: false,
            menu_cooldown: 0.0,
            menu_time: 0.0,
            loading_timer: 0.0,
            walk_phase: 0.0,
            walk_amount: 0.0,
            body_yaw: 0.0,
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
            grenades: Vec::new(),
            next_grenade_id: 1,
            melee_flash: 0.0,
            explosion_flash: 0.0,
            camera_shake: 0.0,
            shake_timer: 0.0,
            net: None,
            voice: VoiceChat::new(),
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

    fn on_keyboard(&mut self, event_loop: &ActiveEventLoop, event: &winit::event::KeyEvent) {
        if event.state == ElementState::Pressed && !event.repeat && self.app_state == AppState::Paused {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::Enter) | PhysicalKey::Code(KeyCode::Space) => {
                    self.app_state = AppState::Playing;
                    self.menu_cooldown = 0.0;
                    self.grab_cursor();
                    return;
                }
                PhysicalKey::Code(KeyCode::KeyM) | PhysicalKey::Code(KeyCode::Backspace) => {
                    self.app_state = AppState::Menu;
                    self.menu_screen = MenuScreen::Main;
                    return;
                }
                _ => {}
            }
        }
        if self.app_state == AppState::Menu
            && self.menu_screen == MenuScreen::Settings
            && event.state == ElementState::Pressed
            && !event.repeat
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::ArrowUp) => {
                    if self.settings_selected > 0 {
                        self.settings_selected -= 1;
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowDown) => {
                    if self.settings_selected + 1 < Settings::COUNT {
                        self.settings_selected += 1;
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowLeft) => {
                    self.settings.adjust(self.settings_selected, -1);
                    let _ = self.settings.save();
                    self.settings_saved_timer = 2.0;
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowRight)
                | PhysicalKey::Code(KeyCode::Enter)
                | PhysicalKey::Code(KeyCode::Space) => {
                    self.settings.adjust(self.settings_selected, 1);
                    let _ = self.settings.save();
                    self.settings_saved_timer = 2.0;
                    return;
                }
                PhysicalKey::Code(KeyCode::Backspace) => {
                    self.menu_screen = MenuScreen::Main;
                    return;
                }
                _ => {}
            }
        }

        if self.app_state == AppState::Menu
            && self.menu_screen == MenuScreen::CreateServer
            && event.state == ElementState::Pressed
            && !event.repeat
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::ArrowUp) => {
                    if self.server_create_selected > 0 {
                        self.server_create_selected -= 1;
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowDown) => {
                    if self.server_create_selected + 1 < 4 {
                        self.server_create_selected += 1;
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowLeft) => {
                    match self.server_create_selected {
                        1 => {
                            self.server_max_players = self.server_max_players.saturating_sub(1).max(1);
                        }
                        3 => {
                            self.server_mode = match self.server_mode {
                                GameMode::Ffa => GameMode::Teams,
                                GameMode::Teams => GameMode::Ffa,
                            };
                        }
                        _ => {}
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowRight)
                | PhysicalKey::Code(KeyCode::Equal)
                | PhysicalKey::Code(KeyCode::NumpadAdd) => {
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
                    return;
                }
                PhysicalKey::Code(KeyCode::Minus)
                | PhysicalKey::Code(KeyCode::NumpadSubtract) => {
                    if self.server_create_selected == 1 {
                        self.server_max_players = self.server_max_players.saturating_sub(1).max(1);
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::Enter)
                | PhysicalKey::Code(KeyCode::Space) => {
                    self.start_server();
                    return;
                }
                PhysicalKey::Code(KeyCode::Backspace) => {
                    match self.server_create_selected {
                        0 => {
                            if !self.server_name.is_empty() {
                                self.server_name.pop();
                            } else {
                                self.menu_screen = MenuScreen::Play;
                            }
                        }
                        2 => {
                            if !self.server_map.is_empty() {
                                self.server_map.pop();
                            } else {
                                self.menu_screen = MenuScreen::Play;
                            }
                        }
                        _ => {
                            self.menu_screen = MenuScreen::Play;
                        }
                    }
                    return;
                }
                _ => {}
            }
        }

        if self.app_state == AppState::Menu
            && self.menu_screen == MenuScreen::FindServer
            && event.state == ElementState::Pressed
            && !event.repeat
        {
            match event.physical_key {
                PhysicalKey::Code(KeyCode::ArrowUp) => {
                    if self.find_server_selected > 0 {
                        self.find_server_selected -= 1;
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::ArrowDown) => {
                    let max = self.find_servers.len(); // direct row index = len
                    if self.find_server_selected < max {
                        self.find_server_selected += 1;
                    }
                    return;
                }
                PhysicalKey::Code(KeyCode::KeyR) => {
                    self.scan_lan();
                    return;
                }
                PhysicalKey::Code(KeyCode::Enter)
                | PhysicalKey::Code(KeyCode::Space) => {
                    self.connect_selected_find_server();
                    return;
                }
                PhysicalKey::Code(KeyCode::Backspace) => {
                    if self.find_server_selected == self.find_servers.len() && !self.find_direct.is_empty() {
                        self.find_direct.pop();
                    } else {
                        self.menu_screen = MenuScreen::Play;
                    }
                    return;
                }
                _ => {}
            }
        }

        // Texto para campos de nombre en la pantalla de creacion.
        if self.app_state == AppState::Menu
            && self.menu_screen == MenuScreen::CreateServer
            && event.state == ElementState::Pressed
        {
            if let Some(text) = &event.text {
                let field = self.server_create_selected;
                if field == 0 || field == 2 {
                    for ch in text.chars() {
                        if !ch.is_control() {
                            if field == 0 {
                                self.server_name.push(ch);
                            } else {
                                self.server_map.push(ch);
                            }
                        }
                    }
                    return;
                }
            }
        }

        if self.app_state == AppState::Menu
            && self.menu_screen == MenuScreen::FindServer
            && event.state == ElementState::Pressed
        {
            if let Some(text) = &event.text {
                if self.find_server_selected == self.find_servers.len() {
                    for ch in text.chars() {
                        if !ch.is_control() {
                            self.find_direct.push(ch);
                        }
                    }
                    return;
                }
            }
        }

        self.input.on_key(event);

        let PhysicalKey::Code(code) = event.physical_key else {
            return;
        };
        log::info!("DEBUG tecla {code:?} {:?}", event.state);

        if event.state == ElementState::Released {
            if code == KeyCode::KeyW {
                self.sprint_latched = false;
            }
            return;
        }
        if event.repeat {
            return;
        }

        if self.dead && self.death_revive_allowed && event.state == ElementState::Pressed {
            self.revive();
            return;
        }

        match code {
            KeyCode::Escape => {
                if self.app_state == AppState::Playing {
                    self.app_state = AppState::Paused;
                    self.menu_cooldown = 0.0;
                    self.release_cursor();
                } else if self.app_state == AppState::Paused {
                    self.app_state = AppState::Playing;
                    self.menu_cooldown = 0.0;
                    self.grab_cursor();
                } else if self.grabbed {
                    self.release_cursor();
                } else {
                    event_loop.exit();
                }
            }
            KeyCode::F11 => {
                if let Some(gl_window) = &self.gl_window {
                    match gl_window.toggle_fullscreen() {
                        Ok(true) => log::info!("pantalla completa"),
                        Ok(false) => log::info!("modo ventana"),
                        Err(err) => log::warn!("no se pudo cambiar el modo de pantalla: {err}"),
                    }
                }
            }
            KeyCode::F5 => {
                self.view_mode = self.view_mode.toggled();
                self.cam_y_smooth = None;
                if self.view_mode.is_reverse() {
                    self.rev_orbit_yaw = self.camera.yaw;
                    self.rev_orbit_pitch = 0.2;
                }
                log::info!("vista: {}", self.view_mode.label());
            }
            KeyCode::KeyW => {
                let now = Instant::now();
                if let Some(last) = self.last_w_press {
                    if now.duration_since(last) <= DOUBLE_TAP_WINDOW {
                        self.sprint_latched = true;
                    }
                }
                self.last_w_press = Some(now);
            }
            // Agacharse cancela el esprint de doble toque.
            KeyCode::ShiftLeft | KeyCode::ShiftRight => self.sprint_latched = false,
            KeyCode::KeyK => {
                if self.app_state == AppState::Playing && !self.dead {
                    self.die();
                }
            }
            KeyCode::KeyF => {
                if self.app_state == AppState::Playing && !self.dead {
                    self.do_melee();
                }
            }
            KeyCode::KeyG => {
                if self.app_state == AppState::Playing && !self.dead {
                    self.throw_grenade();
                }
            }
            _ => {}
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
        let axis = |positive: KeyCode, negative: KeyCode| {
            (self.input.is_down(positive) as i32 - self.input.is_down(negative) as i32) as f32
        };
        InputCommand {
            forward: axis(KeyCode::KeyW, KeyCode::KeyS),
            strafe: axis(KeyCode::KeyD, KeyCode::KeyA),
            jump: self.input.is_down(KeyCode::Space),
            sneak: self.input.is_down(KeyCode::ShiftLeft)
                || self.input.is_down(KeyCode::ShiftRight),
            sprint: self.input.is_down(KeyCode::ControlLeft)
                || self.input.is_down(KeyCode::ControlRight)
                || self.input.is_down(KeyCode::KeyC)
                || (self.sprint_latched && self.input.is_down(KeyCode::KeyW)),
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
        }
    }



    fn render_loading(&mut self) {
        if self.grabbed { self.release_cursor(); }
        let (width, height) = self.size;
        let Some(gl_window) = self.gl_window.as_ref() else { return; };
        let Some(renderer) = self.renderer.as_mut() else { return; };
        if let Some((w, h)) = self.pending_resize.take() {
            gl_window.resize(w, h);
        }
        unsafe {
            gl_window.gl.viewport(0, 0, width as i32, height as i32);
            gl_window.gl.clear_color(0.05, 0.06, 0.08, 1.0);
            gl_window.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        let progress = (self.loading_timer / 0.6).clamp(0.0, 1.0);
        renderer.draw_loading(&gl_window.gl, width, height, progress);
    }

    fn render_menu(&mut self) {
        if self.grabbed {
            self.release_cursor();
        }
        let (width, height) = self.size;
        let Some(gl_window) = self.gl_window.as_ref() else { return; };
        let Some(renderer) = self.renderer.as_mut() else { return; };

        if let Some((w, h)) = self.pending_resize.take() {
            gl_window.resize(w, h);
        }

        unsafe {
            gl_window.gl.viewport(0, 0, width as i32, height as i32);
            gl_window.gl.clear_color(0.05, 0.06, 0.08, 1.0);
            gl_window.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }

        // Reusar el HUD del renderer para texto/botones.
        // Accedemos via renderer.hud? Renderer has hud field (pub?).
        // Renderer.hud is private. Instead draw through renderer? Need public accessor.
        // We'll add a public method on Renderer: draw_menu(gl, w, h, mouse, screen, clicked) -> chosen action.
        let action = if self.menu_screen == MenuScreen::CreateServer {
            renderer.draw_create_server(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                &mut self.server_name,
                &mut self.server_max_players,
                &mut self.server_map,
                &mut self.server_mode,
                &mut self.server_create_selected,
            )
        } else if self.menu_screen == MenuScreen::FindServer {
            renderer.draw_find_server(
                &gl_window.gl,
                width,
                height,
                self.mouse_pos,
                self.menu_clicked,
                &mut self.find_servers,
                &mut self.find_server_selected,
                &mut self.find_direct,
            )
        } else {
            renderer.draw_menu(&gl_window.gl, width, height, self.menu_time, self.mouse_pos, self.menu_screen, self.menu_clicked, &mut self.settings, &mut self.settings_selected, &mut self.settings_saved_timer)
        };
        // Consumir el clic siempre (evita que hover reactive cambios)
        self.menu_clicked = false;
        if action != MenuAction::None {
            self.menu_cooldown = 0.5;
        }

        match action {
            MenuAction::None => {}
            MenuAction::Play => { self.app_state = AppState::Loading; self.loading_timer = 0.0; }
            MenuAction::OpenPlay => { self.menu_screen = MenuScreen::Play; }
            MenuAction::OpenSettings => { self.menu_screen = MenuScreen::Settings; }
            MenuAction::Back => { if self.menu_screen == MenuScreen::FindServer { self.menu_screen = MenuScreen::Play; } else { self.menu_screen = MenuScreen::Main; } }
            MenuAction::CreateServer => {
                if self.menu_screen == MenuScreen::CreateServer {
                    self.start_server();
                } else {
                    self.menu_screen = MenuScreen::CreateServer;
                }
            }
            MenuAction::FindServer => { self.menu_screen = MenuScreen::FindServer; }
            MenuAction::Connect => { self.connect_selected_find_server(); }
            MenuAction::ScanLan => { self.scan_lan(); }
            MenuAction::Quit => { if let Some(gw)=&self.gl_window {} ; std::process::exit(0); }
        }
    }


    fn start_server(&mut self) {
        log::info!(
            "CREAR SERVIDOR: name={} max_players={} map={} mode={}",
            self.server_name, self.server_max_players, self.server_map, self.server_mode.label()
        );
        for candidate in ["target/debug/sf-server", "target/release/sf-server", "sf-server"] {
            if std::path::Path::new(candidate).exists() {
                match std::process::Command::new(candidate).spawn() {
                    Ok(_) => {
                        log::info!("servidor lanzado: {candidate}");
                        break;
                    }
                    Err(err) => log::warn!("no se pudo lanzar {candidate}: {err}"),
                }
            }
        }
        self.app_state = AppState::Loading;
        self.loading_timer = 0.0;
    }

    fn scan_lan(&mut self) {
        self.find_servers = crate::net::discover_lan(1000);
        if self.find_server_selected > self.find_servers.len() {
            self.find_server_selected = self.find_servers.len();
        }
    }

    fn connect_addr(&mut self, addr: std::net::SocketAddr) {
        match crate::net::NetClient::connect(addr) {
            Ok(nc) => {
                self.net = Some(nc);
                self.settings.recent_server = addr.to_string();
                let _ = self.settings.save();
                self.app_state = AppState::Loading;
                self.loading_timer = 0.0;
            }
            Err(e) => log::warn!("connect failed: {e}"),
        }
    }

    fn connect_selected_find_server(&mut self) {
        if self.find_server_selected < self.find_servers.len() {
            let addr = self.find_servers[self.find_server_selected].1;
            self.connect_addr(addr);
        } else if !self.find_direct.trim().is_empty() {
            if let Ok(addr) = self.find_direct.trim().parse::<std::net::SocketAddr>() {
                self.connect_addr(addr);
            }
        }
    }

    fn reset_player(&mut self) {
        let spawn = self.world.spawn();
        self.player = PlayerState::new(spawn);
        self.camera = Camera::new(self.player.eye_position(), 0.0, -4.0);
        self.camera.fov_y_deg = self.settings.fov;
        self.body_yaw = 0.0;
        self.walk_phase = 0.0;
        self.walk_amount = 0.0;
        self.slide_amount = 0.0;
        self.sprint_latched = false;
        self.cam_y_smooth = None;
        self.dead = false;
        self.death_timer = 0.0;
        self.death_revive_allowed = false;
        self.death_countdown = 3.0;
        self.death_cam_dist = 0.0;
        self.grenades.clear();
    }

    fn die(&mut self) {
        if self.dead {
            return;
        }
        self.dead = true;
        self.death_timer = 0.0;
        self.death_revive_allowed = false;
        self.death_countdown = 3.0;
        self.death_cam_dist = 0.0;
        self.player.health = 0.0;
    }

    fn revive(&mut self) {
        if !self.dead {
            return;
        }
        self.dead = false;
        self.player.health = 100.0;
        self.reset_player();
        self.death_timer = 0.0;
        self.death_revive_allowed = false;
        self.death_countdown = 3.0;
        self.death_cam_dist = 0.0;
    }

    fn do_melee(&mut self) {
        let origin = self.player.eye_position();
        let dir = self.camera.forward();
        // raycast corto contra bloques
        let mut hit = false;
        for i in 0..31 {
            let t = i as f32 / 10.0;
            let p = origin + dir * t;
            for block in &self.world.blocks {
                if p.x >= block.min.x && p.x <= block.max.x
                    && p.y >= block.min.y && p.y <= block.max.y
                    && p.z >= block.min.z && p.z <= block.max.z
                {
                    hit = true;
                    break;
                }
            }
            if hit { break; }
        }
        self.melee_flash = 0.25;
        if hit {
            self.player.health = (self.player.health - 10.0).max(0.0);
        }
        if let Some(net) = &self.net {
            net.send_melee(origin, dir);
        }
    }

    fn throw_grenade(&mut self) {
        let origin = self.player.eye_position();
        let dir = self.camera.forward();
        let id = self.next_grenade_id;
        self.next_grenade_id += 1;
        self.grenades.push(Grenade::new(id, origin, dir));
        if let Some(net) = &self.net {
            net.send_grenade(origin, dir);
        }
    }

    fn render_frame(&mut self) {
        let (frame_dt, info) = self.pump_time();
        let frame_dt = (frame_dt as f32).min(0.1);
        self.stats.update(frame_dt, info.tick);
        self.menu_cooldown = (self.menu_cooldown - frame_dt).max(0.0);

        if self.app_state == AppState::Loading {
            self.loading_timer += frame_dt;
            self.render_loading();
            if self.loading_timer > 0.6 {
                self.reset_player();
                self.app_state = AppState::Playing;
                self.menu_cooldown = 0.0;
                self.grab_cursor();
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
            self.settings_saved_timer = (self.settings_saved_timer - frame_dt).max(0.0);
            self.render_menu();
            self.voice.set_volume(self.settings.voice_volume);
            self.voice.set_threshold(self.settings.voice_threshold);
            self.voice.set_push_to_talk(self.settings.push_to_talk);
            if let Some(gl_window) = &self.gl_window {
                let _ = gl_window.swap_buffers();
            }
            self.input.take_mouse_delta();
            return;
        }

        // Física autoritativa en pasos fijos. El render usa el último estado
        // simulado; la interpolación con `alpha` llegará con la red (Paso 5).
        let input = self.build_input();
        if !self.dead {
            if input.sneak != self.dbg_sneak {
                self.dbg_sneak = input.sneak;
                log::info!(
                    "DEBUG sneak={} speed={:.2} on_ground={} sliding={} slide_timer={:.2}",
                    input.sneak,
                    self.player.horizontal_speed(),
                    self.player.on_ground,
                    self.player.sliding,
                    self.player.slide_timer
                );
            }
            if self.player.sliding != self.dbg_slide {
                self.dbg_slide = self.player.sliding;
                log::info!(
                    "DEBUG sliding={} speed={:.2} timer={:.2}",
                    self.player.sliding,
                    self.player.horizontal_speed(),
                    self.player.slide_timer
                );
            }
        }
        if self.app_state == AppState::Playing {
            if !self.dead && self.player.health <= 0.0 {
                self.die();
            }
            if self.dead {
                let dt = frame_dt;
                self.death_timer += dt;
                if self.death_timer >= 1.0 {
                    self.death_revive_allowed = true;
                }
                if self.death_revive_allowed {
                    let remaining = 3.0 - (self.death_timer - 1.0);
                    self.death_countdown = remaining.clamp(0.0, 3.0);
                } else {
                    self.death_countdown = 3.0;
                }
                if self.death_countdown <= 0.0 {
                    self.revive();
                }
            } else {
                for _ in 0..info.steps {
                    self.player.step(&self.world, &input, TICK_DT);
                }
            }
        }

        // Animación: la fase avanza con la distancia recorrida, la amplitud se
        // suaviza para que el ciclo no salte al frenar o despegar.

        if self.app_state == AppState::Playing {
            for g in &mut self.grenades {
                let was = g.exploded;
                g.step(frame_dt);
                if !was && g.exploded {
                    self.explosion_flash = 1.0;
                    self.shake_timer = 0.5;
                    self.camera_shake = 0.5;
                    let dist = (self.player.position - g.pos).length();
                    if dist <= 5.0 {
                        let dmg = 60.0 * (1.0 - dist / 5.0);
                        self.player.health = (self.player.health - dmg).max(0.0);
                    }
                }
            }
            self.grenades.retain(|g| !(g.exploded && g.flash <= 0.0));
        }
        self.melee_flash = (self.melee_flash - frame_dt * 4.0).max(0.0);
        self.explosion_flash = (self.explosion_flash - frame_dt * 2.0).max(0.0);

        let speed = self.player.horizontal_speed();
        let target_amount = if self.player.on_ground {
            (speed / WALK_SPEED).clamp(0.0, 1.35)
        } else {
            0.0
        };
        self.walk_amount += (target_amount - self.walk_amount) * (frame_dt * 10.0).clamp(0.0, 1.0);
        if self.app_state == AppState::Playing && speed > 0.05 {
            self.walk_phase = (self.walk_phase + speed * frame_dt * 3.4) % std::f32::consts::TAU;
        }
        let crouch = ((PLAYER_EYE_HEIGHT - self.player.eye_height)
            / (PLAYER_EYE_HEIGHT - PLAYER_SNEAK_EYE_HEIGHT))
            .clamp(0.0, 1.0);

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
        self.slide_amount +=
            (slide_target - self.slide_amount) * (frame_dt * 14.0).clamp(0.0, 1.0);

        // Cámara: en los ojos (con bobbing) o detrás del modelo (F5).
        let eye = self.player.eye_position();
        if self.dead {
            let forward = self.camera.forward();
            self.death_cam_dist += (6.0 - self.death_cam_dist) * (frame_dt * 3.0).clamp(0.0, 1.0);
            let pos = eye - forward * self.death_cam_dist + Vec3::Y;
            self.camera.position = pos;
            let to_player = eye - pos;
            let horiz = (to_player.x * to_player.x + to_player.z * to_player.z).sqrt();
            self.camera.pitch = to_player.y.atan2(horiz).to_degrees();
        } else {
            let forward = self.camera.forward();
            match self.view_mode {
                ViewMode::FirstPerson => {
                    let smooth_y = match self.cam_y_smooth {
                        Some(v) => v + (eye.y - v) * (frame_dt * 14.0).clamp(0.0, 1.0),
                        None => eye.y,
                    };
                    self.cam_y_smooth = Some(smooth_y);
                    let eye_smooth = Vec3::new(eye.x, smooth_y, eye.z);
                    let right = Vec3::new(-forward.z, 0.0, forward.x).normalize_or_zero();
                    let bob = right * (self.walk_phase.sin() * 0.02 * self.walk_amount)
                        + Vec3::Y * (-(self.walk_phase * 2.0).sin().abs() * 0.03 * self.walk_amount);
                    self.camera.position = eye_smooth + bob - Vec3::Y * (0.1 * self.slide_amount);
                }
                ViewMode::ThirdPersonClassic => {
                    let mut position = eye - forward * THIRD_PERSON_DISTANCE + Vec3::Y * 0.35;
                    position.y = position.y.max(0.3);
                    self.camera.position = position;
                }
                ViewMode::ThirdPersonOverShoulder => {
                    let right = Vec3::new(-forward.z, 0.0, forward.x).normalize_or_zero();
                    let mut position = eye - forward * (THIRD_PERSON_DISTANCE * 0.6) + right * 0.7 + Vec3::Y * 0.5;
                    position.y = position.y.max(0.3);
                    self.camera.position = position;
                }
                ViewMode::ThirdPersonFace => {
                    let forward = self.camera.forward();
                    let mut position = eye + forward * THIRD_PERSON_DISTANCE + Vec3::Y * 0.3;
                    position.y = position.y.max(0.3);
                    self.camera.position = position;
                }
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
            crouch,
            slide: self.slide_amount,
            first_person: self.view_mode.is_first_person(),
            health: self.player.health,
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
        // En tercera persona la mira apunta a la cabeza del jugador (igual que
        // la vista "cara"), sin seguir el pitch de la cabeza.
        if !self.dead && !self.view_mode.is_first_person() {
            let to_head = eye - self.camera.position;
            let horiz = (to_head.x * to_head.x + to_head.z * to_head.z).sqrt();
            self.camera.pitch = to_head.y.atan2(horiz).to_degrees();
        }


        let show_scoreboard = self.input.is_down(KeyCode::Tab);
        let grenade_positions: Vec<glam::Vec3> = self.grenades.iter().filter(|g| !g.exploded).map(|g| g.pos).collect();
        renderer.frame_with_combat(
            &gl_window.gl,
            width,
            height,
            &self.camera,
            &view,
            &self.stats,
            show_scoreboard,
            &self.settings,
            self.server_mode,
            &grenade_positions,
            self.melee_flash,
            self.explosion_flash,
        );

        if self.dead {
            let n = self.death_countdown.ceil().clamp(0.0, 3.0) as i32;
            renderer.draw_death_overlay(&gl_window.gl, width, height, self.death_revive_allowed, n);
        }

        let pause_action = if self.app_state == AppState::Paused {
            let action = {
                let gl = &gl_window.gl;
                renderer.draw_pause_menu(gl, width, height, self.mouse_pos, self.menu_clicked)
            };
            if action != MenuAction::None {
                self.menu_clicked = false;
            }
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

        if let Err(err) = gl_window.swap_buffers() {
            log::error!("swap_buffers: {err}");
        }

        if let Some(action) = pause_action {
            match action {
                MenuAction::Play => { self.app_state = AppState::Playing; self.grab_cursor(); }
                MenuAction::OpenSettings => { self.app_state = AppState::Menu; self.menu_screen = MenuScreen::Settings; }
                MenuAction::Back | MenuAction::Quit => { self.app_state = AppState::Menu; self.menu_screen = MenuScreen::Main; }
                _ => {}
            }
        }

        self.input.take_mouse_delta();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gl_window.is_some() {
            return;
        }

        let gl_window = match GlWindow::new(event_loop, WINDOW_TITLE, WINDOW_WIDTH, WINDOW_HEIGHT) {
            Ok(gl_window) => gl_window,
            Err(err) => {
                log::error!("{err}");
                event_loop.exit();
                return;
            }
        };

        log::info!("OpenGL: {}", gl_window.gl_version());

        let renderer = match Renderer::new(&gl_window.gl, &self.world) {
            Ok(renderer) => renderer,
            Err(err) => {
                log::error!("no se pudo inicializar el renderer: {err}");
                event_loop.exit();
                return;
            }
        };

        let size = gl_window.window.inner_size();
        self.size = (size.width, size.height);
        self.grabbed = gl_window.grab_cursor();

        event_loop.listen_device_events(DeviceEvents::Always);

        self.gl_window = Some(gl_window);
        self.renderer = Some(renderer);
        self.last_frame = Some(Instant::now());

        log::info!(
            "mundo: {} bloques — tick fijo a {TICK_HZ} Hz — WASD mover, Espacio saltar, Shift agacharse/deslizar, Ctrl/C/doble W esprintar, F5 vista, F11 pantalla completa",
            self.world.blocks.len()
        );
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                log::info!("cerrando");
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
            WindowEvent::Focused(false) => self.release_cursor(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } if !self.grabbed && self.app_state == AppState::Playing => self.grab_cursor(),
            WindowEvent::KeyboardInput { event, .. } => self.on_keyboard(event_loop, &event),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = (position.x as f32, position.y as f32);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => {
                if self.app_state == AppState::Playing && self.grabbed && !self.dead {
                    self.do_melee();
                } else if self.app_state != AppState::Playing || !self.grabbed {
                    if self.menu_cooldown <= 0.0 {
                        self.menu_clicked = true;
                    }
                }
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
        if let DeviceEvent::MouseMotion { delta } = event {
            if self.grabbed && !self.dead {
                self.camera.look_delta(
                    delta.0 as f32,
                    delta.1 as f32,
                    self.settings.mouse_sensitivity,
                );
            }
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(gl_window) = &self.gl_window {
            gl_window.window.request_redraw();
        }
    }
}
