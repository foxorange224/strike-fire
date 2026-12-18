//! Renderer del cliente.
//!
//! Orden de un frame: limpiar → cielo degradado (sin profundidad) → piso +
//! bloques (con depth test y back-face culling) → modelo del jugador (tercera
//! persona) o mano (primera persona) → postprocesado → HUD (sin profundidad).

pub mod font;
pub mod gl;
pub mod hud;
pub mod player;
pub mod post;
pub mod skin;
pub mod sky;
pub mod text_field;
pub mod texture;
pub mod world;

use glow::HasContext;
use sf_common::consts::TICK_DT;
use sf_common::protocol::{PlayerState as NetPlayerState, Team};
use sf_common::world::World;

use crate::app::ConnectionStatus;
use crate::app::DebugInfo;
use crate::app::FrameStats;
use crate::app::GameMode;
use crate::app::MenuAction;
use crate::app::MenuScreen;
use crate::chat::ChatState;
use crate::settings::{
    BindAction, MinimapEditorState, SettingId, SettingKind, Settings, SettingsCategory,
    SettingsUiState, TouchEditorState, TouchTarget, key_label,
};
use crate::touch::{TouchButtonCfg, TouchLayout, TouchSettings};
use crate::ui::{TextFieldId, TextFields};
use crate::view::Camera;
use crate::voice::{VoiceDevice, VoiceDevices};

use self::player::PlayerView;
use self::text_field::draw_text_input;

/// Acción pedida desde el mapa completo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapAction {
    None,
    ZoomIn,
    ZoomOut,
    Close,
}

/// Acción pedida desde el editor visual del minimapa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinimapEditorAction {
    None,
    Apply,
    Restore,
    Exit,
}

/// Acción pedida desde el editor visual de controles táctiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchEditorAction {
    None,
    Apply,
    Restore,
    Exit,
}

/// Acción pedida desde la pantalla de mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModsAction {
    None,
    Apply,
    Refresh,
    Back,
    /// Android sin acceso total: abrir la pantalla de ajustes de permisos.
    Permissions,
}

/// Carril de un slider de Ajustes: `(ajuste, x, ancho, rect de toque)`. La
/// app consulta el rect de toque para iniciar el arrastre con un dedo; el
/// valor se sigue recalculando con x y ancho exactos.
type SliderTrack = (SettingId, f32, f32, (f32, f32, f32, f32));

/// Datos de la tabla de TAB. La lista incluye al jugador local (el servidor
/// manda a todos); `my_id` solo sirve para resaltar su fila.
pub struct ScoreboardData<'a> {
    pub players: &'a [NetPlayerState],
    pub my_id: Option<u32>,
    pub my_name: &'a str,
    pub my_ping: u32,
    pub my_health: f32,
}

/// Lo mínimo que necesita el renderer para dibujar una granada: posición y
/// orientación. Así el render no depende de la simulación ni de `Grenade`.
#[derive(Clone, Copy, Debug)]
pub struct GrenadeVisual {
    pub pos: glam::Vec3,
    pub rot: glam::Quat,
}

/// Azul del cénit.
pub const SKY_TOP: [f32; 3] = [0.24, 0.50, 0.84];
/// Color del horizonte (también se usa como color de limpieza).
pub const SKY_HORIZON: [f32; 3] = [0.78, 0.87, 0.95];
/// Vida a partir de la cual aparece la viñeta roja; por debajo se intensifica.
pub const LOW_HEALTH_VIGNETTE: f32 = 20.0;
/// Guiñada del modelo en las vistas previas del menú: gira hacia la izquierda
/// de la pantalla y compensa el desvío lateral de la cámara.
const PREVIEW_PLAYER_YAW_DEG: f32 = -42.0;

pub struct Renderer {
    hud: hud::Hud,
    sky: sky::Sky,
    world: world::WorldRenderer,
    world_data: World,
    player: player::PlayerModel,
    post: post::PostProcess,
    grenade_shader: gl::Shader,
    grenade_vbo: glow::Buffer,
    u_vp_grenade: glow::UniformLocation,
    /// Vida que muestra la barra, acercándose poco a poco a la real.
    health_shown: f32,
    last_frame_time: f32,
    /// Slider que se está arrastrando y su última geometría. El arrastre se
    /// resuelve en `draw_menu` aunque el ratón salga del eje vertical. Cada
    /// entrada guarda además su rectángulo de toque, un poco más holgado que
    /// el carril, para que un dedo pueda iniciarlo.
    settings_slider_drag: Option<SettingId>,
    settings_slider_tracks: Vec<SliderTrack>,
    /// Última posición del ratón mientras se arrastra el mapa completo.
    map_drag_last: Option<(f32, f32)>,
    /// Arrastre y órbita independientes para el menú principal y APARIENCIA.
    preview_menu_drag: Option<(f32, f32)>,
    preview_appearance_drag: Option<(f32, f32)>,
    preview_menu_orbit: (f32, f32),
    preview_appearance_orbit: (f32, f32),
    /// Modelo temporal que muestra el aspecto seleccionado en APARIENCIA sin
    /// tocar la piel activa del juego.
    preview_player: Option<player::PlayerModel>,
    /// Pose del mod activo aplicada a las vistas previas y al jugador de
    /// muestra. La app la actualiza cada frame antes de dibujar.
    pub preview_pose: sf_common::lua::ModPose,
    /// Controles táctiles del frame (solo en pantallas táctiles). La app los
    /// rellena antes de dibujar; el HUD los pinta encima de la escena.
    pub touch_overlay: Option<crate::touch::TouchOverlay>,
}

/// Una columna de la tabla del marcador (TAB): `x`/`w` son sus límites
/// dentro del ancho útil del panel y `right` indica si el texto se alinea al
/// borde derecho (números) o a la izquierda (texto).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScoreCol {
    pub x: f32,
    pub w: f32,
    pub right: bool,
}

/// Columnas del marcador, calculadas juntas para que la cabecera y el valor
/// de cada columna compartan posición y alineación.
///
/// Antes las cabeceras se dibujaban todas a la izquierda y los números a la
/// derecha: «Bajas» se quedaba sin valor, el de Bajas caía bajo «Muertes» y
/// las muertes se pegaban al estado («2» + «Vivo» se leía «2Vivo»).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScoreColumns {
    pub name: ScoreCol,
    /// Sin equipos reales no hay columna de equipo: en FFA una columna con
    /// «FFA» en cada fila no decía nada y confundía.
    pub team: Option<ScoreCol>,
    pub kills: ScoreCol,
    pub deaths: ScoreCol,
    pub state: ScoreCol,
    pub ping: ScoreCol,
}

impl ScoreColumns {
    /// Cabeceras en orden, con su columna.
    pub(crate) fn headers(self) -> Vec<(&'static str, ScoreCol)> {
        let mut out = vec![
            ("Nombre", self.name),
            ("Bajas", self.kills),
            ("Muertes", self.deaths),
            ("Estado", self.state),
            ("Ping", self.ping),
        ];
        if let Some(team) = self.team {
            out.insert(1, ("Equipo", team));
        }
        out
    }
}

/// Reparte entre las columnas del marcador el ancho útil `inner` del panel,
/// empezando en la coordenada `origin` (borde izquierdo de la tabla).
pub(crate) fn scoreboard_columns(origin: f32, inner: f32, has_team: bool) -> ScoreColumns {
    let name_w = inner * if has_team { 0.36 } else { 0.44 };
    let team_w = if has_team { inner * 0.12 } else { 0.0 };
    let kills_w = inner * 0.10;
    let deaths_w = inner * 0.11;
    let state_w = inner * 0.15;
    let ping_w = (inner - name_w - team_w - kills_w - deaths_w - state_w).max(20.0);

    let mut x = origin;
    let name = ScoreCol {
        x,
        w: name_w,
        right: false,
    };
    x += name_w;
    let team = has_team.then(|| {
        let col = ScoreCol {
            x,
            w: team_w,
            right: false,
        };
        x += team_w;
        col
    });
    let kills = ScoreCol {
        x,
        w: kills_w,
        right: true,
    };
    x += kills_w;
    let deaths = ScoreCol {
        x,
        w: deaths_w,
        right: true,
    };
    x += deaths_w;
    let state = ScoreCol {
        x,
        w: state_w,
        right: false,
    };
    x += state_w;
    let ping = ScoreCol {
        x,
        w: ping_w,
        right: true,
    };

    ScoreColumns {
        name,
        team,
        kills,
        deaths,
        state,
        ping,
    }
}

/// Dibuja una celda con la alineación de su columna, dejando `pad` de
/// separación con la siguiente: cabecera y valor acaban en el mismo sitio.
fn score_cell(
    hud: &mut hud::Hud,
    col: ScoreCol,
    pad: f32,
    y: f32,
    pixel: f32,
    color: [f32; 4],
    text: &str,
) {
    let tw = hud.text_width(pixel, text);
    let x = if col.right {
        (col.x + col.w - pad - tw).max(col.x)
    } else {
        col.x
    };
    hud.text_shadow(x.round(), y, pixel, color, text);
}

impl Renderer {
    pub fn new(
        gl: &glow::Context,
        world: &World,
        player_skin: Option<skin::Skin>,
    ) -> Result<Self, String> {
        let hud = hud::Hud::new(gl)?;
        let sky = sky::Sky::new(gl, SKY_TOP, SKY_HORIZON)?;
        let world_renderer = world::WorldRenderer::new(gl, world)?;
        let player = player::PlayerModel::new(gl, player_skin)?;
        let post = post::PostProcess::new(gl)?;
        let grenade_shader = gl::Shader::new(
            gl,
            r#"
uniform mat4 u_vp;
attribute vec3 a_pos;
attribute vec4 a_color;
varying vec4 v_color;
void main() {
    v_color = a_color;
    gl_Position = u_vp * vec4(a_pos, 1.0);
}"#,
            r#"
varying vec4 v_color;
void main() {
    gl_FragColor = v_color;
}"#,
            &["a_pos", "a_color"],
        )?;
        let u_vp_grenade = grenade_shader.uniform(gl, "u_vp")?;
        let grenade_vbo = unsafe { gl.create_buffer()? };
        Ok(Self {
            hud,
            sky,
            world: world_renderer,
            world_data: world.clone(),
            player,
            post,
            grenade_shader,
            grenade_vbo,
            u_vp_grenade,
            health_shown: 100.0,
            last_frame_time: 0.0,
            settings_slider_drag: None,
            settings_slider_tracks: Vec::new(),
            map_drag_last: None,
            preview_menu_drag: None,
            preview_appearance_drag: None,
            preview_menu_orbit: (0.0, 0.0),
            preview_appearance_orbit: (0.0, 0.0),
            preview_player: None,
            preview_pose: sf_common::lua::ModPose::default(),
            touch_overlay: None,
        })
    }

    /// ¿Hay un slider de Ajustes bajo este punto? El toque táctil lo usa para
    /// iniciar el arrastre al pulsar, como hace el ratón con su clic.
    pub fn hit_settings_slider(&self, pos: (f32, f32)) -> bool {
        self.settings_slider_tracks
            .iter()
            .any(|(_, _, _, hit)| inside_rect(*hit, pos))
    }

    /// Cancela un arrastre del mapa si se cierra o se reabre mientras el
    /// botón sigue pulsado.
    pub fn reset_map_drag(&mut self) {
        self.map_drag_last = None;
    }

    /// Reconstruye la malla del mundo tras un cambio autoritativo de bloque.
    /// Los recursos GL anteriores se liberan para no filtrar texturas en cada
    /// cambio.
    pub fn replace_world(&mut self, gl: &glow::Context, world: &World) -> Result<(), String> {
        let rebuilt = world::WorldRenderer::new(gl, world)?;
        self.world.delete(gl);
        self.world = rebuilt;
        self.world_data = world.clone();
        Ok(())
    }

    /// Cambia la piel del jugador sin reiniciar. La app ya cargó la `Skin`
    /// (con su contexto GL) o pasa `None` para la piel procedimental.
    pub fn replace_skin(
        &mut self,
        gl: &glow::Context,
        skin: Option<skin::Skin>,
    ) -> Result<(), String> {
        self.player.replace(gl, skin)
    }

    /// Carga el modelo temporal de la vista previa de APARIENCIA. El nuevo se
    /// construye antes de liberar el anterior, así una selección inválida no
    /// deja el panel sin modelo.
    pub fn set_preview_skin(
        &mut self,
        gl: &glow::Context,
        skin: Option<skin::Skin>,
    ) -> Result<(), String> {
        let replacement = player::PlayerModel::new(gl, skin)?;
        if let Some(previous) = self.preview_player.replace(replacement) {
            previous.release(gl);
        }
        Ok(())
    }

    /// Libera el modelo temporal al salir de APARIENCIA.
    pub fn clear_preview_skin(&mut self, gl: &glow::Context) {
        if let Some(previous) = self.preview_player.take() {
            previous.release(gl);
        }
    }

    /// Vuelve a la vista de tres cuartos al entrar en APARIENCIA.
    pub fn reset_appearance_preview(&mut self) {
        self.preview_appearance_orbit = (0.0, 0.0);
        self.preview_appearance_drag = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn frame_with_combat(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        camera: &Camera,
        view: &PlayerView,
        remotes: &[PlayerView],
        stats: &FrameStats,
        show_scoreboard: bool,
        settings: &Settings,
        server_mode: GameMode,
        grenades: &[GrenadeVisual],
        melee_flash: f32,
        melee_anim: f32,
        explosion_flash: f32,
        time: f32,
        scoreboard: ScoreboardData<'_>,
        cinematic: f32,
        map_open: bool,
        reverse_view: bool,
        debug: Option<&DebugInfo>,
    ) {
        // Durante el colapso se oculta el HUD normal: quedan la escena, la
        // viñeta de muerte y el aviso de respawn.
        let hud_visible = cinematic < 0.05 && !map_open && view.death < 0.01;
        let aspect = width as f32 / height.max(1) as f32;
        let view_projection = camera.view_projection(aspect);

        // La barra de vida se acerca a la vida real con una easing exponencial:
        // al recibir daño baja rápido, al curarse sube algo más despacio.
        let dt = (time - self.last_frame_time).clamp(0.0, 0.1);
        self.last_frame_time = time;
        let target = view.health.clamp(0.0, 100.0);
        let rate = if target < self.health_shown {
            14.0
        } else {
            7.0
        };
        let blend = 1.0 - (-rate * dt).exp();
        self.health_shown += (target - self.health_shown) * blend;
        if (target - self.health_shown).abs() < 0.05 {
            self.health_shown = target;
        }

        unsafe {
            gl.viewport(0, 0, width as i32, height as i32);
            gl.clear_color(SKY_HORIZON[0], SKY_HORIZON[1], SKY_HORIZON[2], 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

            // Cielo: cubre toda la pantalla, no escribe profundidad.
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
        }
        self.sky.draw(gl);

        unsafe {
            gl.depth_mask(true);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.enable(glow::CULL_FACE);
            gl.cull_face(glow::BACK);
            gl.front_face(glow::CCW);
        }
        self.world.draw(gl, &view_projection, camera.position);

        // Sombras blob: un disco oscuro bajo cada granada. Los jugadores no
        // llevan sombra porque el círculo bajo sus pies se veía como un
        // manchón pegado al suelo. Se dibujan después del mundo (para que el
        // depth test las recorte contra paredes) y antes de los modelos. La
        // opacidad cae con la altura: opacas en el suelo y casi invisibles
        // cuando la granada vuela.
        let mut shadows: Vec<(glam::Vec3, f32, f32)> = Vec::with_capacity(grenades.len());
        for grenade in grenades {
            let pos = grenade.pos;
            let floor_y = if self.world_data.is_hole(glam::Vec2::new(pos.x, pos.z)) {
                -2.88
            } else {
                0.02
            };
            let height = (pos.y - floor_y).max(0.0);
            let alpha = (1.0 - height / 3.0).clamp(0.0, 1.0).powf(1.5);
            shadows.push((glam::Vec3::new(pos.x, floor_y, pos.z), 0.32, alpha));
        }
        self.draw_blob_shadows(gl, &view_projection, &shadows);

        // Las granadas se dibujan con el mundo, antes de la mano: la mano se
        // pinta sin profundidad y, si las granadas fueran después, se verían a
        // través de las paredes.
        self.draw_grenades(gl, &view_projection, grenades);

        // Jugadores remotos: mismo modelo, con profundidad y culling activos.
        for remote in remotes {
            self.player.draw(gl, &view_projection, remote, time);
        }

        if view.first_person {
            // La mano se dibuja encima del mundo (como en cualquier FPS): si
            // estuviera en profundidad, una pared pegada la taparía.
            unsafe { gl.disable(glow::DEPTH_TEST) };
            self.player.draw_hand(
                gl,
                &view_projection,
                camera,
                view.walk_phase,
                view.walk_amount,
                view.crouch,
                melee_anim,
                time,
                cinematic,
                view.death,
            );
        } else {
            self.player.draw(gl, &view_projection, view, time);
        }

        // Postprocesado de la escena (tinte + viñeta) antes del HUD.
        self.post.draw(gl);

        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            // El HUD usa alphas (crosshair, sombras, barras): sin blend se
            // dibujarían opacos y el estado dependería del frame anterior.
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        if hud_visible {
            self.draw_hud(
                gl,
                width,
                height,
                stats,
                view,
                melee_flash,
                settings.show_fps,
                debug,
            );
        }
        unsafe {
            gl.disable(glow::BLEND);
        }

        // Flash de explosion. En modo cine también se oculta: si no, el
        // overlay blanco rompería la captura limpia de F1.
        if explosion_flash > 0.0 && hud_visible {
            unsafe {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            }
            self.hud.begin(width as f32, height as f32);
            self.hud.rect(
                0.0,
                0.0,
                width as f32,
                height as f32,
                [1.0, 1.0, 1.0, explosion_flash * 0.7],
            );
            let _ = self.hud.draw(gl);
            unsafe {
                gl.disable(glow::BLEND);
            }
        }

        // Minimapa: se dibuja despues del HUD, usando world y posicion/yaw del jugador.
        if hud_visible {
            self.draw_minimap(gl, width, height, view, settings, server_mode, reverse_view);
        }

        // Viñeta roja radial cuando la vida es baja. El shader difumina el
        // borde; antes eran cuatro tiras rectangulares con corte visible.
        if hud_visible && view.health <= LOW_HEALTH_VIGNETTE {
            let intensity =
                ((LOW_HEALTH_VIGNETTE - view.health) / LOW_HEALTH_VIGNETTE).clamp(0.0, 1.0);
            self.post.draw_health_vignette(gl, intensity);
        }

        // La muerte cierra la pantalla con una viñeta oscura. Se aplica por
        // encima del HUD (ya oculto) y por debajo del aviso de respawn.
        if view.death > 0.001 && cinematic < 0.05 && !map_open {
            self.post.draw_death_vignette(gl, view.death);
        }

        if show_scoreboard && hud_visible {
            self.draw_scoreboard(gl, width, height, &scoreboard);
        }
    }

    pub fn draw_blob_shadows(
        &mut self,
        gl: &glow::Context,
        view_projection: &glam::Mat4,
        shadows: &[(glam::Vec3, f32, f32)],
    ) {
        if shadows.is_empty() {
            return;
        }
        let mut verts: Vec<f32> = Vec::new();
        const SEGMENTS: usize = 14;
        let center_color = [0.06, 0.07, 0.06];
        let edge_color = [0.52, 0.56, 0.50];
        for (pos, radius, alpha) in shadows {
            let center = [pos.x, pos.y, pos.z];
            for i in 0..SEGMENTS {
                let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let b = (i + 1) as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let pa = [pos.x + a.cos() * radius, pos.y, pos.z + a.sin() * radius];
                let pb = [pos.x + b.cos() * radius, pos.y, pos.z + b.sin() * radius];
                // La cara debe mirar a +Y para verse desde arriba y quedar
                // culled cuando la cámara mira desde debajo del suelo.
                for (v, c) in [(center, center_color), (pb, edge_color), (pa, edge_color)] {
                    verts.extend_from_slice(&v);
                    verts.extend_from_slice(&[c[0], c[1], c[2], *alpha]);
                }
            }
        }
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.grenade_shader.bind(gl);
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_vp_grenade),
                false,
                &view_projection.to_cols_array(),
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.grenade_vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&verts),
                glow::DYNAMIC_DRAW,
            );
            let stride = 7 * 4;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, stride, 12);
            gl.draw_arrays(glow::TRIANGLES, 0, (verts.len() / 7) as i32);
            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.disable(glow::BLEND);
        }
    }

    pub fn draw_grenades(
        &mut self,
        gl: &glow::Context,
        view_projection: &glam::Mat4,
        grenades: &[GrenadeVisual],
    ) {
        if grenades.is_empty() {
            return;
        }
        // Cilindro de 12 caras: el giro se nota en los bordes y las tapas, y
        // sigue siendo barato para OpenGL ES 2.0. La altura coincide con el
        // collider (`Grenade::HEIGHT`).
        const SIDES: usize = 12;
        let radius = 0.14_f32;
        let half_height = 0.20_f32;
        let light = glam::Vec3::new(0.38, 0.82, 0.42).normalize();
        let base_color = [0.16, 0.68, 0.25];
        let mut verts: Vec<f32> = Vec::new();
        let mut push = |pos: glam::Vec3, color: [f32; 3]| {
            verts.extend_from_slice(&pos.to_array());
            verts.extend_from_slice(&[color[0], color[1], color[2], 1.0]);
        };
        let ring =
            |angle: f32, y: f32| glam::Vec3::new(angle.cos() * radius, y, angle.sin() * radius);
        for grenade in grenades {
            let center = grenade.pos;
            let rot = grenade.rot;
            let world = |local: glam::Vec3| center + rot * local;
            for i in 0..SIDES {
                let a0 = i as f32 / SIDES as f32 * std::f32::consts::TAU;
                let a1 = (i + 1) as f32 / SIDES as f32 * std::f32::consts::TAU;
                let mid = (a0 + a1) * 0.5;
                let normal = rot * glam::Vec3::new(mid.cos(), 0.0, mid.sin());
                let shade = 0.55 + 0.45 * normal.dot(light).max(0.0);
                let color = [
                    base_color[0] * shade,
                    base_color[1] * shade,
                    base_color[2] * shade,
                ];
                let b0 = world(ring(a0, -half_height));
                let t0 = world(ring(a0, half_height));
                let b1 = world(ring(a1, -half_height));
                let t1 = world(ring(a1, half_height));
                push(b0, color);
                push(t0, color);
                push(t1, color);
                push(b0, color);
                push(t1, color);
                push(b1, color);
            }
            // Tapas. El orden de los vértices deja la normal hacia fuera para
            // que el culling no las elimine.
            let top_color = [
                base_color[0] * 1.05,
                base_color[1] * 1.05,
                base_color[2] * 1.05,
            ];
            let bottom_color = [
                base_color[0] * 0.55,
                base_color[1] * 0.55,
                base_color[2] * 0.55,
            ];
            let top_center = world(glam::Vec3::Y * half_height);
            let bottom_center = world(glam::Vec3::NEG_Y * half_height);
            for i in 0..SIDES {
                let a0 = i as f32 / SIDES as f32 * std::f32::consts::TAU;
                let a1 = (i + 1) as f32 / SIDES as f32 * std::f32::consts::TAU;
                let t0 = world(ring(a0, half_height));
                let t1 = world(ring(a1, half_height));
                push(top_center, top_color);
                push(t1, top_color);
                push(t0, top_color);
                let b0 = world(ring(a0, -half_height));
                let b1 = world(ring(a1, -half_height));
                push(bottom_center, bottom_color);
                push(b0, bottom_color);
                push(b1, bottom_color);
            }
        }
        unsafe {
            self.grenade_shader.bind(gl);
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_vp_grenade),
                false,
                &view_projection.to_cols_array(),
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.grenade_vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&verts),
                glow::DYNAMIC_DRAW,
            );
            let stride = 7 * 4;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, stride, 12);
            gl.draw_arrays(glow::TRIANGLES, 0, (verts.len() / 7) as i32);
            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    /// Fondo del menú: el mundo de pruebas renderizado en vivo con una cámara
    /// que orbita despacio. No dibuja HUD; los menús pintan sus paneles encima.
    pub fn draw_menu_background(&mut self, gl: &glow::Context, width: u32, height: u32, time: f32) {
        if width == 0 || height == 0 {
            return;
        }
        let aspect = width as f32 / height as f32;
        let center = glam::Vec3::new(0.0, 0.9, 2.0);
        let angle = time * 0.075;
        let radius = 16.0;
        let eye = glam::Vec3::new(
            center.x + angle.sin() * radius,
            7.2 + (time * 0.11).sin() * 1.2,
            center.z + angle.cos() * radius,
        );
        let dir = (center - eye).normalize_or_zero();
        let yaw = (-dir.x).atan2(-dir.z).to_degrees();
        let pitch = dir.y.asin().to_degrees();
        let camera = Camera::new(eye, yaw, pitch);
        let view_projection = camera.view_projection(aspect);

        unsafe {
            gl.viewport(0, 0, width as i32, height as i32);
            gl.clear_color(SKY_HORIZON[0], SKY_HORIZON[1], SKY_HORIZON[2], 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
        }
        self.sky.draw(gl);
        unsafe {
            gl.depth_mask(true);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.enable(glow::CULL_FACE);
            gl.cull_face(glow::BACK);
            gl.front_face(glow::CCW);
        }
        self.world.draw(gl, &view_projection, camera.position);

        // Un jugador de muestra en el spawn: da escala y vida al fondo sin
        // depender de una partida en curso. Sin sombra blob: el círculo bajo
        // los pies del jugador se veía como un manchón pegado al suelo.
        let spawn = self.world_data.spawn();
        let model = PlayerView {
            feet: spawn,
            yaw_deg: -35.0,
            body_yaw_deg: -35.0,
            pitch_deg: 0.0,
            walk_phase: time * 0.8,
            walk_amount: 0.0,
            move_forward: 0.0,
            move_side: 0.0,
            crouch: 0.0,
            slide: 0.0,
            first_person: false,
            air: 0.0,
            melee: 0.0,
            health: 100.0,
            death: 0.0,
            ragdoll: None,
            mod_pose: self.preview_pose,
        };
        self.player.draw(gl, &view_projection, &model, time);
        unsafe {
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::DEPTH_TEST);
        }
    }

    /// Pinta el jugador sobre una pequeña plataforma dentro del rectángulo
    /// indicado. Se usa en la vista previa del menú principal y en APARIENCIA.
    /// Recorta el viewport para no tocar el resto de la escena.
    fn draw_preview_panel(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        rect: (f32, f32, f32, f32),
        time: f32,
        orbit: (f32, f32),
    ) {
        let (rx, ry, rw, rh) = rect;
        if rw < 4.0 || rh < 4.0 || width == 0 || height == 0 {
            return;
        }
        let x = rx.round().clamp(0.0, width as f32 - 1.0) as i32;
        let y = ry.round().clamp(0.0, height as f32 - 1.0) as i32;
        let w = rw.round().max(1.0).min(width as f32 - x as f32) as i32;
        let h = rh.round().max(1.0).min(height as f32 - y as f32) as i32;
        let vx = x;
        let vy = height as i32 - (y + h);

        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(vx, vy, w, h);
            gl.viewport(vx, vy, w, h);
            gl.clear_color(0.035, 0.045, 0.075, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::DEPTH_TEST);
        }

        // Cámara de tres cuartos sobre el jugador. El arrastre orbita alrededor
        // del modelo, pero el marco y la plataforma siguen fijos en pantalla.
        let target = glam::Vec3::new(0.0, 0.92, 0.0);
        let base_offset = glam::Vec3::new(0.78, 0.38, -3.35);
        let radius = base_offset.length();
        let base_azimuth = base_offset.x.atan2(-base_offset.z);
        let base_elevation = (base_offset.y / radius).asin();
        let azimuth = base_azimuth + orbit.0;
        let elevation = (base_elevation + orbit.1).clamp(-0.55, 0.85);
        let camera_pos = target
            + glam::Vec3::new(
                radius * elevation.cos() * azimuth.sin(),
                radius * elevation.sin(),
                -radius * elevation.cos() * azimuth.cos(),
            );
        let mut camera = Camera::new(camera_pos, 0.0, 0.0);
        camera.fov_y_deg = 36.0;
        let dir = (target - camera.position).normalize_or_zero();
        camera.yaw = (-dir.x).atan2(-dir.z).to_degrees();
        camera.pitch = dir.y.asin().to_degrees();
        let aspect = w as f32 / h as f32;
        let view_projection = camera.view_projection(aspect);

        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.disable(glow::CULL_FACE);
        }

        // Plataforma: disco oscuro con borde más claro, sin textura. Si la
        // cámara está por debajo del plano no se dibuja nada: antes el disco
        // se veía como un círculo flotando bajo el personaje.
        if camera.position.y >= 0.0 {
            let mut verts: Vec<f32> = Vec::new();
            const SEGMENTS: usize = 28;
            let center = [0.0_f32, 0.0, 0.0];
            let center_color = [0.075, 0.09, 0.12];
            let edge_color = [0.22, 0.27, 0.35];
            for i in 0..SEGMENTS {
                let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let b = (i + 1) as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let pa = [a.cos() * 0.66, 0.0, a.sin() * 0.66];
                let pb = [b.cos() * 0.66, 0.0, b.sin() * 0.66];
                // Orden inverso al antiguo: la cara superior debe mirar a +Y
                // para ser visible desde arriba y quedar culled desde abajo.
                for (v, c) in [(center, center_color), (pb, edge_color), (pa, edge_color)] {
                    verts.extend_from_slice(&v);
                    verts.extend_from_slice(&[c[0], c[1], c[2], 1.0]);
                }
            }
            // Canto de la plataforma, para que no parezca una pegatina.
            let side_color = [0.05, 0.06, 0.09];
            for i in 0..SEGMENTS {
                let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let b = (i + 1) as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
                let (ca, sa) = (a.cos() * 0.66, a.sin() * 0.66);
                let (cb, sb) = (b.cos() * 0.66, b.sin() * 0.66);
                let top_a = [ca, 0.0, sa];
                let top_b = [cb, 0.0, sb];
                let bot_a = [ca, -0.07, sa];
                let bot_b = [cb, -0.07, sb];
                for (v, c) in [
                    (top_a, edge_color),
                    (top_b, edge_color),
                    (bot_a, side_color),
                    (top_b, edge_color),
                    (bot_b, side_color),
                    (bot_a, side_color),
                ] {
                    verts.extend_from_slice(&v);
                    verts.extend_from_slice(&[c[0], c[1], c[2], 1.0]);
                }
            }
            unsafe {
                self.grenade_shader.bind(gl);
                gl.uniform_matrix_4_f32_slice(
                    Some(&self.u_vp_grenade),
                    false,
                    &view_projection.to_cols_array(),
                );
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.grenade_vbo));
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    bytemuck::cast_slice(&verts),
                    glow::DYNAMIC_DRAW,
                );
                let stride = 7 * 4;
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, stride, 12);
                gl.draw_arrays(glow::TRIANGLES, 0, (verts.len() / 7) as i32);
                gl.disable_vertex_attrib_array(0);
                gl.disable_vertex_attrib_array(1);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
            }
        }

        let model = PlayerView {
            feet: glam::Vec3::new(0.0, 0.01, 0.0),
            yaw_deg: PREVIEW_PLAYER_YAW_DEG,
            body_yaw_deg: PREVIEW_PLAYER_YAW_DEG,
            pitch_deg: 0.0,
            walk_phase: 0.0,
            walk_amount: 0.0,
            move_forward: 0.0,
            move_side: 0.0,
            crouch: 0.0,
            slide: 0.0,
            first_person: false,
            air: 0.0,
            melee: 0.0,
            health: 100.0,
            death: 0.0,
            ragdoll: None,
            mod_pose: self.preview_pose,
        };
        let player = self.preview_player.as_ref().unwrap_or(&self.player);
        player.draw(gl, &view_projection, &model, time);

        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::SCISSOR_TEST);
            gl.viewport(0, 0, width as i32, height as i32);
        }
    }

    /// Actualiza la órbita de una vista previa al arrastrar sobre el modelo.
    /// El marco no se mueve: solo cambia el ángulo desde el que se mira. Cada
    /// pantalla pasa su propio estado de arrastre y órbita.
    fn update_preview_orbit(
        rect: (f32, f32, f32, f32),
        mouse: (f32, f32),
        clicked: bool,
        mouse_down: bool,
        drag: &mut Option<(f32, f32)>,
        orbit: &mut (f32, f32),
    ) {
        let inside = mouse.0 >= rect.0
            && mouse.0 <= rect.0 + rect.2
            && mouse.1 >= rect.1
            && mouse.1 <= rect.1 + rect.3;
        if clicked && inside {
            *drag = Some(mouse);
        }
        let Some(last) = *drag else {
            return;
        };
        if !mouse_down {
            *drag = None;
            return;
        }
        let dx = mouse.0 - last.0;
        let dy = mouse.1 - last.1;
        // El modelo sigue al ratón: arrastrar a la derecha gira la vista a la
        // derecha, y hacia abajo la inclina en el mismo sentido.
        orbit.0 += dx * 0.012;
        orbit.1 = (orbit.1 + dy * 0.008).clamp(-0.65, 0.74);
        *drag = Some(mouse);
    }

    /// Vista previa fija del jugador en el menú principal. El modelo se puede
    /// girar arrastrando dentro del marco.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_menu_preview(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        time: f32,
        mouse: (f32, f32),
        clicked: bool,
        mouse_down: bool,
    ) {
        let rect = menu_preview_rect(width, height);
        Self::update_preview_orbit(
            rect,
            mouse,
            clicked,
            mouse_down,
            &mut self.preview_menu_drag,
            &mut self.preview_menu_orbit,
        );
        self.draw_preview_panel(gl, width, height, rect, time, self.preview_menu_orbit);
    }

    /// Vista previa grande de APARIENCIA. Usa el mismo panel que el menú y
    /// también permite girar el modelo arrastrando.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_appearance_preview(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        time: f32,
        mouse: (f32, f32),
        clicked: bool,
        mouse_down: bool,
    ) {
        let rect = appearance_preview_rect(width, height);
        Self::update_preview_orbit(
            rect,
            mouse,
            clicked,
            mouse_down,
            &mut self.preview_appearance_drag,
            &mut self.preview_appearance_orbit,
        );
        self.draw_preview_panel(gl, width, height, rect, time, self.preview_appearance_orbit);
    }

    /// Limpia la pantalla con un fondo oscuro. Ajustes lo usa en vez de la
    /// escena 3D del menú principal: no tiene sentido animar el mundo detrás
    /// de una pantalla de configuración y así no consume GPU.
    pub fn draw_dark_background(&self, gl: &glow::Context, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        unsafe {
            gl.viewport(0, 0, width as i32, height as i32);
            gl.clear_color(0.02, 0.03, 0.055, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_menu(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        time: f32,
        mouse: (f32, f32),
        screen: MenuScreen,
        clicked: bool,
        mouse_down: bool,
        settings: &mut Settings,
        ui: &mut SettingsUiState,
        rebinding: Option<usize>,
        text_fields: &mut TextFields,
        devices: &VoiceDevices,
        voice_status: &str,
        mic_level: f32,
        gamepad_name: Option<&str>,
    ) -> MenuAction {
        // La geometría de los campos se renueva cada frame; un clic usa la del
        // frame anterior, que es exactamente lo que el jugador está viendo.
        text_fields.clear_layouts();

        let mut slider_drag = self.settings_slider_drag;
        if let Some(id) = slider_drag {
            if mouse_down {
                if let Some((_, tx, tw, _)) = self
                    .settings_slider_tracks
                    .iter()
                    .find(|(sid, _, _, _)| *sid == id)
                    .copied()
                {
                    settings.set_fraction(id, ((mouse.0 - tx) / tw.max(1.0)).clamp(0.0, 1.0));
                }
            } else {
                // El valor solo se guardaba al empezar el arrastre; si el
                // jugador soltaba en otra posición, el settings.json se
                // quedaba con el valor del primer clic.
                let _ = crate::settings::save(settings);
                ui.saved_timer = 2.0;
                slider_drag = None;
            }
        }
        let mut slider_tracks: Vec<SliderTrack> = Vec::new();

        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let mpx = hud::text_scale_from(px);
        let (w, h) = (width as f32, height as f32);
        let cx = (w * 0.5).round();
        let settings_screen = screen == MenuScreen::Settings;
        let left_layout = matches!(screen, MenuScreen::Main | MenuScreen::Play);

        let panel_w = (w * 0.46).min(470.0 * px).max(270.0 * px);
        let panel_pad = (w * 0.045).max(16.0 * px);
        let panel_x = 0.0;
        let title_x = panel_x + panel_pad;

        if settings_screen {
            // Fondo oscuro tipo pausa: Ajustes no dibuja la escena 3D.
            hud.rect(0.0, 0.0, w, h, [0.02, 0.03, 0.055, 0.96]);
            hud.rect(0.0, 0.0, w, 2.0 * px, [0.28, 0.42, 0.68, 0.7]);
        } else if left_layout {
            hud.rect(panel_x, 0.0, panel_w, h, [0.055, 0.06, 0.075, 0.92]);
            let stripes = 18usize;
            for i in 0..stripes {
                let a = if i % 2 == 0 { 0.035 } else { 0.015 };
                hud.rect(
                    panel_x,
                    i as f32 / stripes as f32 * h,
                    panel_w,
                    (h / stripes as f32).ceil(),
                    [0.32, 0.3, 0.26, a],
                );
            }
            hud.rect(
                panel_x + panel_w - 2.0 * px,
                0.0,
                2.0 * px,
                h,
                [0.85, 0.78, 0.58, 0.65],
            );
            let pulse = 0.55 + (time * 1.2).sin() * 0.15;
            hud.rect(panel_x, 0.0, panel_w, 2.0 * px, [0.95, 0.86, 0.55, pulse]);
            hud.rect(panel_x, 0.0, panel_w, h, [0.0, 0.0, 0.0, 0.18]);
        } else {
            hud.rect(0.0, 0.0, w, h, [0.02, 0.03, 0.06, 0.78]);
        }

        let title = match screen {
            MenuScreen::Settings => "Ajustes",
            _ => "Strike Fire",
        };
        // En ventanas bajas el menú principal se compacta: título más pequeño
        // y bloques medidos desde arriba, en vez de porcentajes que se pisan.
        let main_compact = screen == MenuScreen::Main && h < 350.0;
        let title_px = if main_compact {
            (mpx * 1.5)
                .round()
                .min(hud.text_pixel_to_fit((panel_w - panel_pad * 2.0).max(1.0), title))
                .max(1.0)
        } else if left_layout {
            // También en MULTIJUGADOR: el título comparte el panel estrecho
            // del menú y no debe salirse de él en ventanas pequeñas.
            (mpx * 2.0)
                .min(hud.text_pixel_to_fit((panel_w - panel_pad * 2.0).max(1.0), title))
                .max(1.0)
        } else {
            mpx * 2.0
        };
        let left_title_y = if main_compact {
            (10.0 * px).round()
        } else {
            (h * 0.085).round()
        };
        let left_subtitle_y = (left_title_y + title_px * 8.5).round();
        let main_field_y = if main_compact {
            (left_subtitle_y + 7.0 * px + 5.0 * px).round()
        } else {
            (h * 0.205).round()
        };
        // La pila de botones del menú principal empieza bajo la ayuda del campo
        // de nombre; así nunca invade el título ni el apodo.
        let main_buttons_y = (main_field_y + 12.0 * mpx + 7.0 * px + 7.0 * px).round();
        if settings_screen {
            centered_shadow(hud, cx, h * 0.075, title_px, [0.9, 0.95, 1.0, 1.0], title);
            if ui.saved_timer > 0.0 && h >= 420.0 {
                centered_shadow(
                    hud,
                    cx,
                    (h * 0.075 + title_px * 9.0).round(),
                    mpx,
                    [0.3, 0.9, 0.4, 1.0],
                    "Ajustes guardados",
                );
            }
        } else if left_layout {
            hud.text_shadow(
                title_x.round(),
                left_title_y,
                title_px,
                [0.95, 0.93, 0.82, 1.0],
                title,
            );
            let subtitle = "Un shooter de bloques";
            let sub_px = hud
                .text_pixel_to_fit((panel_w - panel_pad * 2.0).max(1.0), subtitle)
                .min(px);
            hud.text_shadow(
                title_x.round(),
                left_subtitle_y,
                sub_px,
                [0.72, 0.75, 0.8, 1.0],
                subtitle,
            );
        } else {
            centered_shadow(hud, cx, h * 0.16, title_px, [0.9, 0.95, 1.0, 1.0], title);
        }

        let mut action = MenuAction::None;
        let btn_w = if left_layout {
            (panel_w - panel_pad * 2.0).min(360.0 * px).max(170.0 * px)
        } else {
            260.0 * px
        };
        let (btn_h, gap) = if main_compact {
            // Cinco botones tienen que caber entre el apodo y la versión: se
            // reparte el alto disponible en vez de usar una altura fija.
            let gap = 6.0 * px;
            let bottom = (h - 18.0 * px - 6.0 * px).max(main_buttons_y + gap);
            let height = ((bottom - main_buttons_y - gap * 4.0) / 5.0)
                .floor()
                .clamp(18.0 * px, 30.0 * px);
            (height, gap)
        } else if screen == MenuScreen::Main {
            // Con cinco botones, en ventanas bajas hay que reducir algo la
            // altura para que no choquen con la versión del pie.
            ((h * 0.075).clamp(30.0 * px, 40.0 * px), 16.0 * px)
        } else {
            (40.0 * px, 16.0 * px)
        };

        if screen == MenuScreen::Main {
            let shown_empty = text_fields.get(TextFieldId::Nickname).is_empty();
            let label = "Nombre:";
            let label_px =
                mpx.min(hud.text_pixel_to_fit((panel_w - panel_pad * 2.0).max(1.0), label));
            let field_y = main_field_y;
            hud.text_shadow(
                title_x.round(),
                field_y,
                label_px,
                [0.72, 0.76, 0.84, 1.0],
                label,
            );
            let field_x = title_x + hud.text_width(label_px, "Nombre: ");
            let field_w = (panel_w - panel_pad - field_x).max(40.0);
            let focused = text_fields.focused() == Some(TextFieldId::Nickname);
            let input = text_fields.get_mut(TextFieldId::Nickname);
            draw_text_input(
                hud,
                input,
                field_x,
                field_y,
                field_w,
                mpx,
                focused,
                [1.0, 0.9, 0.55, 1.0],
                if shown_empty { "Jugador" } else { "" },
            );
            hud.rect(
                title_x.round(),
                (field_y + 9.0 * mpx).round(),
                (panel_w - panel_pad * 2.0).max(1.0),
                px.max(1.0),
                [0.85, 0.78, 0.58, 0.7],
            );
            let hint = "Escribe para cambiar tu nombre";
            let hint_px = hud
                .text_pixel_to_fit((panel_w - panel_pad * 2.0).max(1.0), hint)
                .min(px);
            hud.text_shadow(
                title_x.round(),
                (field_y + 12.0 * mpx).round(),
                hint_px,
                [0.62, 0.66, 0.72, 1.0],
                hint,
            );
        }

        if settings_screen {
            // Dos columnas: categorías a la izquierda, panel desplazable a la
            // derecha. El botón VOLVER queda anclado abajo.
            let back_y = (h - 12.0 * px - btn_h).max(0.0);
            let top = (h * 0.20).round();
            let bottom = (back_y - 8.0 * px).max(top + 60.0);
            let margin = (w * 0.045).max(12.0 * px);
            let left_w = (210.0 * px).min((w * 0.26).max(130.0 * px));
            let left_x = margin;
            let right_x = left_x + left_w + 12.0 * px;
            let right_w = (w - margin - right_x).max(150.0 * px);

            let cat_gap = 6.0 * px;
            let cat_count = SettingsCategory::ALL.len() as f32;
            let cat_h = (((bottom - top) - cat_gap * (cat_count - 1.0)) / cat_count)
                .min(38.0 * px)
                .max(18.0);
            for (i, category) in SettingsCategory::ALL.iter().enumerate() {
                let cy = top + i as f32 * (cat_h + cat_gap);
                if cy + cat_h > bottom + 1.0 {
                    break;
                }
                let hover = mouse.0 >= left_x
                    && mouse.0 <= left_x + left_w
                    && mouse.1 >= cy
                    && mouse.1 <= cy + cat_h;
                let selected = ui.category == *category;
                let bg = if selected {
                    [0.22, 0.36, 0.58, 0.96]
                } else if hover {
                    [0.14, 0.20, 0.30, 0.92]
                } else {
                    [0.08, 0.11, 0.16, 0.9]
                };
                hud.rect(left_x, cy, left_w, cat_h, bg);
                if selected {
                    hud.rect(left_x, cy, 3.0 * px, cat_h, [0.55, 0.75, 1.0, 0.95]);
                }
                let label_px = mpx.min(hud.text_pixel_to_fit(left_w - 16.0 * px, category.label()));
                hud.text_shadow(
                    left_x + 10.0 * px,
                    (cy + cat_h * 0.5 - 3.5 * label_px).round(),
                    label_px,
                    [0.9, 0.95, 1.0, 1.0],
                    category.label(),
                );
                if clicked && hover {
                    ui.select_category(*category);
                }
            }

            hud.rect(
                right_x,
                top,
                right_w,
                bottom - top,
                [0.06, 0.08, 0.12, 0.94],
            );
            hud.rect(right_x, top, right_w, 2.0 * px, [0.32, 0.48, 0.74, 0.8]);
            let pad = 10.0 * px;
            let list_x = right_x + pad;
            let list_w = (right_w - pad * 2.0).max(40.0);
            let list_top = top + pad;
            let footer_h = if ui.category == SettingsCategory::Voice {
                36.0 * px
            } else if ui.category == SettingsCategory::PhysicalControls {
                // Pie con el mando conectado: dice de un vistazo si el
                // juego lo está viendo o si aún no hay nada enchufado.
                16.0 * px
            } else {
                0.0
            };
            let list_bottom = (bottom - pad - footer_h).max(list_top + 1.0);
            let rows = ui.rows().max(1);
            let row_gap = 6.0 * px;
            let row_h =
                (((list_bottom - list_top) / rows as f32) - row_gap).clamp(24.0 * px, 58.0 * px);
            let content_h = rows as f32 * (row_h + row_gap) - row_gap;
            let max_scroll = (content_h - (list_bottom - list_top)).max(0.0);
            ui.scroll = ui.scroll.clamp(0.0, max_scroll);
            // Al navegar con el teclado, la fila seleccionada debe seguir
            // visible aunque el panel esté desplazado.
            let sel_top = list_top + ui.selected as f32 * (row_h + row_gap);
            if sel_top - ui.scroll < list_top {
                ui.scroll = sel_top - list_top;
            } else if sel_top - ui.scroll + row_h > list_bottom {
                ui.scroll = sel_top + row_h - list_bottom;
            }
            ui.scroll = ui.scroll.clamp(0.0, max_scroll);
            let scroll = ui.scroll;
            let row_x = list_x;
            let row_w = list_w;

            let adjust =
                |id: SettingId, delta: i32, settings: &mut Settings| -> Option<MenuAction> {
                    match id.kind() {
                        SettingKind::InputDevice | SettingKind::OutputDevice => {
                            let (list, current) = if matches!(id, SettingId::VoiceInput) {
                                (&devices.inputs, settings.voice_input_id.clone())
                            } else {
                                (&devices.outputs, settings.voice_output_id.clone())
                            };
                            let next = cycle_device(list, &current, delta);
                            if matches!(id, SettingId::VoiceInput) {
                                settings.voice_input_id = next;
                            } else {
                                settings.voice_output_id = next;
                            }
                        }
                        SettingKind::KeyBind(action_bind) => {
                            return Some(MenuAction::Rebind(bind_index(action_bind)));
                        }
                        _ => settings.adjust(id, delta),
                    }
                    settings.validate();
                    let _ = crate::settings::save(settings);
                    None
                };

            // Opciones normales de la categoría. En "Controles físicos" van
            // encima de las filas de reasignación, que se dibujan después.
            for (i, id) in ui.category.settings().iter().enumerate() {
                let ry = list_top + i as f32 * (row_h + row_gap) - scroll;
                if ry < list_top - 1.0 || ry + row_h > list_bottom + 1.0 {
                    continue;
                }
                let hover = mouse.0 >= row_x
                    && mouse.0 <= row_x + row_w
                    && mouse.1 >= ry
                    && mouse.1 <= ry + row_h;
                let selected = ui.selected == i;
                let bg = if selected {
                    [0.22, 0.36, 0.58, 0.94]
                } else if hover {
                    [0.13, 0.19, 0.29, 0.9]
                } else {
                    [0.09, 0.12, 0.18, 0.88]
                };
                hud.rect(row_x, ry, row_w, row_h, bg);

                let btn_sz = (26.0 * px).min(row_h * 0.62).max(14.0);
                // Solo los ajustes que se incrementan/decrementan llevan
                // steppers. El nombre se edita en su campo y las teclas se
                // cambian haciendo clic en el valor.
                let steppers = !matches!(
                    id.kind(),
                    SettingKind::Text | SettingKind::KeyBind(_) | SettingKind::Action
                );
                let plus_x = row_x + row_w - 8.0 * px - btn_sz;
                let minus_x = plus_x - btn_sz - 5.0 * px;
                let (val_x, value_w) = if steppers {
                    let value_w = (120.0 * px).min(row_w * 0.34);
                    (
                        (minus_x - value_w - 6.0 * px).max(row_x + 8.0 * px),
                        value_w,
                    )
                } else {
                    // La fila de acción necesita más espacio para su
                    // etiqueta larga; el botón sigue siendo holgado.
                    let label_share = if matches!(id.kind(), SettingKind::Action) {
                        0.55
                    } else {
                        0.48
                    };
                    let val_x = row_x + row_w * label_share;
                    (val_x, (row_x + row_w - 8.0 * px - val_x).max(40.0))
                };
                let label_room = (val_x - row_x - 16.0 * px).max(20.0);
                let label_px = mpx.min(hud.text_pixel_to_fit(label_room, id.label()));
                hud.text_shadow(
                    row_x + 10.0 * px,
                    (ry + 6.0 * px).round(),
                    label_px,
                    [0.92, 0.96, 1.0, 1.0],
                    id.label(),
                );
                let desc = id.description();
                let desc_px = px.min(hud.text_pixel_to_fit(label_room, desc));
                let desc_y = ry + 6.0 * px + 9.0 * label_px;
                // En ventanas muy estrechas ni siquiera a 1 px cabe: es
                // preferible ocultarla antes que invadir el botón/valor.
                if hud.text_width(desc_px, desc) <= label_room
                    && desc_y + 7.0 * desc_px <= ry + row_h - 2.0 * px
                {
                    hud.text_shadow(
                        row_x + 10.0 * px,
                        desc_y.round(),
                        desc_px,
                        [0.66, 0.72, 0.82, 1.0],
                        desc,
                    );
                }

                let by = ry + (row_h - btn_sz) * 0.5;
                let minus_hover = steppers
                    && mouse.0 >= minus_x
                    && mouse.0 <= minus_x + btn_sz
                    && mouse.1 >= by
                    && mouse.1 <= by + btn_sz;
                let plus_hover = steppers
                    && mouse.0 >= plus_x
                    && mouse.0 <= plus_x + btn_sz
                    && mouse.1 >= by
                    && mouse.1 <= by + btn_sz;
                if steppers {
                    for (bx, hover_btn, symbol) in
                        [(minus_x, minus_hover, "-"), (plus_x, plus_hover, "+")]
                    {
                        hud.rect(
                            bx,
                            by,
                            btn_sz,
                            btn_sz,
                            if hover_btn {
                                [0.38, 0.44, 0.62, 0.95]
                            } else {
                                [0.16, 0.20, 0.29, 0.95]
                            },
                        );
                        let sym_px = mpx.min((btn_sz / 5.5).max(1.0));
                        hud.text_shadow(
                            (bx + (btn_sz - hud.text_width(sym_px, symbol)) * 0.5).round(),
                            (by + (btn_sz - 7.0 * sym_px) * 0.5).round(),
                            sym_px,
                            [1.0, 1.0, 1.0, 1.0],
                            symbol,
                        );
                    }
                }

                let value_y = ry + 6.0 * px;
                // El botón de acción ocupa menos que la fila; el clic debe
                // limitarse a su caja para que no se active al pulsar el
                // fondo de la fila.
                let action_button_h = (row_h - 12.0 * px).max(22.0 * px);
                let action_button_y = (ry + (row_h - action_button_h) * 0.5).round();
                let value_hover = if matches!(id.kind(), SettingKind::Action) {
                    mouse.0 >= val_x
                        && mouse.0 <= val_x + value_w
                        && mouse.1 >= action_button_y
                        && mouse.1 <= action_button_y + action_button_h
                } else {
                    mouse.0 >= val_x
                        && mouse.0 <= val_x + value_w
                        && mouse.1 >= ry
                        && mouse.1 <= ry + row_h
                };
                if matches!(id.kind(), SettingKind::Text) {
                    let focused = text_fields.focused() == Some(TextFieldId::Nickname);
                    let input = text_fields.get_mut(TextFieldId::Nickname);
                    draw_text_input(
                        hud,
                        input,
                        val_x,
                        value_y,
                        (row_x + row_w - 8.0 * px - val_x).max(30.0),
                        mpx,
                        focused,
                        [1.0, 0.9, 0.55, 1.0],
                        "Jugador",
                    );
                } else if matches!(id.kind(), SettingKind::Action) {
                    let button_w = value_w;
                    let button_h = action_button_h;
                    let button_y = action_button_y;
                    hud.rect(
                        val_x,
                        button_y,
                        button_w,
                        button_h,
                        if value_hover {
                            [0.38, 0.50, 0.72, 0.98]
                        } else {
                            [0.18, 0.24, 0.36, 0.96]
                        },
                    );
                    let label = "Configurar";
                    let label_px = mpx.min(hud.text_pixel_to_fit(button_w - 10.0 * px, label));
                    let label_x =
                        val_x + (button_w - hud.text_width(label_px, label)).max(0.0) * 0.5;
                    hud.text_shadow(
                        label_x.round(),
                        (button_y + (button_h - 7.0 * label_px) * 0.5).round(),
                        label_px,
                        [1.0, 1.0, 1.0, 1.0],
                        label,
                    );
                } else {
                    let value = setting_value(settings, *id, devices);
                    let val_px = mpx.min(hud.text_pixel_to_fit(value_w, &value));
                    hud.text_shadow(
                        (val_x + value_w - hud.text_width(val_px, &value)).round(),
                        value_y.round(),
                        val_px,
                        [1.0, 0.9, 0.5, 1.0],
                        &value,
                    );
                }

                if id.is_slider() {
                    let track_x = row_x + 10.0 * px;
                    let track_w = (val_x - track_x - 8.0 * px).max(40.0);
                    let track_y = (ry + row_h - 8.0 * px).round();
                    let frac = settings.fraction(*id);
                    let track_h = (3.0 * px).max(6.0);
                    hud.rect(track_x, track_y, track_w, track_h, [0.06, 0.08, 0.12, 0.98]);
                    hud.rect(
                        track_x,
                        track_y,
                        track_w * frac,
                        track_h,
                        [0.35, 0.65, 0.95, 1.0],
                    );
                    // El tirador se centra en el carril: antes su altura
                    // usaba `px.max(4.0)`, que a 2x lo estiraba a 28 px y
                    // lo dejaba colgando por debajo de la barra.
                    let knob_w = (4.0 * px).max(6.0);
                    let knob_h = (7.0 * px).max(10.0);
                    let knob_center = (track_x + track_w * frac)
                        .clamp(track_x + knob_w * 0.5, track_x + track_w - knob_w * 0.5);
                    hud.rect(
                        (knob_center - knob_w * 0.5).round(),
                        (track_y + track_h * 0.5 - knob_h * 0.5).round(),
                        knob_w,
                        knob_h,
                        [0.92, 0.96, 1.0, 1.0],
                    );
                    let track_hover = mouse.0 >= track_x - 4.0 * px
                        && mouse.0 <= track_x + track_w + 4.0 * px
                        && mouse.1 >= track_y - 8.0 * px
                        && mouse.1 <= track_y + 8.0 * px;
                    slider_tracks.push((
                        *id,
                        track_x,
                        track_w,
                        (
                            track_x - 4.0 * px,
                            track_y - 8.0 * px,
                            track_w + 8.0 * px,
                            16.0 * px,
                        ),
                    ));
                    if clicked && track_hover {
                        ui.selected = i;
                        let t = ((mouse.0 - track_x) / track_w).clamp(0.0, 1.0);
                        settings.set_fraction(*id, t);
                        let _ = crate::settings::save(settings);
                        ui.saved_timer = 2.0;
                        slider_drag = Some(*id);
                    }
                    if slider_drag == Some(*id) && mouse_down {
                        let t = ((mouse.0 - track_x) / track_w).clamp(0.0, 1.0);
                        settings.set_fraction(*id, t);
                    }
                }

                let clickable_value = matches!(
                    id.kind(),
                    SettingKind::Toggle
                        | SettingKind::Choice
                        | SettingKind::InputDevice
                        | SettingKind::OutputDevice
                        | SettingKind::KeyBind(_)
                        | SettingKind::Action
                );
                if clicked && value_hover && clickable_value {
                    ui.selected = i;
                    match id.kind() {
                        SettingKind::KeyBind(action_bind) => {
                            action = MenuAction::Rebind(bind_index(action_bind));
                        }
                        SettingKind::Action => {
                            action = match *id {
                                SettingId::MinimapPosition => MenuAction::OpenMinimapEditor,
                                SettingId::TouchEditor => MenuAction::OpenTouchEditor,
                                _ => MenuAction::None,
                            };
                        }
                        _ => {
                            if let Some(next_action) = adjust(*id, 1, settings) {
                                action = next_action;
                            }
                            ui.saved_timer = 2.0;
                        }
                    }
                }
                if clicked && minus_hover {
                    ui.selected = i;
                    if let Some(next_action) = adjust(*id, -1, settings) {
                        action = next_action;
                    }
                    ui.saved_timer = 2.0;
                }
                if clicked && plus_hover {
                    ui.selected = i;
                    if let Some(next_action) = adjust(*id, 1, settings) {
                        action = next_action;
                    }
                    ui.saved_timer = 2.0;
                }
                if clicked && hover && !minus_hover && !plus_hover && !value_hover {
                    ui.selected = i;
                }
            }

            // Reasignación de teclas, solo en "Controles físicos": van
            // debajo de las opciones de la categoría en el mismo espacio de
            // filas, así que el índice de selección se desplaza por `base`.
            if ui.category == SettingsCategory::PhysicalControls {
                let base = ui.category.settings().len();
                for (i, bind) in BindAction::ALL.iter().enumerate() {
                    let row = base + i;
                    let ry = list_top + row as f32 * (row_h + row_gap) - scroll;
                    if ry < list_top - 1.0 || ry + row_h > list_bottom + 1.0 {
                        continue;
                    }
                    let hover = mouse.0 >= row_x
                        && mouse.0 <= row_x + row_w
                        && mouse.1 >= ry
                        && mouse.1 <= ry + row_h;
                    let waiting = rebinding == Some(i);
                    let selected = ui.selected == row;
                    let bg = if waiting {
                        [0.45, 0.30, 0.15, 0.95]
                    } else if selected {
                        [0.22, 0.36, 0.58, 0.94]
                    } else if hover {
                        [0.13, 0.19, 0.29, 0.9]
                    } else {
                        [0.09, 0.12, 0.18, 0.88]
                    };
                    hud.rect(row_x, ry, row_w, row_h, bg);
                    let label_px = mpx.min(hud.text_pixel_to_fit(row_w * 0.58, bind.label()));
                    hud.text_shadow(
                        row_x + 10.0 * px,
                        (ry + row_h * 0.5 - 3.5 * label_px).round(),
                        label_px,
                        [0.9, 0.95, 1.0, 1.0],
                        bind.label(),
                    );
                    let key = if waiting {
                        "Pulsa una tecla...".to_string()
                    } else {
                        key_label(bind.key(&settings.keys))
                    };
                    let key_px = mpx.min(hud.text_pixel_to_fit(row_w * 0.36, &key));
                    let key_x = row_x + row_w - 10.0 * px - hud.text_width(key_px, &key).max(0.0);
                    hud.text_shadow(
                        key_x,
                        (ry + row_h * 0.5 - 3.5 * key_px).round(),
                        key_px,
                        if waiting {
                            [1.0, 0.75, 0.35, 1.0]
                        } else {
                            [1.0, 0.9, 0.5, 1.0]
                        },
                        &key,
                    );
                    if clicked && hover {
                        ui.selected = row;
                        action = MenuAction::Rebind(i);
                    }
                }
            }

            if ui.category == SettingsCategory::PhysicalControls {
                let pad_line = match gamepad_name {
                    Some(name) => format!("Mando: {name}"),
                    None => "Mando: no conectado".to_string(),
                };
                let status_y = list_bottom + 2.0 * px;
                let status_px = px.min(hud.text_pixel_to_fit(list_w, &pad_line));
                let color = if gamepad_name.is_some() {
                    [0.6, 0.95, 0.7, 1.0]
                } else {
                    [0.62, 0.68, 0.78, 1.0]
                };
                hud.text_shadow(list_x, status_y, status_px, color, &pad_line);
            }

            if ui.category == SettingsCategory::Voice {
                let status_y = list_bottom + 2.0 * px;
                let status = format!("Estado: {voice_status}");
                let status_px = px.min(hud.text_pixel_to_fit(list_w * 0.62, &status));
                hud.text_shadow(list_x, status_y, status_px, [0.72, 0.86, 1.0, 1.0], &status);
                let bar_label = "Nivel";
                let label_px = px.min(hud.text_pixel_to_fit(44.0 * px, bar_label));
                let bar_x = list_x + 46.0 * px;
                let bar_w = (list_w - 50.0 * px).max(30.0);
                let bar_y = (status_y + 10.0 * px).round();
                hud.text_shadow(
                    list_x,
                    bar_y - 1.0 * px,
                    label_px,
                    [0.62, 0.68, 0.78, 1.0],
                    bar_label,
                );
                hud.rect(
                    bar_x,
                    bar_y,
                    bar_w,
                    5.0 * px.max(3.0),
                    [0.06, 0.08, 0.12, 1.0],
                );
                hud.rect(
                    bar_x,
                    bar_y,
                    bar_w * mic_level.clamp(0.0, 1.0),
                    5.0 * px.max(3.0),
                    [0.35, 0.85, 0.5, 1.0],
                );
            }

            let bx = (cx - btn_w * 0.5).round();
            let hover = mouse.0 >= bx
                && mouse.0 <= bx + btn_w
                && mouse.1 >= back_y
                && mouse.1 <= back_y + btn_h;
            hud.rect(
                bx,
                back_y,
                btn_w,
                btn_h,
                if hover {
                    [0.3, 0.5, 0.8, 0.9]
                } else {
                    [0.15, 0.2, 0.3, 0.8]
                },
            );
            let label_px = hud.text_pixel_to_fit(btn_w - 16.0 * px, "Volver").min(mpx);
            centered_shadow(
                hud,
                cx,
                back_y + btn_h * 0.5 - 3.5 * label_px,
                label_px,
                [1.0, 1.0, 1.0, 1.0],
                "Volver",
            );
            if clicked && hover {
                action = MenuAction::Back;
            }
        } else {
            let mut buttons: Vec<(&str, MenuAction, f32)> = Vec::new();
            match screen {
                MenuScreen::Main => {
                    buttons.push(("Jugar (offline)", MenuAction::Play, 0.0));
                    buttons.push(("Multijugador", MenuAction::OpenPlay, 1.0));
                    buttons.push(("Mods", MenuAction::OpenMods, 2.0));
                    buttons.push(("Ajustes", MenuAction::OpenSettings, 3.0));
                    buttons.push(("Salir", MenuAction::Quit, 4.0));
                }
                MenuScreen::Play => {
                    buttons.push(("Crear servidor", MenuAction::CreateServer, 0.0));
                    buttons.push(("Buscar servidor", MenuAction::FindServer, 1.0));
                    buttons.push(("Volver", MenuAction::Back, 2.0));
                }
                _ => {}
            }
            let start_y = if screen == MenuScreen::Main {
                let stack_h =
                    buttons.len() as f32 * btn_h + buttons.len().saturating_sub(1) as f32 * gap;
                (h * 0.305)
                    .round()
                    .min((h - stack_h - 46.0 * px).max(h * 0.22))
                    .max(main_buttons_y)
            } else {
                (h * 0.38).round()
            };
            for (label, act, idx) in &buttons {
                let by = start_y + *idx * (btn_h + gap);
                let bx = if left_layout {
                    title_x.round()
                } else {
                    (cx - btn_w * 0.5).round()
                };
                let bcx = (bx + btn_w * 0.5).round();
                let hover = mouse.0 >= bx
                    && mouse.0 <= bx + btn_w
                    && mouse.1 >= by
                    && mouse.1 <= by + btn_h;
                let base = if left_layout {
                    if hover {
                        [0.47, 0.47, 0.47, 0.98]
                    } else {
                        [0.30, 0.30, 0.31, 0.96]
                    }
                } else if hover {
                    [0.3, 0.5, 0.8, 0.9]
                } else {
                    [0.15, 0.2, 0.3, 0.8]
                };
                hud.rect(bx, by, btn_w, btn_h, base);
                if left_layout {
                    hud.rect(bx, by, btn_w, 2.0 * px, [0.68, 0.68, 0.70, 0.95]);
                    hud.rect(
                        bx,
                        by + btn_h - 2.0 * px,
                        btn_w,
                        2.0 * px,
                        [0.12, 0.12, 0.14, 0.95],
                    );
                }
                let label_px = hud.text_pixel_to_fit(btn_w - 16.0 * px, label).min(mpx);
                centered_shadow(
                    hud,
                    bcx,
                    by + btn_h * 0.5 - 3.5 * label_px,
                    label_px,
                    [1.0, 1.0, 1.0, 1.0],
                    label,
                );
                if clicked && hover {
                    action = *act;
                }
            }
        }

        if screen == MenuScreen::Main {
            // Vista previa del aspecto: el panel 3D ya está pintado; aquí van
            // el marco, la etiqueta y el botón que abre APARIENCIA.
            let preview = menu_preview_rect(width, height);
            let border = [0.30, 0.42, 0.64, 0.85];
            hud.rect(
                preview.0 - px,
                preview.1 - px,
                preview.2 + 2.0 * px,
                px,
                border,
            );
            hud.rect(
                preview.0 - px,
                preview.1 + preview.3,
                preview.2 + 2.0 * px,
                px,
                border,
            );
            hud.rect(preview.0 - px, preview.1, px, preview.3, border);
            hud.rect(preview.0 + preview.2, preview.1, px, preview.3, border);
            hud.text_shadow(
                (preview.0 + 6.0 * px).round(),
                (preview.1 + 5.0 * px).round(),
                px.min(mpx),
                [0.62, 0.72, 0.88, 1.0],
                "Tu aspecto",
            );

            let aspect_w = (190.0 * px).min(preview.2 + 40.0 * px).max(120.0 * px);
            let aspect_h = (26.0 * px).max(20.0);
            let aspect_x = (preview.0 + (preview.2 - aspect_w) * 0.5).round();
            let aspect_y = preview.1 + preview.3 + 6.0 * px;
            let hover = mouse.0 >= aspect_x
                && mouse.0 <= aspect_x + aspect_w
                && mouse.1 >= aspect_y
                && mouse.1 <= aspect_y + aspect_h;
            draw_menu_button(
                hud,
                aspect_x,
                aspect_y,
                aspect_w,
                aspect_h,
                "Cambiar aspecto",
                true,
                hover,
                px,
                mpx,
            );
            if clicked && hover {
                action = MenuAction::OpenAppearance;
            }

            let version = format!("v{} — Strike Fire", env!("CARGO_PKG_VERSION"));
            let vpx = mpx.min(hud.text_pixel_to_fit((w - 32.0 * px).max(1.0), &version));
            let (vx, vy) = if left_layout {
                (title_x.round(), (h - 18.0 * px).round())
            } else {
                let tw = hud.text_width(vpx, &version);
                ((cx - tw * 0.5).round(), (h - 18.0 * px).round())
            };
            hud.text_shadow(vx, vy, vpx, [0.55, 0.6, 0.7, 1.0], &version);
        }

        if let Err(e) = hud.draw(gl) {
            log::error!("hud: {e}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
        self.settings_slider_drag = slider_drag;
        self.settings_slider_tracks = slider_tracks;
        action
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_create_server(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        text_fields: &mut TextFields,
        server_max_players: &mut u32,
        server_mode: &mut GameMode,
        selected: &mut usize,
        notice: Option<&str>,
    ) -> MenuAction {
        text_fields.clear_layouts();
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let mpx = hud::text_scale_from(px);
        let (w, h) = (width as f32, height as f32);
        let cx = (w * 0.5).round();
        hud.rect(0.0, 0.0, w, h, [0.02, 0.03, 0.06, 0.78]);

        let title = "Crear servidor";
        let title_px = mpx * 2.0;
        let title_y = (h * 0.12).round().max(8.0 * px);
        centered_shadow(hud, cx, title_y, title_px, [0.9, 0.95, 1.0, 1.0], title);

        let mut action = MenuAction::None;
        let list_w = (460.0 * px).min((w - 32.0 * px).max(200.0));
        let lx = (cx - list_w * 0.5).round();
        // En ventanas bajas se encogen también botones y huecos: si no, las
        // filas con altura mínima empujaban VOLVER fuera de la pantalla.
        let btn_h = (44.0 * px).min((h * 0.13).max(30.0 * px)).max(28.0 * px);
        let gap = (16.0 * px).min((h * 0.05).max(8.0 * px)).max(6.0 * px);

        // Las filas se encogen si la ventana es baja; los botones INICIAR y
        // VOLVER se mantienen dentro de la pantalla hasta el tamaño mínimo.
        let start_y = (title_y + title_px * 8.5 + 8.0 * px).round();
        let back_limit = h - 10.0 * px;
        let fixed_height = 10.0 * px + btn_h + gap + btn_h;
        let rows_room = (back_limit - start_y - fixed_height).max(40.0);
        let ideal_rows = 4.0 * 48.0 * px + 3.0 * 12.0 * px;
        let row_scale = (rows_room / ideal_rows).clamp(0.30, 1.0);
        let row_h = (48.0 * px * row_scale).max(16.0 * px);
        let row_gap = (12.0 * px * row_scale).max(3.0 * px);

        let labels = [
            "Nombre del servidor",
            "Máx. jugadores",
            "Nombre del mapa",
            "Modo de juego",
        ];
        for (i, label) in labels.iter().enumerate() {
            let ry = start_y + i as f32 * (row_h + row_gap);
            let hover =
                mouse.0 >= lx && mouse.0 <= lx + list_w && mouse.1 >= ry && mouse.1 <= ry + row_h;
            if clicked && hover {
                *selected = i;
            }
            let bg = if i == *selected {
                [0.25, 0.35, 0.55, 0.9]
            } else {
                [0.12, 0.16, 0.22, 0.85]
            };
            hud.rect(lx, ry, list_w, row_h, bg);
            let label_px = mpx.min(hud.text_pixel_to_fit(list_w * 0.45, label));
            hud.text_shadow(
                lx + 10.0 * px,
                (ry + row_h * 0.5 - 3.5 * label_px).round(),
                label_px,
                [0.9, 0.95, 1.0, 1.0],
                label,
            );

            // La columna de valores empieza algo antes del centro: en 480 px
            // el nombre por defecto ("STRIKE FIRE SERVER") necesita 216 px.
            let val_x = lx + list_w * 0.45;
            let val_room = if i == 1 || i == 3 {
                150.0 * px
            } else {
                (list_w * 0.55 - 12.0 * px).max(40.0)
            };
            if i == 0 || i == 2 {
                let field_id = if i == 0 {
                    TextFieldId::ServerName
                } else {
                    TextFieldId::ServerMap
                };
                let focused = text_fields.focused() == Some(field_id);
                let input = text_fields.get_mut(field_id);
                draw_text_input(
                    hud,
                    input,
                    val_x,
                    (ry + row_h * 0.5 - 4.5 * mpx).round(),
                    val_room,
                    mpx,
                    focused,
                    [1.0, 0.9, 0.5, 1.0],
                    "",
                );
                if clicked && hover {
                    text_fields.focus(field_id);
                }
            } else {
                let val = if i == 1 {
                    format!("{}", server_max_players)
                } else {
                    server_mode.label().to_string()
                };
                let val_px = mpx.min(hud.text_pixel_to_fit(val_room, &val));
                hud.text_shadow(
                    val_x,
                    (ry + row_h * 0.5 - 3.5 * val_px).round(),
                    val_px,
                    [1.0, 0.9, 0.5, 1.0],
                    &val,
                );
            }

            // +/- for numeric and mode fields
            if i == 1 || i == 3 {
                let btn_sz = (28.0 * px).min(row_h * 0.85);
                let minus_x = lx + list_w - 70.0 * px;
                let plus_x = lx + list_w - 34.0 * px;
                let by = ry + (row_h - btn_sz) * 0.5;
                let minus_hover = mouse.0 >= minus_x
                    && mouse.0 <= minus_x + btn_sz
                    && mouse.1 >= by
                    && mouse.1 <= by + btn_sz;
                let plus_hover = mouse.0 >= plus_x
                    && mouse.0 <= plus_x + btn_sz
                    && mouse.1 >= by
                    && mouse.1 <= by + btn_sz;
                hud.rect(
                    minus_x,
                    by,
                    btn_sz,
                    btn_sz,
                    if minus_hover {
                        [0.4, 0.4, 0.6, 0.9]
                    } else {
                        [0.2, 0.2, 0.3, 0.9]
                    },
                );
                hud.text_shadow(
                    minus_x + 9.0 * px,
                    (by + 5.0 * px).round(),
                    mpx,
                    [1.0, 1.0, 1.0, 1.0],
                    "-",
                );
                hud.rect(
                    plus_x,
                    by,
                    btn_sz,
                    btn_sz,
                    if plus_hover {
                        [0.4, 0.4, 0.6, 0.9]
                    } else {
                        [0.2, 0.2, 0.3, 0.9]
                    },
                );
                hud.text_shadow(
                    plus_x + 9.0 * px,
                    (by + 5.0 * px).round(),
                    mpx,
                    [1.0, 1.0, 1.0, 1.0],
                    "+",
                );
                if clicked && minus_hover {
                    *selected = i;
                    if i == 1 {
                        *server_max_players = server_max_players.saturating_sub(1).max(1);
                    } else {
                        *server_mode = match *server_mode {
                            GameMode::Ffa => GameMode::Teams,
                            GameMode::Teams => GameMode::Ffa,
                        };
                    }
                }
                if clicked && plus_hover {
                    *selected = i;
                    if i == 1 {
                        *server_max_players = (*server_max_players + 1).min(64);
                    } else {
                        *server_mode = match *server_mode {
                            GameMode::Ffa => GameMode::Teams,
                            GameMode::Teams => GameMode::Ffa,
                        };
                    }
                }
            }
        }

        // Start button
        let btn_w = 220.0 * px;
        let start_by = start_y + 4.0 * row_h + 3.0 * row_gap + 10.0 * px;

        // Aviso visible si no se pudo lanzar el servidor (p. ej. falta el .exe).
        if let Some(text) = notice {
            let notice_px = mpx.min(hud.text_pixel_to_fit((w - 32.0 * px).max(1.0), text));
            centered_shadow(
                hud,
                cx,
                (start_by - 18.0 * px).round(),
                notice_px,
                [1.0, 0.45, 0.4, 1.0],
                text,
            );
        }

        let sx = (cx - btn_w * 0.5).round();
        let start_hover = mouse.0 >= sx
            && mouse.0 <= sx + btn_w
            && mouse.1 >= start_by
            && mouse.1 <= start_by + btn_h;
        hud.rect(
            sx,
            start_by,
            btn_w,
            btn_h,
            if start_hover {
                [0.3, 0.6, 0.4, 0.95]
            } else {
                [0.18, 0.35, 0.25, 0.9]
            },
        );
        let lbl = "Iniciar";
        let lbl_px = mpx.min(hud.text_pixel_to_fit(btn_w - 16.0 * px, lbl));
        centered_shadow(
            hud,
            cx,
            start_by + btn_h * 0.5 - 3.5 * lbl_px,
            lbl_px,
            [1.0, 1.0, 1.0, 1.0],
            lbl,
        );
        if clicked && start_hover {
            action = MenuAction::CreateServer;
        }

        // Back button
        let back_by = start_by + btn_h + gap;
        let bx = (cx - btn_w * 0.5).round();
        let back_hover = mouse.0 >= bx
            && mouse.0 <= bx + btn_w
            && mouse.1 >= back_by
            && mouse.1 <= back_by + btn_h;
        hud.rect(
            bx,
            back_by,
            btn_w,
            btn_h,
            if back_hover {
                [0.3, 0.5, 0.8, 0.9]
            } else {
                [0.15, 0.2, 0.3, 0.8]
            },
        );
        let bl = "Volver";
        let bl_px = mpx.min(hud.text_pixel_to_fit(btn_w - 16.0 * px, bl));
        centered_shadow(
            hud,
            cx,
            back_by + btn_h * 0.5 - 3.5 * bl_px,
            bl_px,
            [1.0, 1.0, 1.0, 1.0],
            bl,
        );
        if clicked && back_hover {
            action = MenuAction::Back;
        }

        if let Err(e) = hud.draw(gl) {
            log::error!("hud: {e}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
        action
    }

    /// Pantalla de carga: la etapa actual en texto pequeño arriba a la
    /// izquierda (con el estado de conexión debajo, si lo hay) y una barra
    /// de progreso a todo ancho al pie de la pantalla.
    pub fn draw_loading(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        progress: f32,
        stage: &str,
        status: Option<ConnectionStatus>,
    ) {
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.begin(width as f32, height as f32);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        let (w, h) = (width as f32, height as f32);
        let margin = (14.0 * px).round();

        // Etapa actual, arriba a la izquierda. El tamaño es el de cualquier
        // texto pequeño de la interfaz y se acota al ancho de la pantalla
        // para que una etiqueta larga no se salga por la derecha.
        let max_width = (w - margin * 2.0).max(1.0);
        let stage_px = self
            .hud
            .text_pixel_to_fit(max_width, stage)
            .min(mpx)
            .max(1.0);
        self.hud
            .text_shadow(margin, margin, stage_px, [0.9, 0.95, 1.0, 1.0], stage);

        if let Some(status) = status {
            let label = status.label();
            let status_px = self
                .hud
                .text_pixel_to_fit(max_width, label)
                .min(mpx)
                .max(1.0);
            let y = margin + (stage_px * 7.0 + 6.0 * px).round();
            self.hud
                .text_shadow(margin, y, status_px, status.color(), label);
        }

        // Barra a todo ancho al pie: sin margen a los lados, para que el
        // ancho recorrido indique el total cargado.
        let bar_h = (6.0 * px).round().max(3.0);
        let by = (h - bar_h).floor();
        self.hud.rect(0.0, by, w, bar_h, [0.1, 0.12, 0.16, 0.95]);
        let filled = (w * progress.clamp(0.0, 1.0)).round();
        if filled > 0.0 {
            self.hud.rect(0.0, by, filled, bar_h, [0.3, 0.7, 0.4, 1.0]);
        }

        let _ = self.hud.draw(gl);
        unsafe {
            gl.disable(glow::BLEND);
        }
    }

    pub fn draw_pause_menu(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
    ) -> MenuAction {
        self.hud.begin(width as f32, height as f32);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        let (w, h) = (width as f32, height as f32);
        let cx = (w * 0.5).round();
        // overlay semitransparente (blend activado)
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.rect(0.0, 0.0, w, h, [0.05, 0.08, 0.12, 0.85]);

        let title = "Menú del juego";
        let title_px = mpx * 2.0;
        centered_shadow(
            &mut self.hud,
            cx,
            h * 0.2,
            title_px,
            [0.9, 0.95, 1.0, 1.0],
            title,
        );

        let mut action = MenuAction::None;
        // 420 px: la etiqueta más larga (31 caracteres) cabe incluso a 2x.
        let btn_w = 420.0 * px;
        let btn_h = 40.0 * px;
        let gap = 16.0 * px;
        let buttons = [
            ("Continuar con el juego", MenuAction::Play, 0.0f32),
            ("Ajustes", MenuAction::OpenSettings, 1.0),
            ("Desconectarse / menú principal", MenuAction::Back, 2.0),
        ];
        let start_y = (h * 0.4).round();
        for (label, act, idx) in &buttons {
            let by = start_y + *idx * (btn_h + gap);
            let bx = (cx - btn_w * 0.5).round();
            let hover =
                mouse.0 >= bx && mouse.0 <= bx + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
            let col = if hover {
                [0.3, 0.5, 0.8, 0.9]
            } else {
                [0.15, 0.2, 0.3, 0.85]
            };
            self.hud.rect(bx, by, btn_w, btn_h, col);
            let label_px = self
                .hud
                .text_pixel_to_fit(btn_w - 16.0 * px, label)
                .min(mpx);
            centered_shadow(
                &mut self.hud,
                cx,
                by + btn_h * 0.5 - 3.5 * label_px,
                label_px,
                [1.0, 1.0, 1.0, 1.0],
                label,
            );
            if clicked && hover {
                action = *act;
            }
        }
        let _ = self.hud.draw(gl);
        unsafe {
            gl.disable(glow::BLEND);
        }
        action
    }

    /// Pantalla de mods de piel. La lista y los metadatos viven en la app;
    /// aquí solo se dibujan y se devuelve la acción pedida.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_mods(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        catalog: &skin::loader::ModCatalog,
        selected: &mut usize,
        scroll: &mut f32,
        active_id: Option<&str>,
        notice: Option<&str>,
        toast: Option<(&str, bool)>,
        appearance: bool,
        // Android: `true` si falta el acceso total a los archivos y hay que
        // ofrecer el botón que abre el ajuste de permisos.
        show_permissions: bool,
    ) -> ModsAction {
        let (w, h) = (width as f32, height as f32);
        if w <= 0.0 || h <= 0.0 {
            return ModsAction::None;
        }

        let hud = &mut self.hud;
        hud.begin(w, h);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let mpx = hud::text_scale_from(px);
        let cx = (w * 0.5).round();

        // APARIENCIA ya pintó su fondo oscuro y la vista previa 3D: un rect
        // opaco aquí taparía el modelo. MODS sí necesita su propio fondo.
        if !appearance {
            hud.rect(0.0, 0.0, w, h, [0.02, 0.03, 0.055, 0.98]);
        }
        hud.rect(0.0, 0.0, w, 2.0 * px, [0.28, 0.42, 0.68, 0.7]);

        let title_px = mpx * 2.0;
        let title_y = (h * 0.055).round();
        let title = if appearance { "Apariencia" } else { "Mods" };
        centered_shadow(hud, cx, title_y, title_px, [0.9, 0.95, 1.0, 1.0], title);
        let subtitle = if appearance {
            "Elige tu piel o addon"
        } else {
            "Pieles y addons"
        };
        let subtitle_y = (title_y + title_px * 8.5).round();
        centered_shadow(hud, cx, subtitle_y, mpx, [0.62, 0.70, 0.82, 1.0], subtitle);

        // Un solo mensaje: el aviso persistente deja paso al resultado de la
        // última acción, y vuelve cuando el toast caduca.
        let (message, message_color) = if let Some((text, ok)) = toast {
            let color = if ok {
                [0.45, 0.90, 0.55, 1.0]
            } else {
                [1.0, 0.45, 0.40, 1.0]
            };
            (Some(text), color)
        } else if let Some(text) = notice {
            (Some(text), [1.0, 0.45, 0.40, 1.0])
        } else {
            (None, [0.7, 0.7, 0.7, 1.0])
        };
        let message_y = (subtitle_y + mpx * 8.5 + 6.0 * px).round();
        let message_max_w = (w - 32.0 * px).max(1.0);
        let message_lines = if let Some(text) = message {
            let max_chars = (message_max_w / (font::ADVANCE as f32 * mpx))
                .floor()
                .max(1.0) as usize;
            let lines = wrap_words(text, max_chars);
            if lines.len() <= 2 {
                for (index, line) in lines.iter().enumerate() {
                    centered_shadow(
                        hud,
                        cx,
                        (message_y + index as f32 * mpx * 8.5).round(),
                        mpx,
                        message_color,
                        line,
                    );
                }
                lines.len()
            } else {
                // Un mensaje larguísimo se reduce a una línea para no empujar
                // el contenido varios renglones hacia abajo.
                let message_px = hud.text_pixel_to_fit(message_max_w, text).min(mpx);
                centered_shadow(hud, cx, message_y, message_px, message_color, text);
                1
            }
        } else {
            0
        };
        // Sin mensaje se reserva igualmente una línea, como antes, para que
        // la lista no salte al aplicar una piel. En APARIENCIA se reservan dos
        // y el resto de la geometría viene de `appearance_layout`, compartida
        // con la vista previa 3D.
        let appearance_layout = if appearance {
            Some(appearance_layout(width, height))
        } else {
            None
        };
        let header_y = appearance_layout.as_ref().map_or_else(
            || (message_y + message_lines.max(1) as f32 * mpx * 8.5 + 8.0 * px).round(),
            |layout| layout.header_y,
        );

        let margin = (w * 0.05).max(24.0 * px);
        let content_w = appearance_layout.as_ref().map_or_else(
            || (w - margin * 2.0).min(1120.0 * px),
            |layout| layout.content_w,
        );
        let content_x = appearance_layout.as_ref().map_or_else(
            || ((w - content_w) * 0.5).round(),
            |layout| layout.content_x,
        );
        let col_gap = 20.0 * px;
        let list_w = appearance_layout.as_ref().map_or_else(
            || {
                (content_w * 0.46)
                    .min(content_w - 220.0 * px)
                    .max(240.0 * px)
            },
            |layout| layout.list_w,
        );
        let detail_x = appearance_layout
            .as_ref()
            .map_or_else(|| content_x + list_w + col_gap, |layout| layout.detail_x);
        let detail_w = appearance_layout.as_ref().map_or_else(
            || (content_w - list_w - col_gap).max(180.0 * px),
            |layout| layout.detail_w,
        );

        hud.text_shadow(
            content_x.round(),
            header_y,
            mpx,
            [0.62, 0.72, 0.88, 1.0],
            if appearance { "Aspectos" } else { "Mods" },
        );
        if let Some(layout) = &appearance_layout {
            hud.text_shadow(
                layout.preview.0.round(),
                header_y,
                mpx,
                [0.62, 0.72, 0.88, 1.0],
                "Vista previa",
            );
            hud.text_shadow(
                layout.detail_text_x.round(),
                header_y,
                mpx,
                [0.62, 0.72, 0.88, 1.0],
                "Detalle",
            );
        } else {
            hud.text_shadow(
                detail_x.round(),
                header_y,
                mpx,
                [0.62, 0.72, 0.88, 1.0],
                "Detalle",
            );
        }

        let button_h = (38.0 * px).max(28.0);
        let back_y = (h - 14.0 * px - button_h).round();
        // Tres botones al pie (cuatro con Permisos en Android). En ventanas
        // estrechas se reparten el ancho disponible en vez de empujar APLICAR
        // fuera del panel izquierdo.
        let footer_gap = 12.0 * px;
        let show_perm = show_permissions && !appearance;
        let extra_w = if show_perm { 170.0 * px } else { 0.0 };
        let ideal_w = 470.0 * px + extra_w;
        let gaps = if show_perm { 3.0 } else { 2.0 };
        let shrink = ((content_w - footer_gap * gaps) / ideal_w).clamp(0.0, 1.0);
        let apply_w = (140.0 * px * shrink).floor().max(70.0 * px);
        let refresh_w = (190.0 * px * shrink).floor().max(90.0 * px);
        let back_w = apply_w;
        let perm_w = if show_perm {
            (170.0 * px * shrink).floor().max(84.0 * px)
        } else {
            0.0
        };
        let footer_w = apply_w + refresh_w + back_w + perm_w + footer_gap * gaps;
        let footer_x = (content_x + content_w - footer_w).round();
        let perm_x = footer_x;
        let apply_x = (footer_x + perm_w + if show_perm { footer_gap } else { 0.0 }).round();
        let refresh_x = (apply_x + apply_w + footer_gap).round();
        let back_x = (refresh_x + refresh_w + footer_gap).round();
        let panel_top = appearance_layout.as_ref().map_or_else(
            || (header_y + 10.0 * mpx).round(),
            |layout| layout.panel_top,
        );
        let panel_bottom = appearance_layout.as_ref().map_or_else(
            || (back_y - 14.0 * px).max(panel_top + 1.0),
            |layout| layout.panel_bottom,
        );

        hud.rect(
            content_x,
            panel_top,
            list_w,
            panel_bottom - panel_top,
            [0.05, 0.07, 0.11, 0.92],
        );
        // En APARIENCIA el panel derecho no lleva fondo opaco: la vista
        // previa 3D ya se pintó y el HUD no debe taparla.
        if appearance_layout.is_none() {
            hud.rect(
                detail_x,
                panel_top,
                detail_w,
                panel_bottom - panel_top,
                [0.06, 0.08, 0.12, 0.96],
            );
        }
        hud.rect(
            detail_x,
            panel_top,
            detail_w,
            2.0 * px,
            [0.32, 0.48, 0.74, 0.8],
        );
        if let Some(layout) = &appearance_layout {
            let (px0, py0, pw0, ph0) = layout.preview;
            let border = [0.32, 0.44, 0.66, 0.85];
            hud.rect(px0 - px, py0 - px, pw0 + 2.0 * px, px, border);
            hud.rect(px0 - px, py0 + ph0, pw0 + 2.0 * px, px, border);
            hud.rect(px0 - px, py0, px, ph0, border);
            hud.rect(px0 + pw0, py0, px, ph0, border);
        }

        // MODS lista todos los mods instalados. APARIENCIA solo muestra la piel
        // predeterminada y el mod que está activo: los mods apagados no deben
        // seguir apareciendo como aspectos disponibles.
        let visible_mods: Vec<&skin::loader::ModEntry> = if appearance {
            catalog.appearance_entries(active_id)
        } else {
            catalog.mods.iter().collect()
        };
        let show_default = appearance;
        let total_rows = visible_mods.len() + usize::from(show_default);
        if show_default {
            *selected = (*selected).min(total_rows.saturating_sub(1));
        } else if visible_mods.is_empty() {
            *selected = 0;
        } else {
            *selected = (*selected).clamp(1, visible_mods.len());
        }
        let selected_row = if show_default {
            *selected
        } else {
            selected.saturating_sub(1)
        };
        let row_h = (54.0 * px).max(40.0);
        let row_gap = 8.0 * px;
        let list_top = panel_top + 8.0 * px;
        let list_bottom = panel_bottom - 8.0 * px;
        let row_x = content_x + 8.0 * px;
        let row_w = (list_w - 16.0 * px).max(40.0);
        let content_h = (total_rows as f32 * (row_h + row_gap) - row_gap).max(0.0);
        let view_h = (list_bottom - list_top).max(1.0);
        let max_scroll = (content_h - view_h).max(0.0);
        *scroll = scroll.clamp(0.0, max_scroll);
        let selected_top = list_top + selected_row as f32 * (row_h + row_gap);
        if selected_top - *scroll < list_top {
            *scroll = selected_top - list_top;
        } else if selected_top - *scroll + row_h > list_bottom {
            *scroll = selected_top + row_h - list_bottom;
        }
        *scroll = scroll.clamp(0.0, max_scroll);

        if catalog.mods.is_empty() && catalog.error.is_none() {
            hud.text_shadow(
                (content_x + 12.0 * px).round(),
                (list_bottom - 18.0 * px).round(),
                px,
                [0.55, 0.6, 0.7, 1.0],
                if appearance {
                    "Solo piel predeterminada"
                } else {
                    "No hay mods en mods/"
                },
            );
        }
        if let Some(error) = &catalog.error {
            hud.text_shadow(
                (content_x + 12.0 * px).round(),
                (list_bottom - 18.0 * px).round(),
                px,
                [1.0, 0.45, 0.4, 1.0],
                error,
            );
        }

        let scroll_offset = *scroll;
        for index in 0..total_rows {
            let ry = (list_top + index as f32 * (row_h + row_gap) - scroll_offset).round();
            if ry < list_top - 1.0 || ry + row_h > list_bottom + 1.0 {
                continue;
            }
            let entry = if show_default {
                if index == 0 {
                    None
                } else {
                    visible_mods.get(index - 1).copied()
                }
            } else {
                visible_mods.get(index).copied()
            };
            let valid = entry.is_none_or(|entry| entry.is_valid());
            let is_active = match entry {
                None => active_id.is_none(),
                Some(entry) => entry
                    .id()
                    .is_some_and(|id| active_id.is_some_and(|active| active == id)),
            };
            let hover = mouse.0 >= row_x
                && mouse.0 <= row_x + row_w
                && mouse.1 >= ry
                && mouse.1 <= ry + row_h;
            if clicked && hover {
                *selected = if show_default { index } else { index + 1 };
            }
            let row_selected = if show_default {
                *selected == index
            } else {
                *selected == index + 1
            };
            let background = if row_selected {
                [0.22, 0.36, 0.58, 0.94]
            } else if !valid {
                [0.15, 0.09, 0.10, 0.90]
            } else if hover {
                [0.13, 0.19, 0.29, 0.90]
            } else {
                [0.08, 0.11, 0.16, 0.90]
            };
            hud.rect(row_x, ry, row_w, row_h, background);
            if is_active {
                hud.rect(row_x, ry, 3.0 * px, row_h, [0.85, 0.72, 0.35, 0.95]);
            }

            let name = entry
                .map(|entry| entry.name())
                .unwrap_or("Piel predeterminada");
            let status = if is_active {
                Some(("Activa", [0.95, 0.82, 0.45, 1.0]))
            } else if !valid {
                Some(("Error", [1.0, 0.45, 0.40, 1.0]))
            } else {
                None
            };
            let status_w = status
                .map(|(text, _)| hud.text_width(mpx, text) + 12.0 * px)
                .unwrap_or(0.0);
            let name_px = hud
                .text_pixel_to_fit((row_w - status_w - 18.0 * px).max(20.0), name)
                .min(mpx);
            hud.text_shadow(
                (row_x + 10.0 * px).round(),
                (ry + 7.0 * px).round(),
                name_px,
                [0.92, 0.96, 1.0, 1.0],
                name,
            );
            let meta = match entry {
                None => "Modelo procedural del juego".to_string(),
                Some(entry) => {
                    if let Some(error) = &entry.error {
                        error.clone()
                    } else {
                        let version = entry
                            .lua
                            .as_ref()
                            .map(|lua| lua.version.as_str())
                            .unwrap_or("1.0.0");
                        let author = entry
                            .lua
                            .as_ref()
                            .and_then(|lua| lua.author.as_deref())
                            .unwrap_or("sin autor");
                        let kind = entry.kind().label();
                        if entry.has_hooks() {
                            format!("{kind} · v{version} · {author}")
                        } else {
                            format!("v{version} · {author}")
                        }
                    }
                }
            };
            let meta_color = if valid {
                [0.62, 0.72, 0.85, 1.0]
            } else {
                [1.0, 0.48, 0.42, 1.0]
            };
            let meta_px = hud
                .text_pixel_to_fit((row_w - 20.0 * px).max(20.0), &meta)
                .min(mpx);
            hud.text_shadow(
                (row_x + 10.0 * px).round(),
                (ry + row_h - 14.0 * px - 7.0 * meta_px * 0.5).round(),
                meta_px,
                meta_color,
                &meta,
            );
            if let Some((text, color)) = status {
                let text_px = mpx.min(hud.text_pixel_to_fit(100.0 * px, text));
                let text_x = row_x + row_w - 8.0 * px - hud.text_width(text_px, text);
                hud.text_shadow(
                    text_x.round(),
                    (ry + 7.0 * px).round(),
                    text_px,
                    color,
                    text,
                );
            }
        }

        // Panel de detalle de la fila seleccionada. En MODS sin mods no se
        // muestra la piel predeterminada: no es un mod instalado.
        let no_mods = !appearance && visible_mods.is_empty();
        let detail_entry = if *selected == 0 {
            None
        } else {
            visible_mods.get(*selected - 1).copied()
        };
        let detail_pad = 14.0 * px;
        let (detail_x, detail_w) = appearance_layout.as_ref().map_or_else(
            || {
                (
                    (detail_x + detail_pad).round(),
                    (detail_w - detail_pad * 2.0).max(30.0),
                )
            },
            |layout| (layout.detail_text_x, layout.detail_text_w.max(30.0)),
        );
        let detail_chars = (detail_w / (font::ADVANCE as f32 * mpx)).floor().max(1.0) as usize;
        let detail_top = appearance_layout
            .as_ref()
            .map_or(panel_top, |layout| layout.preview.1);
        let mut cursor_y = (detail_top + detail_pad * 0.5).round();

        let detail_name = if no_mods {
            "Sin mods"
        } else {
            detail_entry
                .map(|entry| entry.name())
                .unwrap_or("Piel predeterminada")
        };
        let detail_title_px = (mpx * 2.0)
            .min(hud.text_pixel_to_fit(detail_w, detail_name))
            .max(mpx);
        hud.text_shadow(
            detail_x,
            cursor_y,
            detail_title_px,
            [0.95, 0.97, 1.0, 1.0],
            detail_name,
        );
        cursor_y += detail_title_px * 9.0 + 6.0 * px;

        let mut lines: Vec<(String, [f32; 4])> = Vec::new();
        match detail_entry {
            None if no_mods => {
                lines.push((
                    "No hay mods instalados.".to_string(),
                    [0.82, 0.88, 0.96, 1.0],
                ));
                lines.push((
                    "Añade una carpeta con mod.lua en mods/.".to_string(),
                    [0.68, 0.74, 0.84, 1.0],
                ));
            }
            None => {
                lines.push((
                    if active_id.is_none() {
                        "Estado: activa".to_string()
                    } else {
                        "Estado: disponible".to_string()
                    },
                    if active_id.is_none() {
                        [0.95, 0.82, 0.45, 1.0]
                    } else {
                        [0.62, 0.72, 0.85, 1.0]
                    },
                ));
                lines.push((
                    "Modelo procedural del juego".to_string(),
                    [0.82, 0.88, 0.96, 1.0],
                ));
                lines.push((
                    "No requiere archivos externos.".to_string(),
                    [0.68, 0.74, 0.84, 1.0],
                ));
                lines.push((
                    "Se aplica a todos los jugadores que renderiza este cliente.".to_string(),
                    [0.58, 0.64, 0.74, 1.0],
                ));
            }
            Some(entry) => {
                if let Some(error) = &entry.error {
                    lines.push(("Estado: error".to_string(), [1.0, 0.45, 0.4, 1.0]));
                    lines.push((
                        format!("Carpeta: {}", entry.folder),
                        [0.68, 0.74, 0.84, 1.0],
                    ));
                    for line in wrap_words(error, detail_chars).into_iter().take(5) {
                        lines.push((line, [1.0, 0.55, 0.5, 1.0]));
                    }
                } else if let Some(lua) = &entry.lua {
                    let is_active = active_id == Some(lua.id.as_str());
                    lines.push((
                        if is_active {
                            "Estado: activa".to_string()
                        } else {
                            "Estado: lista para aplicar".to_string()
                        },
                        if is_active {
                            [0.95, 0.82, 0.45, 1.0]
                        } else {
                            [0.62, 0.82, 0.68, 1.0]
                        },
                    ));
                    lines.push((format!("ID: {}", lua.id), [0.68, 0.74, 0.84, 1.0]));
                    lines.push((
                        format!("Tipo: {}", lua.kind.label()),
                        [0.68, 0.74, 0.84, 1.0],
                    ));
                    lines.push((format!("Versión: {}", lua.version), [0.68, 0.74, 0.84, 1.0]));
                    lines.push((
                        format!("Autor: {}", lua.author.as_deref().unwrap_or("sin autor")),
                        [0.68, 0.74, 0.84, 1.0],
                    ));
                    lines.push((
                        format!(
                            "Licencia: {}",
                            lua.license.as_deref().unwrap_or("sin licencia")
                        ),
                        [0.68, 0.74, 0.84, 1.0],
                    ));
                    let hooks = [
                        ("animacion", lua.has_animate),
                        ("camara", lua.has_camera),
                        ("parpadeo", lua.has_blink),
                        ("servidor", lua.has_server_tick || lua.has_server_start),
                    ];
                    let active_hooks: Vec<&str> = hooks
                        .into_iter()
                        .filter_map(|(name, on)| on.then_some(name))
                        .collect();
                    lines.push((
                        format!(
                            "Hooks: {}",
                            if active_hooks.is_empty() {
                                "ninguno".to_string()
                            } else {
                                active_hooks.join(", ")
                            }
                        ),
                        [0.68, 0.74, 0.84, 1.0],
                    ));
                    if !lua.description.trim().is_empty() {
                        cursor_y += 4.0 * px;
                        for line in wrap_words(&lua.description, detail_chars)
                            .into_iter()
                            .take(6)
                        {
                            lines.push((line, [0.82, 0.88, 0.96, 1.0]));
                        }
                    }
                }
            }
        }

        let line_h = (mpx * 8.5).max(10.0 * px);
        for (line, color) in lines {
            if cursor_y + line_h > panel_bottom - detail_pad {
                break;
            }
            let line_px = hud.text_pixel_to_fit(detail_w, &line).min(mpx);
            hud.text_shadow(detail_x, cursor_y, line_px, color, &line);
            cursor_y += line_h;
        }

        // En MODS, aplicar la fila que ya está activa la apaga; en el resto de
        // casos vuelve a leer sus archivos. Los mods inválidos no se aplican.
        let selected_active = detail_entry
            .and_then(|entry| entry.id())
            .is_some_and(|id| active_id == Some(id));
        let can_apply = if appearance {
            detail_entry.is_none_or(|entry| entry.is_valid())
        } else {
            !visible_mods.is_empty() && detail_entry.is_some_and(|entry| entry.is_valid())
        };
        let apply_hover = can_apply
            && mouse.0 >= apply_x
            && mouse.0 <= apply_x + apply_w
            && mouse.1 >= back_y
            && mouse.1 <= back_y + button_h;
        draw_menu_button(
            hud,
            apply_x,
            back_y,
            apply_w,
            button_h,
            if !appearance && selected_active {
                "Desactivar"
            } else {
                "Aplicar"
            },
            can_apply,
            apply_hover,
            px,
            mpx,
        );
        let perm_hover = show_perm
            && mouse.0 >= perm_x
            && mouse.0 <= perm_x + perm_w
            && mouse.1 >= back_y
            && mouse.1 <= back_y + button_h;
        if show_perm {
            draw_menu_button(
                hud, perm_x, back_y, perm_w, button_h, "Permisos", true, perm_hover, px, mpx,
            );
        }
        let refresh_hover = mouse.0 >= refresh_x
            && mouse.0 <= refresh_x + refresh_w
            && mouse.1 >= back_y
            && mouse.1 <= back_y + button_h;
        draw_menu_button(
            hud,
            refresh_x,
            back_y,
            refresh_w,
            button_h,
            "Recargar lista",
            true,
            refresh_hover,
            px,
            mpx,
        );
        let back_hover = mouse.0 >= back_x
            && mouse.0 <= back_x + back_w
            && mouse.1 >= back_y
            && mouse.1 <= back_y + button_h;
        draw_menu_button(
            hud, back_x, back_y, back_w, button_h, "Volver", true, back_hover, px, mpx,
        );

        // La ayuda de teclas solo se dibuja si cabe entre el borde izquierdo y
        // los botones; en ventanas estrechas se omite para no invadirlos.
        let hint = if !appearance && selected_active {
            "Flechas: elegir · Enter: desactivar · R: recargar · Esc: volver"
        } else {
            "Flechas: elegir · Enter: aplicar · R: recargar · Esc: volver"
        };
        let hint_room = (apply_x - content_x - 8.0 * px).max(0.0);
        if hud.text_width(px, hint) <= hint_room {
            hud.text_shadow(
                content_x.round(),
                (back_y + (button_h - 7.0 * px) * 0.5).round(),
                px,
                [0.52, 0.58, 0.68, 1.0],
                hint,
            );
        }

        let mut action = ModsAction::None;
        if clicked && apply_hover {
            action = ModsAction::Apply;
        } else if clicked && refresh_hover {
            action = ModsAction::Refresh;
        } else if clicked && perm_hover {
            action = ModsAction::Permissions;
        } else if clicked && back_hover {
            action = ModsAction::Back;
        }

        let _ = hud.draw(gl);
        unsafe {
            gl.disable(glow::BLEND);
        }
        action
    }

    /// Editor visual de la posición del minimapa. Devuelve la acción de los
    /// botones; el arrastre muta el borrador que vive en la app.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_minimap_editor(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        mouse_down: bool,
        editor: &mut MinimapEditorState,
    ) -> MinimapEditorAction {
        let (w, h) = (width as f32, height as f32);
        if w <= 0.0 || h <= 0.0 {
            return MinimapEditorAction::None;
        }
        // `begin` fija la escala del HUD para este tamaño; hacerlo antes de
        // calcular la geometría evita usar la escala del frame anterior.
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        // Sin redondear: es el mismo punto que usa el crosshair del HUD, así
        // el origen 0,0 coincide exactamente con él también en tamaños impares.
        let cx = w * 0.5;
        let cy = h * 0.5;
        let minor = (16.0 * px).max(10.0);
        let (size, margin, avail_x, avail_y) = minimap_geometry(w, h, px);
        let safe = margin.max(1.0);

        // Geometría de los botones, necesaria antes del arrastre: pulsar un
        // botón cubierto por el minimapa no debe iniciar un arrastre.
        let button_h = (38.0 * px).max(26.0);
        let button_w = (170.0 * px).min((w - 80.0 * px) / 3.0).max(90.0);
        let gap = (12.0 * px).max(6.0);
        let total_w = button_w * 3.0 + gap * 2.0;
        let start_x = ((w - total_w) * 0.5).round();
        let button_y = (h - safe - button_h - 8.0 * px).round();

        let (mx, my, _) = minimap_layout(w, h, px, editor.draft_x, editor.draft_y);
        let map_hover =
            mouse.0 >= mx && mouse.0 <= mx + size && mouse.1 >= my && mouse.1 <= my + size;
        let over_buttons = (0..3).any(|index| {
            let bx = start_x + index as f32 * (button_w + gap);
            mouse.0 >= bx
                && mouse.0 <= bx + button_w
                && mouse.1 >= button_y
                && mouse.1 <= button_y + button_h
        });

        if clicked && map_hover && !over_buttons {
            editor.drag_offset = Some([mouse.0 - mx, mouse.1 - my]);
        }
        if !mouse_down {
            editor.drag_offset = None;
        } else if let Some(offset) = editor.drag_offset {
            // Snap magnético a la cuadrícula. Si el puntero está cerca de una
            // línea, el minimapa se pega a ella; si no, sigue libre.
            let tolerance = 6.0 * px;
            let target_x = snap_to_grid(mouse.0 - offset[0], cx, minor, tolerance);
            let target_y = snap_to_grid(mouse.1 - offset[1], cy, minor, tolerance);
            editor.draft_x = ((target_x - margin) / avail_x.max(1.0)).clamp(0.0, 1.0);
            editor.draft_y = ((target_y - margin) / avail_y.max(1.0)).clamp(0.0, 1.0);
        }

        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }

        // Fondo opaco y papel milimetrado con el origen exactamente en el
        // centro de la pantalla (el mismo punto del crosshair).
        self.hud.rect(0.0, 0.0, w, h, [0.018, 0.032, 0.065, 1.0]);
        let k_min_x = (-cx / minor).floor() as i32;
        let k_max_x = ((w - cx) / minor).ceil() as i32;
        for k in k_min_x..=k_max_x {
            let (line_w, color) = if k == 0 {
                (2.0 * px.max(1.0), [0.35, 0.58, 0.95, 0.85])
            } else if k % 5 == 0 {
                (px.max(1.0), [0.13, 0.24, 0.43, 0.75])
            } else {
                (px.max(1.0), [0.06, 0.12, 0.23, 0.65])
            };
            // La línea del origen se centra en el píxel del crosshair, no
            // empieza en él: así el cruce queda exactamente en el centro.
            let x = if k == 0 {
                (cx - line_w * 0.5).round()
            } else {
                (cx + k as f32 * minor).round()
            };
            self.hud.rect(x, 0.0, line_w, h, color);
        }
        let k_min_y = (-cy / minor).floor() as i32;
        let k_max_y = ((h - cy) / minor).ceil() as i32;
        for k in k_min_y..=k_max_y {
            let (line_h, color) = if k == 0 {
                (2.0 * px.max(1.0), [0.35, 0.58, 0.95, 0.85])
            } else if k % 5 == 0 {
                (px.max(1.0), [0.13, 0.24, 0.43, 0.75])
            } else {
                (px.max(1.0), [0.06, 0.12, 0.23, 0.65])
            };
            let y = if k == 0 {
                (cy - line_h * 0.5).round()
            } else {
                (cy + k as f32 * minor).round()
            };
            self.hud.rect(0.0, y, w, line_h, color);
        }
        // Zona segura en la que puede vivir el minimapa.
        let safe_color = [0.22, 0.42, 0.7, 0.35];
        self.hud
            .rect(safe, safe, w - safe * 2.0, px.max(1.0), safe_color);
        self.hud.rect(
            safe,
            h - safe - px.max(1.0),
            w - safe * 2.0,
            px.max(1.0),
            safe_color,
        );
        self.hud
            .rect(safe, safe, px.max(1.0), h - safe * 2.0, safe_color);
        self.hud.rect(
            w - safe - px.max(1.0),
            safe,
            px.max(1.0),
            h - safe * 2.0,
            safe_color,
        );
        self.hud.text_shadow(
            (cx + 8.0 * px).round(),
            (cy + 6.0 * px).round(),
            px,
            [0.62, 0.78, 1.0, 1.0],
            "0,0",
        );
        self.hud.text_shadow(
            (safe + 8.0 * px).round(),
            (safe + 8.0 * px).round(),
            px,
            [0.55, 0.68, 0.86, 1.0],
            "X →",
        );
        self.hud.text_shadow(
            (safe + 8.0 * px).round(),
            (safe + 19.0 * px).round(),
            px,
            [0.55, 0.68, 0.86, 1.0],
            "Y ↓",
        );

        // HUD de ejemplo: salud y hotbar. El minimapa se dibuja después para
        // respetar el mismo orden de capas que el HUD real. La hotbar queda
        // por encima de la fila de botones para que no se solapen.
        let bar_w = 160.0 * px;
        let bar_h = 14.0 * px;
        let bx = 16.0 * px;
        let slots = 5usize;
        let slot = (40.0 * px).round();
        let slot_gap = (4.0 * px).round();
        let hotbar_w = slots as f32 * slot + (slots as f32 - 1.0) * slot_gap;
        let hotbar_x = ((w - hotbar_w) * 0.5).round();
        let hotbar_y = (h - 22.0 * px - slot - 48.0 * px).round();
        let by = (hotbar_y - 8.0 * px - bar_h).round();
        self.hud.rect(bx, by, bar_w, bar_h, [0.15, 0.15, 0.18, 0.9]);
        self.hud
            .rect(bx, by, bar_w * 0.82, bar_h, [0.2, 0.8, 0.3, 0.95]);
        self.hud.text(
            bx + 4.0 * px,
            by + 3.0 * px,
            px,
            [1.0, 1.0, 1.0, 1.0],
            "HP 82",
        );
        for i in 0..slots {
            let sx = hotbar_x + i as f32 * (slot + slot_gap);
            self.hud.rect(
                sx,
                hotbar_y,
                slot,
                slot,
                if i == 0 {
                    [0.45, 0.52, 0.68, 0.95]
                } else {
                    [0.09, 0.13, 0.21, 0.92]
                },
            );
            self.hud.rect(
                sx,
                hotbar_y,
                slot,
                px.max(1.0),
                if i == 0 {
                    [0.85, 0.92, 1.0, 1.0]
                } else {
                    [0.38, 0.46, 0.6, 0.8]
                },
            );
            let number = (i + 1).to_string();
            self.hud.text_shadow(
                (sx + 3.0 * px).round(),
                (hotbar_y + 3.0 * px).round(),
                px,
                [0.9, 0.94, 1.0, 1.0],
                &number,
            );
            // Icono de arma de ejemplo, sin depender de assets.
            if i == 0 {
                self.hud.rect(
                    sx + 13.0 * px,
                    hotbar_y + 18.0 * px,
                    14.0 * px,
                    4.0 * px,
                    [1.0, 0.9, 0.5, 1.0],
                );
                self.hud.rect(
                    sx + 21.0 * px,
                    hotbar_y + 14.0 * px,
                    5.0 * px,
                    8.0 * px,
                    [1.0, 0.9, 0.5, 1.0],
                );
            }
        }
        self.hud.text_shadow(
            hotbar_x.round(),
            (hotbar_y - 10.0 * px).round(),
            px,
            [0.62, 0.72, 0.88, 1.0],
            "Slots de ejemplo",
        );
        if let Err(err) = self.hud.draw(gl) {
            log::error!("editor minimapa fondo: {err}");
        }

        let sample = PlayerView {
            feet: self.world_data.spawn(),
            yaw_deg: 35.0,
            body_yaw_deg: 35.0,
            pitch_deg: 0.0,
            walk_phase: 0.0,
            walk_amount: 0.0,
            move_forward: 0.0,
            move_side: 0.0,
            crouch: 0.0,
            slide: 0.0,
            first_person: true,
            air: 0.0,
            melee: 0.0,
            health: 82.0,
            death: 0.0,
            ragdoll: None,
            mod_pose: self.preview_pose,
        };
        self.draw_minimap_at(
            gl,
            width,
            height,
            &sample,
            editor.draft_x,
            editor.draft_y,
            GameMode::Ffa,
            false,
        );

        // Capa superior: crosshair, título, ayuda, botones y confirmación.
        // El minimapa desactiva BLEND al terminar; hay que reactivarlo para
        // las sombras y los fondos translúcidos de esta capa.
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.begin(w, h);
        let crosshair = hud::CrosshairPose::from_state(
            hud::CrosshairState {
                time: self.last_frame_time,
                ..Default::default()
            },
            px,
        );
        self.hud.crosshair(crosshair);
        let title = "Posición del minimapa";
        let title_px = mpx * 1.5;
        let title_x = ((w - self.hud.text_width(title_px, title)) * 0.5).round();
        self.hud.text_shadow(
            title_x,
            (safe + 8.0 * px).round(),
            title_px,
            [0.96, 0.98, 1.0, 1.0],
            title,
        );
        let help = "Arrastra el minimapa para colocarlo. El origen 0,0 está en el centro.";
        let help_px = px.min(self.hud.text_pixel_to_fit((w - 32.0 * px).max(1.0), help));
        let help_x = ((w - self.hud.text_width(help_px, help)) * 0.5).round();
        self.hud.text_shadow(
            help_x,
            (safe + 8.0 * px + 12.0 * title_px).round(),
            help_px,
            [0.66, 0.78, 0.94, 1.0],
            help,
        );
        self.hud.text_shadow(
            (safe + 8.0 * px).round(),
            (hotbar_y - 40.0 * px).round(),
            px,
            [0.55, 0.68, 0.86, 1.0],
            &format!("Posición {:.2}, {:.2}", editor.draft_x, editor.draft_y),
        );

        if editor.toast_timer > 0.0 {
            let msg = "Posición del minimapa aplicada";
            let msg_px = mpx.min(self.hud.text_pixel_to_fit((w - 80.0 * px).max(1.0), msg));
            let msg_w = self.hud.text_width(msg_px, msg);
            let toast_w = msg_w + 24.0 * px;
            let toast_x = ((w - toast_w) * 0.5).round();
            let toast_y = (safe + 62.0 * px).round();
            self.hud.rect(
                toast_x,
                toast_y,
                toast_w,
                22.0 * px,
                [0.08, 0.25, 0.12, 0.96],
            );
            self.hud.text_shadow(
                (toast_x + 12.0 * px).round(),
                (toast_y + 7.0 * px).round(),
                msg_px,
                [0.7, 1.0, 0.75, 1.0],
                msg,
            );
        }

        let mut result = MinimapEditorAction::None;
        for (index, (label, requested)) in [
            ("Aplicar", MinimapEditorAction::Apply),
            ("Restaurar", MinimapEditorAction::Restore),
            ("Salir", MinimapEditorAction::Exit),
        ]
        .into_iter()
        .enumerate()
        {
            let bx = start_x + index as f32 * (button_w + gap);
            let hover = mouse.0 >= bx
                && mouse.0 <= bx + button_w
                && mouse.1 >= button_y
                && mouse.1 <= button_y + button_h;
            let color = match requested {
                MinimapEditorAction::Apply if hover => [0.18, 0.52, 0.3, 0.98],
                MinimapEditorAction::Apply => [0.12, 0.34, 0.21, 0.96],
                _ if hover => [0.28, 0.4, 0.62, 0.98],
                _ => [0.12, 0.18, 0.29, 0.96],
            };
            self.hud.rect(bx, button_y, button_w, button_h, color);
            let label_px = mpx.min(self.hud.text_pixel_to_fit(button_w - 12.0 * px, label));
            let label_x = bx + (button_w - self.hud.text_width(label_px, label)).max(0.0) * 0.5;
            self.hud.text_shadow(
                label_x.round(),
                (button_y + (button_h - 7.0 * label_px) * 0.5).round(),
                label_px,
                [1.0, 1.0, 1.0, 1.0],
                label,
            );
            if clicked && hover {
                result = requested;
            }
        }
        if let Err(err) = self.hud.draw(gl) {
            log::error!("editor minimapa: {err}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
        result
    }

    /// Editor visual de los controles táctiles.
    ///
    /// La pantalla real se dibuja en miniatura dentro de un lienzo para que
    /// los paneles (lista, tamaño y botones) no tapen los controles y se
    /// pueda arrastrar cualquiera, también los de la derecha. El arrastre se
    /// convierte en desplazamientos normalizados, igual que los que se
    /// guardan en `settings.json`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_touch_editor(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        mouse_down: bool,
        editor: &mut TouchEditorState,
    ) -> TouchEditorAction {
        let (w, h) = (width as f32, height as f32);
        if w <= 0.0 || h <= 0.0 {
            return TouchEditorAction::None;
        }
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        let safe = (12.0 * px).max(6.0);

        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }

        // Fondo de la pantalla, por debajo de todo lo demás: si se dibuja al
        // final tapa la lista de visibilidad, que se pinta antes.
        self.hud.rect(0.0, 0.0, w, h, [0.018, 0.032, 0.065, 1.0]);

        // Barra inferior: el control de tamaño por encima de los botones.
        let button_h = (38.0 * px).max(26.0);
        let button_w = (170.0 * px).min((w - 80.0 * px) / 3.0).max(90.0);
        let gap = (12.0 * px).max(6.0);
        let total_w = button_w * 3.0 + gap * 2.0;
        let start_x = ((w - total_w) * 0.5).round();
        let button_y = (h - safe - button_h - 8.0 * px).round();
        let slider_y = (button_y - 26.0 * px).round();

        // Lista de controles a la derecha: una fila por control, con su
        // visibilidad; tocar la fila la alterna.
        let list_w = (190.0 * px).clamp(120.0, (w * 0.34).max(120.0));
        let list_x = (w - safe - list_w).round();
        let list_top = (safe + 54.0 * px).round();
        let list_bottom = (slider_y - 14.0 * px).max(list_top + 40.0);
        let targets: Vec<TouchTarget> = TouchTarget::all().collect();
        let row_gap = (4.0 * px).max(2.0);
        let row_h =
            (((list_bottom - list_top) / targets.len() as f32) - row_gap).clamp(18.0, 44.0 * px);

        // Lienzo de previsualización: la pantalla completa, escalada para
        // caber entre el título y la barra de tamaño.
        let pane_x = safe;
        let pane_y = list_top;
        let pane_w = (list_x - 16.0 * px - pane_x).max(60.0);
        let pane_h = (list_bottom - pane_y).max(60.0);
        let view_scale = ((pane_w / w).min(pane_h / h)).max(0.001);
        let view_w = w * view_scale;
        let view_h = h * view_scale;
        let view_x = pane_x + (pane_w - view_w) * 0.5;
        let view_y = pane_y + (pane_h - view_h) * 0.5;

        // Layout con el borrador (solo lo visible) y el mismo layout sin
        // desplazamientos: sobre él se miden los dx/dy del arrastre.
        let hud_scale = ui_scale(w, h);
        let preview = TouchLayout::with_settings(w, h, hud_scale, &editor.draft);
        let mut zeroed = editor.draft.clone();
        for cfg in zeroed.buttons.values_mut() {
            cfg.dx = 0.0;
            cfg.dy = 0.0;
        }
        zeroed.joy.dx = 0.0;
        zeroed.joy.dy = 0.0;
        let base = TouchLayout::with_settings(w, h, hud_scale, &zeroed);

        let to_screen = |pos: (f32, f32)| -> Option<(f32, f32)> {
            let sx = (pos.0 - view_x) / view_scale;
            let sy = (pos.1 - view_y) / view_scale;
            if sx >= 0.0 && sx <= w && sy >= 0.0 && sy <= h {
                Some((sx, sy))
            } else {
                None
            }
        };

        // --- Arrastre de controles dentro del lienzo --------------------
        let hit = to_screen(mouse).and_then(|(sx, sy)| {
            preview
                .hit_button(sx, sy)
                .map(TouchTarget::Button)
                .or_else(|| {
                    let (jx, jy, jr) = preview.joy;
                    let over_joy = jr > 0.0 && (sx - jx).hypot(sy - jy) <= jr;
                    over_joy.then_some(TouchTarget::Joystick)
                })
        });
        if clicked {
            if let Some(target) = hit {
                if let Some(center) = touch_target_center(&preview, target)
                    && let Some((sx, sy)) = to_screen(mouse)
                {
                    editor.selected = Some(target);
                    editor.drag = Some((target, [sx - center.0, sy - center.1]));
                }
            } else if to_screen(mouse).is_some() {
                editor.selected = None;
            }
        }
        if !mouse_down {
            editor.drag = None;
        } else if let Some((target, offset)) = editor.drag
            && let Some((sx, sy)) = to_screen(mouse)
            && let Some(base_center) = touch_target_center(&base, target)
        {
            // El centro sigue al puntero, recortado a los bordes de la
            // pantalla, y se traduce al desplazamiento normalizado.
            let (mut cx, mut cy) = (sx - offset[0], sy - offset[1]);
            match target {
                TouchTarget::Joystick => {
                    let r = base.joy.2.max(1.0);
                    cx = cx.clamp(r, (w - r).max(r));
                    cy = cy.clamp(r, (h - r).max(r));
                }
                TouchTarget::Button(button) => {
                    if let Some((_, rect)) = base.buttons.iter().find(|(other, _)| *other == button)
                    {
                        cx = cx.clamp(rect.2 * 0.5, (w - rect.2 * 0.5).max(rect.2 * 0.5));
                        cy = cy.clamp(rect.3 * 0.5, (h - rect.3 * 0.5).max(rect.3 * 0.5));
                    }
                }
            }
            let mut cfg = touch_cfg_of(&editor.draft, target);
            cfg.dx = ((cx - base_center.0) / w).clamp(-0.5, 0.5);
            cfg.dy = ((cy - base_center.1) / h).clamp(-0.5, 0.5);
            touch_set_cfg(&mut editor.draft, target, cfg);
        }

        // --- Tamaño global ---------------------------------------------
        let size_label = "Tamaño";
        let size_label_px = mpx.min(self.hud.text_pixel_to_fit(140.0 * px, size_label));
        let slider_x = (safe + self.hud.text_width(size_label_px, size_label) + 10.0 * px).round();
        let slider_w = ((w - slider_x - safe - 84.0 * px).max(80.0)).min(360.0 * px);
        let size_frac = ((editor.draft.size - 0.6) / 1.0).clamp(0.0, 1.0);
        let track_y = (slider_y + 8.0 * px).round();
        let track_h = (5.0 * px).max(6.0);
        let size_hover = mouse.0 >= slider_x - 8.0 * px
            && mouse.0 <= slider_x + slider_w + 8.0 * px
            && mouse.1 >= track_y - 10.0 * px
            && mouse.1 <= track_y + track_h + 8.0 * px;
        // Solo si no hay un control en arrastre: pasar el dedo por la barra
        // mientras se arrastra un botón no debe cambiar el tamaño.
        if mouse_down && size_hover && editor.drag.is_none() {
            let t = ((mouse.0 - slider_x) / slider_w).clamp(0.0, 1.0);
            editor.draft.size = ((0.6 + t) * 20.0).round() / 20.0;
        }

        // --- Lista: dibujo y alterna de visibilidad en el mismo pase -----
        let mut result = TouchEditorAction::None;
        for (index, target) in targets.iter().enumerate() {
            let ry = list_top + index as f32 * (row_h + row_gap);
            if ry + row_h > list_bottom + 1.0 {
                continue;
            }
            let hover = mouse.0 >= list_x
                && mouse.0 <= list_x + list_w
                && mouse.1 >= ry
                && mouse.1 <= ry + row_h;
            let cfg = touch_cfg_of(&editor.draft, *target);
            let selected = editor.selected == Some(*target);
            let bg = if selected {
                [0.22, 0.36, 0.58, 0.96]
            } else if hover {
                [0.13, 0.19, 0.29, 0.92]
            } else {
                [0.09, 0.12, 0.18, 0.9]
            };
            self.hud.rect(list_x, ry, list_w, row_h, bg);
            if selected {
                self.hud
                    .rect(list_x, ry, 3.0 * px, row_h, [0.55, 0.75, 1.0, 0.95]);
            }
            let label_px = mpx.min(self.hud.text_pixel_to_fit(list_w * 0.55, target.label()));
            self.hud.text_shadow(
                list_x + 9.0 * px,
                (ry + row_h * 0.5 - 3.5 * label_px).round(),
                label_px,
                [0.92, 0.96, 1.0, 1.0],
                target.label(),
            );
            let state = if cfg.visible { "Visible" } else { "Oculto" };
            let state_px = mpx.min(self.hud.text_pixel_to_fit(list_w * 0.36, state));
            let state_x = list_x + list_w - 8.0 * px - self.hud.text_width(state_px, state);
            self.hud.text_shadow(
                state_x.round(),
                (ry + row_h * 0.5 - 3.5 * state_px).round(),
                state_px,
                if cfg.visible {
                    [0.6, 0.95, 0.7, 1.0]
                } else {
                    [0.9, 0.6, 0.5, 1.0]
                },
                state,
            );
            if clicked && hover {
                editor.selected = Some(*target);
                let mut toggled = cfg;
                toggled.visible = !toggled.visible;
                touch_set_cfg(&mut editor.draft, *target, toggled);
            }
        }

        // --- Lienzo y controles en miniatura ----------------------------
        self.hud
            .rect(pane_x, pane_y, pane_w, pane_h, [0.03, 0.05, 0.09, 1.0]);
        self.hud
            .rect(view_x, view_y, view_w, view_h, [0.055, 0.085, 0.135, 1.0]);
        let frame = [0.32, 0.48, 0.74, 0.9];
        let line = px.max(1.0);
        self.hud.rect(view_x, view_y, view_w, line, frame);
        self.hud
            .rect(view_x, view_y + view_h - line, view_w, line, frame);
        self.hud.rect(view_x, view_y, line, view_h, frame);
        self.hud
            .rect(view_x + view_w - line, view_y, line, view_h, frame);

        let map_x = |v: f32| view_x + v * view_scale;
        let map_y = |v: f32| view_y + v * view_scale;
        let map_s = |v: f32| v * view_scale;
        let rim_selected = [1.0, 0.85, 0.4, 1.0];
        let rim_normal = [0.55, 0.66, 0.85, 0.75];
        for (button, rect) in &preview.buttons {
            let (bx, by) = (map_x(rect.0), map_y(rect.1));
            let (bw, bh) = (map_s(rect.2), map_s(rect.3));
            let is_selected = editor.selected == Some(TouchTarget::Button(*button));
            let fill = if is_selected {
                [0.28, 0.22, 0.1, 0.85]
            } else {
                [0.06, 0.09, 0.14, 0.85]
            };
            self.hud.rect(bx, by, bw, bh, fill);
            let rim = if is_selected {
                rim_selected
            } else {
                rim_normal
            };
            let r = (2.0 * px * view_scale).max(1.0);
            self.hud.rect(bx, by, bw, r, rim);
            self.hud.rect(bx, by + bh - r, bw, r, rim);
            self.hud.rect(bx, by, r, bh, rim);
            self.hud.rect(bx + bw - r, by, r, bh, rim);
            // La etiqueta debe caber dentro del botón en miniatura: con un
            // suelo fijo de 7 px salía más grande que el propio botón y se
            // montaba con los vecinos. Mínimo 2 px, que es lo que cabe con
            // el font de píxeles del HUD (a 1 px es ilegible).
            let label_px = self
                .hud
                .text_pixel_to_fit((bw * 0.92).max(1.0), button.label())
                .round()
                .clamp(2.0, (mpx * view_scale * 2.0).max(2.0));
            let tw = self.hud.text_width(label_px, button.label());
            self.hud.text_shadow(
                (bx + (bw - tw) * 0.5).round(),
                (by + (bh - 7.0 * label_px) * 0.5).round(),
                label_px,
                [1.0, 1.0, 1.0, 0.95],
                button.label(),
            );
        }
        let (jx, jy, jr) = preview.joy;
        if jr > 0.0 {
            let (cx, cy, r) = (map_x(jx), map_y(jy), map_s(jr));
            let is_selected = editor.selected == Some(TouchTarget::Joystick);
            let rim = if is_selected {
                rim_selected
            } else {
                rim_normal
            };
            let fill = if is_selected {
                [0.28, 0.22, 0.1, 0.7]
            } else {
                [0.05, 0.07, 0.1, 0.6]
            };
            let band = (2.0 * px * view_scale).max(1.0);
            self.hud.rect(cx - r, cy - r, r * 2.0, r * 2.0, fill);
            self.hud.rect(cx - r, cy - r, r * 2.0, band, rim);
            self.hud.rect(cx - r, cy + r - band, r * 2.0, band, rim);
            self.hud.rect(cx - r, cy - r, band, r * 2.0, rim);
            self.hud.rect(cx + r - band, cy - r, band, r * 2.0, rim);
            let knob = r * 0.45;
            self.hud.rect(
                cx - knob,
                cy - knob,
                knob * 2.0,
                knob * 2.0,
                [0.85, 0.9, 1.0, 0.55],
            );
        }

        // --- Título, ayuda, tamaño, botones y aviso ---------------------
        let title = "Editor de controles táctiles";
        let title_px = mpx * 1.35;
        self.hud
            .text_shadow(safe, safe, title_px, [0.96, 0.98, 1.0, 1.0], title);
        let help = "Arrastra un control para moverlo; toca un nombre de la lista para ocultarlo o mostrarlo.";
        let help_px = px.min(self.hud.text_pixel_to_fit((w - safe * 2.0).max(1.0), help));
        self.hud.text_shadow(
            safe,
            (safe + 14.0 * title_px).round(),
            help_px,
            [0.66, 0.78, 0.94, 1.0],
            help,
        );

        self.hud.text_shadow(
            safe,
            (track_y + (track_h - 7.0 * size_label_px) * 0.5).round(),
            size_label_px,
            [0.85, 0.9, 1.0, 1.0],
            size_label,
        );
        self.hud.rect(
            slider_x,
            track_y,
            slider_w,
            track_h,
            [0.06, 0.08, 0.12, 0.98],
        );
        self.hud.rect(
            slider_x,
            track_y,
            slider_w * size_frac,
            track_h,
            [0.35, 0.65, 0.95, 1.0],
        );
        let knob_w = (4.0 * px).max(6.0);
        let knob_h = (7.0 * px).max(10.0);
        let knob_cx = (slider_x + slider_w * size_frac)
            .clamp(slider_x + knob_w * 0.5, slider_x + slider_w - knob_w * 0.5);
        self.hud.rect(
            (knob_cx - knob_w * 0.5).round(),
            (track_y + track_h * 0.5 - knob_h * 0.5).round(),
            knob_w,
            knob_h,
            [0.92, 0.96, 1.0, 1.0],
        );
        let size_text = format!("x{:.2}", editor.draft.size);
        self.hud.text_shadow(
            (slider_x + slider_w + 10.0 * px).round(),
            (track_y + (track_h - 7.0 * mpx) * 0.5).round(),
            mpx,
            [1.0, 0.9, 0.5, 1.0],
            &size_text,
        );

        for (index, (label, requested)) in [
            ("Aplicar", TouchEditorAction::Apply),
            ("Restaurar", TouchEditorAction::Restore),
            ("Salir", TouchEditorAction::Exit),
        ]
        .into_iter()
        .enumerate()
        {
            let bx = start_x + index as f32 * (button_w + gap);
            let hover = mouse.0 >= bx
                && mouse.0 <= bx + button_w
                && mouse.1 >= button_y
                && mouse.1 <= button_y + button_h;
            let color = match requested {
                TouchEditorAction::Apply if hover => [0.18, 0.52, 0.3, 0.98],
                TouchEditorAction::Apply => [0.12, 0.34, 0.21, 0.96],
                _ if hover => [0.28, 0.4, 0.62, 0.98],
                _ => [0.12, 0.18, 0.29, 0.96],
            };
            self.hud.rect(bx, button_y, button_w, button_h, color);
            let label_px = mpx.min(self.hud.text_pixel_to_fit(button_w - 12.0 * px, label));
            let label_x = bx + (button_w - self.hud.text_width(label_px, label)).max(0.0) * 0.5;
            self.hud.text_shadow(
                label_x.round(),
                (button_y + (button_h - 7.0 * label_px) * 0.5).round(),
                label_px,
                [1.0, 1.0, 1.0, 1.0],
                label,
            );
            if clicked && hover {
                result = requested;
            }
        }

        if editor.toast_timer > 0.0 {
            let msg = "Controles táctiles aplicados";
            let msg_px = mpx.min(self.hud.text_pixel_to_fit((w - 80.0 * px).max(1.0), msg));
            let toast_w = self.hud.text_width(msg_px, msg) + 24.0 * px;
            let toast_x = ((w - toast_w) * 0.5).round();
            let toast_y = (safe + 54.0 * px).round();
            self.hud.rect(
                toast_x,
                toast_y,
                toast_w,
                22.0 * px,
                [0.08, 0.25, 0.12, 0.96],
            );
            self.hud.text_shadow(
                (toast_x + 12.0 * px).round(),
                (toast_y + 7.0 * px).round(),
                msg_px,
                [0.7, 1.0, 0.75, 1.0],
                msg,
            );
        }

        if let Err(err) = self.hud.draw(gl) {
            log::error!("editor controles táctiles: {err}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hud(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        stats: &FrameStats,
        view: &PlayerView,
        melee_flash: f32,
        show_fps: bool,
        debug: Option<&DebugInfo>,
    ) {
        let (w, h) = (width as f32, height as f32);
        self.hud.begin(w, h);
        let pixel = self.hud.scale();

        let walk = view.walk_amount.clamp(0.0, 1.35);
        let state = hud::CrosshairState {
            walk,
            sprint: ((walk - 1.0) / 0.35).clamp(0.0, 1.0),
            crouch: view.crouch,
            slide: view.slide,
            phase: view.walk_phase,
            time: stats.ticks as f32 * TICK_DT,
            melee_flash,
        };
        let pose = hud::CrosshairPose::from_state(state, self.hud.scale());
        self.hud.crosshair(pose);

        let health = view.health;

        let (x, y) = (16.0 * pixel, 16.0 * pixel);
        if show_fps || debug.is_some() {
            let text = match stats.fps {
                0 => "FPS --".to_string(),
                fps => format!("FPS {fps}"),
            };

            // Sombra a 1 píxel para que el texto se lea sobre cielos claros.
            self.hud
                .text(x + pixel, y + pixel, pixel, [0.0, 0.0, 0.0, 0.55], &text);
            self.hud.text(x, y, pixel, [0.96, 0.98, 1.0, 1.0], &text);
        }

        let mut info_y = y;
        if show_fps || debug.is_some() {
            info_y += 9.0 * pixel;
        }
        if stats.connection != ConnectionStatus::Offline {
            // La latencia se muestra sola, en milisegundos y por colores,
            // sin el prefijo «Conectado». En reconexión se indica el intento.
            let label = match stats.connection {
                ConnectionStatus::Connected => format!("{} ms", stats.ping_ms),
                ConnectionStatus::Reconnecting => {
                    format!(
                        "Reconectando... (Intento {})",
                        stats.reconnect_attempt.max(1)
                    )
                }
                other => other.label().to_string(),
            };
            let color = match stats.connection {
                ConnectionStatus::Connected if stats.ping_ms > 150 => [1.0, 0.32, 0.30, 1.0],
                ConnectionStatus::Connected if stats.ping_ms > 80 => [1.0, 0.85, 0.35, 1.0],
                other => other.color(),
            };
            self.hud.text(
                x + pixel,
                info_y + pixel,
                pixel,
                [0.0, 0.0, 0.0, 0.55],
                &label,
            );
            self.hud.text(x, info_y, pixel, color, &label);
            info_y += 9.0 * pixel;
        }

        if let Some(dbg) = debug {
            let line_h = 9.0 * pixel;
            let coord = format!("XYZ {:.1} / {:.1} / {:.1}", dbg.pos.x, dbg.pos.y, dbg.pos.z);
            let mem = format!("RAM {:.1} / {:.1} GB", dbg.mem_used_gb, dbg.mem_total_gb);
            let gpu = match dbg.gpu_percent {
                Some(percent) => format!("GPU: {:.0}%", percent.clamp(0.0, 100.0)),
                None => "GPU: N/D".to_string(),
            };
            let cpu = format!("CPU {:.0}%", dbg.cpu_percent.clamp(0.0, 100.0));
            let left = [coord, mem, gpu, cpu];

            let mut right: Vec<String> = Vec::new();
            if !dbg.opengl_version.is_empty() {
                right.push(format!("OpenGL {}", dbg.opengl_version));
            }
            let renderer_name = if dbg.opengl_renderer.is_empty() {
                &dbg.gpu_name
            } else {
                &dbg.opengl_renderer
            };
            if !renderer_name.is_empty() {
                right.push(format!("GPU: {renderer_name}"));
            }
            if !dbg.opengl_vendor.is_empty() {
                right.push(format!("Fabricante: {}", dbg.opengl_vendor));
            }
            let os = if dbg.arch.is_empty() {
                dbg.os.clone()
            } else {
                format!("{} ({})", dbg.os, dbg.arch)
            };
            if !os.is_empty() {
                right.push(format!("SO: {os}"));
            }

            let left_w = left
                .iter()
                .map(|line| self.hud.text_width(pixel, line))
                .fold(0.0f32, f32::max);
            // La columna derecha se alinea al borde derecho. Si el texto no
            // cabe junto a la izquierda, se reduce el tamaño de letra.
            let right_room = (w - x * 2.0 - left_w - 16.0 * pixel).max(40.0);
            let right_pixel = right
                .iter()
                .map(|line| self.hud.text_pixel_to_fit(right_room, line))
                .fold(pixel, f32::min)
                .max(1.0);
            let right_w = right
                .iter()
                .map(|line| self.hud.text_width(right_pixel, line))
                .fold(0.0f32, f32::max);
            let rx = (w - x - right_w).max(x);

            let bg_top = (info_y - 3.0 * pixel).max(0.0);
            let rows = left.len().max(right.len()) as f32;
            let bg_h = rows * line_h + 6.0 * pixel;
            self.hud.rect(
                x - 4.0 * pixel,
                bg_top,
                left_w + 8.0 * pixel,
                bg_h,
                [0.0, 0.0, 0.0, 0.45],
            );
            self.hud.rect(
                rx - 4.0 * right_pixel,
                bg_top,
                right_w + 8.0 * right_pixel,
                bg_h,
                [0.0, 0.0, 0.0, 0.45],
            );

            for (i, line) in left.iter().enumerate() {
                let ly = info_y + i as f32 * line_h;
                self.hud
                    .text(x + pixel, ly + pixel, pixel, [0.0, 0.0, 0.0, 0.6], line);
                self.hud.text(x, ly, pixel, [0.92, 0.96, 1.0, 1.0], line);
            }
            for (i, line) in right.iter().enumerate() {
                let ly = info_y + i as f32 * line_h;
                self.hud.text(
                    rx + right_pixel,
                    ly + right_pixel,
                    right_pixel,
                    [0.0, 0.0, 0.0, 0.6],
                    line,
                );
                self.hud
                    .text(rx, ly, right_pixel, [0.82, 0.90, 1.0, 1.0], line);
            }
        }

        // La barra de vida esquina inferior izquierda.
        let px = self.hud.scale();
        let bar_w = 160.0 * px;
        let bar_h = 14.0 * px;
        let bx = 16.0 * px;
        let by = (height as f32) - (32.0 * px);
        self.hud.rect(bx, by, bar_w, bar_h, [0.15, 0.15, 0.18, 0.9]);
        let bar_health = self.health_shown;
        let frac = (bar_health / 100.0).clamp(0.0, 1.0);
        let fill_col = if bar_health > 60.0 {
            [0.2, 0.8, 0.3, 0.95]
        } else if bar_health > 30.0 {
            [0.85, 0.75, 0.2, 0.95]
        } else {
            [0.85, 0.2, 0.2, 0.95]
        };
        self.hud.rect(bx, by, bar_w * frac, bar_h, fill_col);
        let label = format!("HP {:.0}", health);
        self.hud.text(
            bx + 4.0 * px,
            by + 3.0 * px,
            px,
            [1.0, 1.0, 1.0, 1.0],
            &label,
        );

        // Feed de conexión/desconexión: ya no se dibuja aquí. Entradas,
        // salidas y errores de scripts van al chat (`ChatState::system`), que
        // es donde el jugador busca los mensajes de sistema; la esquina
        // superior izquierda queda solo para FPS y panel F3.

        // Controles táctiles: la app monta el overlay solo cuando la pantalla
        // ha visto toques y se está jugando.
        if let Some(overlay) = &self.touch_overlay {
            draw_touch_overlay(&mut self.hud, overlay);
        }

        if let Err(err) = self.hud.draw(gl) {
            log::error!("no se pudo dibujar el HUD: {err}");
        }
    }

    pub fn draw_death_overlay(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        revive_allowed: bool,
        countdown: i32,
    ) {
        let (w, h) = (width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        let bar_h = (h * 0.12).round().max(1.0);
        self.hud.rect(0.0, 0.0, w, bar_h, [0.0, 0.0, 0.0, 1.0]);
        self.hud
            .rect(0.0, h - bar_h, w, bar_h, [0.0, 0.0, 0.0, 1.0]);

        if revive_allowed {
            let text = format!(
                "Pulsa cualquier tecla para revivir ({} s) - Auto",
                countdown
            );
            let text_px = mpx.min(self.hud.text_pixel_to_fit((w - 32.0).max(1.0), &text));
            let text_w = self.hud.text_width(text_px, &text);
            let x = ((w - text_w) * 0.5).round();
            let y = (h * 0.5 - (7.0 * text_px) * 0.5).round();
            // Banda oscura para que el aviso se lea sobre cualquier fondo.
            self.hud.rect(
                0.0,
                (y - 10.0).max(0.0),
                w,
                (7.0 * text_px + 20.0).min(h),
                [0.0, 0.0, 0.0, 0.6],
            );
            self.hud
                .text_shadow(x, y, text_px, [1.0, 1.0, 1.0, 1.0], &text);
        }

        let _ = self.hud.draw(gl);
        unsafe {
            gl.disable(glow::BLEND);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_minimap(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        view: &PlayerView,
        settings: &Settings,
        server_mode: GameMode,
        reverse: bool,
    ) {
        self.draw_minimap_at(
            gl,
            width,
            height,
            view,
            settings.minimap_x,
            settings.minimap_y,
            server_mode,
            reverse,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_minimap_at(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        view: &PlayerView,
        minimap_x: f32,
        minimap_y: f32,
        server_mode: GameMode,
        reverse: bool,
    ) {
        let (w, h) = (width as f32, height as f32);
        let scale = self.hud.scale();
        let (mx, my, size) = minimap_layout(w, h, scale, minimap_x, minimap_y);

        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }

        // Marco (sin recorte): fondo y borde.
        self.hud.begin(w, h);
        self.hud.rect(mx, my, size, size, [0.05, 0.08, 0.12, 0.9]);
        let b = scale.max(1.0);
        let border = [0.8, 0.85, 0.95, 0.9];
        self.hud.rect(mx, my, size, b, border);
        self.hud.rect(mx, my + size - b, size, b, border);
        self.hud.rect(mx, my, b, size, border);
        self.hud.rect(mx + size - b, my, b, size, border);
        if let Err(e) = self.hud.draw(gl) {
            log::error!("minimapa marco: {e}");
        }

        // Contenido rotado y recortado al cuadrado interior. En la vista
        // "cara" (cámara inversa) el mundo gira 180° y la flecha apunta hacia
        // abajo: es una rotación coherente, no un espejo.
        let inset = b.max(1.0);
        let sx = (mx + inset).round() as i32;
        let sy = (h - my - size + inset).round() as i32;
        let ss = (size - inset * 2.0).round().max(1.0) as i32;
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(sx, sy.max(0), ss, ss);
        }
        self.hud.begin(w, h);
        let cx = mx + size * 0.5;
        let cy = my + size * 0.5;
        // 26 bloques de ancho visible: suficiente para orientarse sin que los
        // bloques del mapa de prueba queden como motas.
        let blocks_wide = 26.0;
        let world_scale = size / blocks_wide;
        let yaw = view.yaw_deg.to_radians() + if reverse { std::f32::consts::PI } else { 0.0 };
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let map_point = |x: f32, z: f32| -> [f32; 2] {
            let rx = x - view.feet.x;
            let rz = z - view.feet.z;
            [
                cx + (rx * cos_yaw - rz * sin_yaw) * world_scale,
                cy + (rx * sin_yaw + rz * cos_yaw) * world_scale,
            ]
        };

        let floor = &self.world_data.floor;
        self.hud.quad(
            [
                map_point(floor.min.x, floor.min.y),
                map_point(floor.max.x, floor.min.y),
                map_point(floor.max.x, floor.max.y),
                map_point(floor.min.x, floor.max.y),
            ],
            [0.30, 0.42, 0.25, 0.96],
        );
        for hole in &floor.holes {
            self.hud.quad(
                [
                    map_point(hole.min.x, hole.min.y),
                    map_point(hole.max.x, hole.min.y),
                    map_point(hole.max.x, hole.max.y),
                    map_point(hole.min.x, hole.max.y),
                ],
                [0.05, 0.08, 0.12, 0.98],
            );
        }
        for block in &self.world_data.blocks {
            let t = block.material.tint();
            self.hud.quad(
                [
                    map_point(block.min.x, block.min.z),
                    map_point(block.max.x, block.min.z),
                    map_point(block.max.x, block.max.z),
                    map_point(block.min.x, block.max.z),
                ],
                [t[0], t[1], t[2], 0.98],
            );
        }

        // Flecha del jugador: centrada y hacia arriba, salvo en la vista
        // inversa, donde el mundo gira 180° y la flecha también.
        let len = (size * 0.17).max(12.0 * scale);
        let arrow_yaw = if reverse { 180.0 } else { 0.0 };
        self.hud
            .player_arrow(cx, cy, arrow_yaw, len, [1.0, 0.9, 0.3, 1.0]);

        // Indicadores de equipo (placeholder) dentro del área recortada.
        if server_mode == GameMode::Teams {
            let colors = [[1.0, 0.25, 0.25, 0.95], [0.25, 0.45, 1.0, 0.95]];
            for (i, c) in colors.iter().enumerate() {
                let dx = mx + size * (0.2 + 0.6 * i as f32);
                let dy = my + size * 0.12;
                let d = (3.0 * scale).max(2.0);
                self.hud.rect(dx, dy, d, d, *c);
            }
        }

        if let Err(e) = self.hud.draw(gl) {
            log::error!("minimapa: {e}");
        }
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
        }
    }

    fn draw_scoreboard(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        data: &ScoreboardData<'_>,
    ) {
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let (w, h) = (width as f32, height as f32);
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        // Fuente menor que el resto del HUD: en TAB caben más filas y el
        // nombre de 16 caracteres no obliga a encoger la tabla entera.
        let row_px = (px * 0.8).round().max(1.0);
        let row_h = (row_px * 8.0 + 10.0 * px).max(20.0 * px);
        let panel_w = (740.0 * px).min((w - 24.0 * px).max(1.0));
        // Marcador de equipos: se calcula en el cliente sumando las bajas y
        // muertes del snapshot. En FFA no hay equipos reales y no se muestra.
        let (mut red_kills, mut red_deaths) = (0u32, 0u32);
        let (mut blue_kills, mut blue_deaths) = (0u32, 0u32);
        let mut has_teams = false;
        for p in data.players {
            match p.team {
                Team::Red => {
                    has_teams = true;
                    red_kills = red_kills.saturating_add(p.kills);
                    red_deaths = red_deaths.saturating_add(p.deaths);
                }
                Team::Blue => {
                    has_teams = true;
                    blue_kills = blue_kills.saturating_add(p.kills);
                    blue_deaths = blue_deaths.saturating_add(p.deaths);
                }
                Team::None => {}
            }
        }
        let team_summary =
            has_teams.then_some(((red_kills, red_deaths), (blue_kills, blue_deaths)));
        let team_bar_h = if team_summary.is_some() {
            18.0 * px
        } else {
            0.0
        };
        let max_rows = (((h * 0.82 - 50.0 * px - team_bar_h) / row_h).floor() as usize).max(1);

        let mut rows: Vec<&NetPlayerState> = data.players.iter().collect();
        rows.sort_by(|a, b| {
            b.kills
                .cmp(&a.kills)
                .then(a.deaths.cmp(&b.deaths))
                .then(a.ping_ms.cmp(&b.ping_ms))
                .then(a.name.cmp(&b.name))
        });
        let my_row = data
            .my_id
            .and_then(|id| rows.iter().find(|p| p.id == id).copied());
        let total_rows = rows.len().max(1);
        let truncated = rows.len() > max_rows;
        if truncated {
            rows.truncate(max_rows);
            // El jugador local siempre debe verse en su propia tabla, aunque
            // esté último por K/D; sustituye la última fila visible.
            if let Some(me) = my_row
                && !rows.iter().any(|p| p.id == me.id)
                && let Some(last) = rows.last_mut()
            {
                *last = me;
            }
        }
        let offline_row;
        if rows.is_empty() {
            offline_row = NetPlayerState {
                id: 0,
                name: data.my_name.to_string(),
                pos: glam::Vec3::ZERO,
                vel: glam::Vec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                movement: Default::default(),
                move_dir: glam::Vec2::ZERO,
                knockback: glam::Vec3::ZERO,
                push_vel: glam::Vec3::ZERO,
                eye_height: 1.62,
                health: data.my_health,
                death: None,
                ping_ms: data.my_ping,
                kills: 0,
                deaths: 0,
                team: Default::default(),
            };
            rows.push(&offline_row);
        }

        let panel_h = 50.0 * px + rows.len() as f32 * row_h + 8.0 * px + team_bar_h;
        let bx = ((w - panel_w) * 0.5).round();
        let by = ((h - panel_h) * 0.5).round();
        self.hud
            .rect(bx, by, panel_w, panel_h, [0.04, 0.06, 0.09, 0.92]);
        self.hud
            .rect(bx, by, panel_w, 2.0 * px.max(1.0), [0.55, 0.62, 0.75, 0.9]);

        let title = if truncated {
            format!("Jugadores  ({total_rows}, Tab)")
        } else {
            format!("Jugadores  ({total_rows})")
        };
        let tw = self.hud.text_width(mpx, &title);
        self.hud.text_shadow(
            (bx + (panel_w - tw) * 0.5).round(),
            (by + 10.0 * px).round(),
            mpx,
            [0.92, 0.95, 1.0, 1.0],
            &title,
        );

        if let Some(((red_kills, red_deaths), (blue_kills, blue_deaths))) = team_summary {
            // Marcador de equipos calculado en el cliente sumando las bajas y
            // muertes del snapshot. No requiere mensajes adicionales.
            let gap = 16.0 * px;
            let max_w = (panel_w - 28.0 * px - gap) * 0.5;
            let red_text = format!("Rojo  {red_kills}/{red_deaths}");
            let blue_text = format!("Azul  {blue_kills}/{blue_deaths}");
            let red_px = self.hud.text_pixel_to_fit(max_w, &red_text).min(mpx);
            let blue_px = self.hud.text_pixel_to_fit(max_w, &blue_text).min(mpx);
            let red_w = self.hud.text_width(red_px, &red_text);
            let blue_w = self.hud.text_width(blue_px, &blue_text);
            let bar_y = (by + 28.0 * px).round();
            let x = bx + ((panel_w - red_w - blue_w - gap) * 0.5).round();
            self.hud
                .text_shadow(x, bar_y, red_px, Team::Red.color(), &red_text);
            self.hud.text_shadow(
                x + red_w + gap,
                bar_y,
                blue_px,
                Team::Blue.color(),
                &blue_text,
            );
        }

        let inner = (panel_w - 28.0 * px).max(20.0);
        // Cabeceras y valores comparten columna y alineación (ver
        // `scoreboard_columns`); `pad` deja aire entre columnas para que un
        // número no se pegue al texto de al lado.
        let cols = scoreboard_columns(bx + 14.0 * px, inner, has_teams);
        let pad = 9.0 * px;

        let header_y = (by + 34.0 * px + team_bar_h).round();
        let head_col = [0.65, 0.72, 0.85, 1.0];
        for (label, col) in cols.headers() {
            score_cell(&mut self.hud, col, pad, header_y, row_px, head_col, label);
        }

        let rows_y = (by + 48.0 * px + team_bar_h).round();
        for (i, p) in rows.iter().enumerate() {
            let ry = rows_y + i as f32 * row_h;
            // El fallback offline (id 0) también es "yo": resáltalo como tal.
            let is_me =
                data.my_id == Some(p.id) || (data.my_id.is_none() && p.id == 0 && rows.len() == 1);
            let bg = if is_me {
                [0.18, 0.27, 0.42, 0.95]
            } else if i % 2 == 0 {
                [0.10, 0.13, 0.18, 0.88]
            } else {
                [0.07, 0.09, 0.13, 0.88]
            };
            self.hud
                .rect(bx + 8.0 * px, ry, panel_w - 16.0 * px, row_h, bg);

            let text_y = (ry + (row_h - 7.0 * row_px) * 0.5).round();
            let name = if p.name.is_empty() {
                data.my_name
            } else {
                p.name.as_str()
            };
            let name_col = if is_me {
                [1.0, 0.9, 0.45, 1.0]
            } else {
                p.team.color()
            };
            let npx = self
                .hud
                .text_pixel_to_fit(cols.name.w - pad, name)
                .min(row_px);
            let label = if is_me {
                format!("> {name}")
            } else {
                name.to_string()
            };
            score_cell(&mut self.hud, cols.name, pad, text_y, npx, name_col, &label);

            if let Some(team_col) = cols.team {
                // En un partido por equipos, quien no tiene equipo asignado
                // sale como «—»: «FFA» en la columna Equipo no aclaraba nada.
                let team_text = match p.team {
                    Team::None => "—",
                    other => other.label(),
                };
                score_cell(
                    &mut self.hud,
                    team_col,
                    pad,
                    text_y,
                    row_px,
                    p.team.color(),
                    team_text,
                );
            }

            let kills = p.kills.to_string();
            let kills_px = self
                .hud
                .text_pixel_to_fit(cols.kills.w - pad, &kills)
                .min(row_px);
            score_cell(
                &mut self.hud,
                cols.kills,
                pad,
                text_y,
                kills_px,
                [0.9, 0.92, 1.0, 1.0],
                &kills,
            );

            let deaths = p.deaths.to_string();
            let deaths_px = self
                .hud
                .text_pixel_to_fit(cols.deaths.w - pad, &deaths)
                .min(row_px);
            score_cell(
                &mut self.hud,
                cols.deaths,
                pad,
                text_y,
                deaths_px,
                [0.82, 0.85, 0.92, 1.0],
                &deaths,
            );

            let (state, state_col) = if p.health > 0.0 {
                ("Vivo", [0.5, 0.95, 0.6, 1.0])
            } else {
                ("Muerto", [1.0, 0.5, 0.45, 1.0])
            };
            score_cell(
                &mut self.hud,
                cols.state,
                pad,
                text_y,
                row_px,
                state_col,
                state,
            );

            let ping = if is_me && p.ping_ms == 0 {
                data.my_ping
            } else {
                p.ping_ms
            };
            let ping_text = if ping == 0 {
                "--".to_string()
            } else {
                format!("{ping} ms")
            };
            let ping_px = self
                .hud
                .text_pixel_to_fit(cols.ping.w - pad, &ping_text)
                .min(row_px);
            let ping_col = if ping == 0 {
                [0.6, 0.65, 0.7, 1.0]
            } else if ping < 80 {
                [0.5, 0.95, 0.6, 1.0]
            } else if ping < 160 {
                [0.95, 0.9, 0.45, 1.0]
            } else {
                [1.0, 0.55, 0.45, 1.0]
            };
            score_cell(
                &mut self.hud,
                cols.ping,
                pad,
                text_y,
                ping_px,
                ping_col,
                &ping_text,
            );
        }

        let _ = self.hud.draw(gl);
        unsafe {
            gl.disable(glow::BLEND);
        }
    }
    /// Mapa completo (M): terreno estático visto desde arriba, marcadores en
    /// su posición real, paneo con el ratón y zoom con la rueda. El marco es
    /// rectangular para aprovechar la pantalla; el contenido mantiene la
    /// proporción del mundo.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_full_map(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        view: &PlayerView,
        players: &[NetPlayerState],
        my_id: Option<u32>,
        zoom: f32,
        pan: &mut glam::Vec2,
        mouse: (f32, f32),
        clicked: bool,
        mouse_down: bool,
        reverse: bool,
    ) -> MapAction {
        let (w, h) = (width as f32, height as f32);
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let mpx = hud::text_scale_from(px);
        let b = 2.0 * px.max(1.0);
        let gap = 10.0 * px;
        let margin = 24.0 * px;
        let title_h = 10.0 * px;
        let btn_h = (36.0 * px).max(24.0);

        // Viewport rectangular 3:2, con sitio para el título y los botones.
        // Usa todo el alto disponible: `max_h` ya descuenta título, gaps,
        // botones y márgenes, y el ancho no puede pasarse de la pantalla.
        // Un tope anterior del 58 % de la altura dejaba el mapa a medias en
        // móviles de alta densidad.
        let max_w = (w - margin * 2.0).max(160.0);
        let max_h = (h - margin * 2.0 - title_h - gap * 2.0 - btn_h).max(120.0);
        let mut map_h = max_h;
        let mut map_w = map_h * 1.5;
        if map_w > max_w {
            map_w = max_w;
            map_h = map_w / 1.5;
        }
        let map_x = ((w - map_w) * 0.5).round();
        let map_y = (margin + title_h + gap).round();
        let view_x = map_x + b;
        let view_y = map_y + b;
        let view_w = (map_w - b * 2.0).max(1.0);
        let view_h = (map_h - b * 2.0).max(1.0);

        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.rect(0.0, 0.0, w, h, [0.015, 0.025, 0.045, 0.9]);
        self.hud.rect(
            map_x - b,
            map_y - b,
            map_w + b * 2.0,
            map_h + b * 2.0,
            [0.55, 0.62, 0.75, 0.95],
        );
        self.hud
            .rect(map_x, map_y, map_w, map_h, [0.035, 0.06, 0.09, 1.0]);

        let title = format!("Mapa completo   X{zoom:.1}   Arrastra para mover");
        let title_px = mpx.min(self.hud.text_pixel_to_fit(w - margin * 2.0, &title));
        let tw = self.hud.text_width(title_px, &title);
        self.hud.text_shadow(
            ((w - tw) * 0.5).round(),
            (margin * 0.5).round(),
            title_px,
            [0.92, 0.95, 1.0, 1.0],
            &title,
        );

        // Botones anclados bajo el mapa, siempre dentro de la pantalla.
        let btn_w = (((w - margin * 2.0 - gap * 2.0) / 3.0).min(190.0 * px)).max(54.0);
        let row_w = btn_w * 3.0 + gap * 2.0;
        let row_x = ((w - row_w) * 0.5).round();
        let row_y = (map_y + map_h + gap).round();
        let labels = ["Acercar +", "Alejar -", "Salir (M)"];
        let mut action = MapAction::None;
        for (i, label) in labels.iter().enumerate() {
            let bx = row_x + i as f32 * (btn_w + gap);
            let hover = mouse.0 >= bx
                && mouse.0 <= bx + btn_w
                && mouse.1 >= row_y
                && mouse.1 <= row_y + btn_h;
            let col = if hover {
                [0.46, 0.47, 0.5, 0.98]
            } else {
                [0.24, 0.25, 0.28, 0.96]
            };
            self.hud.rect(bx, row_y, btn_w, btn_h, col);
            self.hud
                .rect(bx, row_y, btn_w, 2.0 * px, [0.68, 0.68, 0.70, 0.95]);
            let lpx = self
                .hud
                .text_pixel_to_fit(btn_w - 8.0 * px, label)
                .min(px.max(1.0));
            let lw = self.hud.text_width(lpx, label);
            self.hud.text_shadow(
                (bx + (btn_w - lw) * 0.5).round(),
                (row_y + btn_h * 0.5 - 3.5 * lpx).round(),
                lpx,
                [1.0, 1.0, 1.0, 1.0],
                label,
            );
            if clicked && hover {
                action = match i {
                    0 => MapAction::ZoomIn,
                    1 => MapAction::ZoomOut,
                    _ => MapAction::Close,
                };
            }
        }
        if let Err(e) = self.hud.draw(gl) {
            log::error!("mapa: {e}");
        }

        // Geometría del mundo y límites del paneo. La escala usa el lado que
        // menos encaja para que el mapa completo quepa entero a zoom 1.
        let floor = &self.world_data.floor;
        let floor_w = (floor.max.x - floor.min.x).max(0.001);
        let floor_h = (floor.max.y - floor.min.y).max(0.001);
        let floor_center = (floor.min + floor.max) * 0.5;
        let zoom = zoom.clamp(1.0, 4.0);
        let fit_scale = (view_w / floor_w).min(view_h / floor_h);
        let world_scale = fit_scale * zoom;
        let visible_half = glam::Vec2::new(view_w * 0.5 / world_scale, view_h * 0.5 / world_scale);
        let floor_half = glam::Vec2::new(floor_w * 0.5, floor_h * 0.5);
        let limit = glam::Vec2::new(
            (floor_half.x - visible_half.x).max(0.0),
            (floor_half.y - visible_half.y).max(0.0),
        );

        // Arrastre con el botón izquierdo dentro del viewport.
        let inside_viewport = mouse.0 >= view_x
            && mouse.0 <= view_x + view_w
            && mouse.1 >= view_y
            && mouse.1 <= view_y + view_h;
        if clicked && inside_viewport {
            self.map_drag_last = Some(mouse);
        }
        if !mouse_down {
            self.map_drag_last = None;
        } else if let Some(last) = self.map_drag_last {
            // Con el mapa girado 180° el desplazamiento visual se invierte;
            // así el terreno sigue al ratón en ambos sentidos.
            let sign = if reverse { -1.0 } else { 1.0 };
            pan.x -= sign * (mouse.0 - last.0) / world_scale;
            pan.y -= sign * (mouse.1 - last.1) / world_scale;
            self.map_drag_last = Some(mouse);
        }
        pan.x = pan.x.clamp(-limit.x, limit.x);
        pan.y = pan.y.clamp(-limit.y, limit.y);
        let world_center = floor_center + *pan;

        // Contenido recortado al interior del marco.
        let sx = view_x.round() as i32;
        let sy = (h - view_y - view_h).round() as i32;
        let sw = view_w.round().max(1.0) as i32;
        let sh = view_h.round().max(1.0) as i32;
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(sx, sy.max(0), sw, sh);
        }
        self.hud.begin(w, h);
        let map_cx = map_x + map_w * 0.5;
        let map_cy = map_y + map_h * 0.5;
        // Rotación de 180° alrededor del centro del mapa en la vista inversa;
        // no se refleja ningún eje.
        let map_angle = if reverse { std::f32::consts::PI } else { 0.0 };
        let (sin_map, cos_map) = map_angle.sin_cos();
        let map_point = |x: f32, z: f32| -> [f32; 2] {
            let dx = (x - world_center.x) * world_scale;
            let dz = (z - world_center.y) * world_scale;
            [
                map_cx + dx * cos_map - dz * sin_map,
                map_cy + dx * sin_map + dz * cos_map,
            ]
        };

        self.hud.quad(
            [
                map_point(floor.min.x, floor.min.y),
                map_point(floor.max.x, floor.min.y),
                map_point(floor.max.x, floor.max.y),
                map_point(floor.min.x, floor.max.y),
            ],
            [0.30, 0.42, 0.25, 1.0],
        );
        for hole in &floor.holes {
            self.hud.quad(
                [
                    map_point(hole.min.x, hole.min.y),
                    map_point(hole.max.x, hole.min.y),
                    map_point(hole.max.x, hole.max.y),
                    map_point(hole.min.x, hole.max.y),
                ],
                [0.04, 0.07, 0.1, 1.0],
            );
        }
        for block in &self.world_data.blocks {
            let t = block.material.tint();
            self.hud.quad(
                [
                    map_point(block.min.x, block.min.z),
                    map_point(block.max.x, block.min.z),
                    map_point(block.max.x, block.max.z),
                    map_point(block.min.x, block.max.z),
                ],
                [t[0], t[1], t[2], 1.0],
            );
        }

        // Marcadores remotos; el local siempre se dibuja desde la vista para
        // que la flecha no desaparezca si aún no ha llegado el snapshot.
        let len = (12.0 * px).max(7.0);
        for p in players {
            if Some(p.id) == my_id {
                continue;
            }
            let [mxp, myp] = map_point(p.pos.x, p.pos.z);
            let d = (4.0 * px).max(3.0);
            let color = if p.health <= 0.0 {
                [0.45, 0.47, 0.5, 0.95]
            } else {
                p.team.color()
            };
            self.hud.rect(mxp - d * 0.5, myp - d * 0.5, d, d, color);
        }
        let [mxp, myp] = map_point(view.feet.x, view.feet.z);
        let arrow_yaw = view.yaw_deg + if reverse { 180.0 } else { 0.0 };
        self.hud
            .player_arrow(mxp, myp, arrow_yaw, len, [1.0, 0.9, 0.3, 1.0]);

        if let Err(e) = self.hud.draw(gl) {
            log::error!("mapa terreno: {e}");
        }
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
        }
        action
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_find_server(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        servers: &[crate::net::LanServer],
        selected: &mut usize,
        text_fields: &mut TextFields,
        scanning: bool,
        notice: Option<&str>,
    ) -> MenuAction {
        text_fields.clear_layouts();
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let mpx = hud::text_scale_from(px);
        let (w, h) = (width as f32, height as f32);
        let cx = (w * 0.5).round();
        hud.rect(0.0, 0.0, w, h, [0.02, 0.03, 0.06, 0.78]);

        let title = "Buscar servidor";
        let title_px = mpx * 2.0;
        let title_y = (h * 0.08).round().max(8.0 * px);
        centered_shadow(hud, cx, title_y, title_px, [0.9, 0.95, 1.0, 1.0], title);
        if let Some(message) = notice {
            let npx = hud
                .text_pixel_to_fit((w - 32.0 * px).max(1.0), message)
                .min(mpx);
            centered_shadow(
                hud,
                cx,
                (title_y + title_px * 9.0 + 8.0 * px).round(),
                npx,
                [1.0, 0.45, 0.4, 1.0],
                message,
            );
        }

        let mut action = MenuAction::None;
        let list_w = (520.0 * px).min((w - 32.0 * px).max(200.0));
        let lx = (cx - list_w * 0.5).round();
        let row_gap = 6.0 * px;
        let btn_w = (200.0 * px).min((w - 24.0 * px) * 0.5);
        let btn_h = 40.0 * px;
        let gap = 12.0 * px;

        // Todo se ancla desde abajo: la lista se recorta al espacio real y
        // nunca deja los botones fuera de pantalla.
        let back_y = (h - 12.0 * px - btn_h).max(0.0);
        let by = (back_y - gap - btn_h).max(0.0);
        let direct_row_h = 38.0 * px;
        let direct_y = (by - gap - direct_row_h).max(0.0);
        // El aviso, si lo hay, ocupa una línea más: la lista empieza debajo
        // para que no se pisen en ventanas bajas.
        let notice_extra = if notice.is_some() {
            mpx * 8.5 + 6.0 * px
        } else {
            0.0
        };
        let start_y = (title_y + title_px * 8.5 + 8.0 * px + notice_extra).round();
        let list_bottom = (direct_y - 10.0 * px).max(start_y + 24.0 * px);
        let room = (list_bottom - start_y).max(24.0 * px);
        // Si el hueco es muy bajo, la fila se encoge antes que invadir la fila
        // de IP o los botones.
        let row_h = room.min(direct_row_h).max(24.0 * px);
        let max_rows = ((room / (row_h + row_gap)).floor() as usize).clamp(1, 8);
        let n = servers.len().min(max_rows);

        // Server list
        if servers.is_empty() {
            let message = if scanning {
                "Buscando servidores en la LAN..."
            } else {
                "Sin servidores. Pulsa Buscar LAN."
            };
            hud.text_shadow(lx, start_y, mpx, [0.7, 0.7, 0.7, 1.0], message);
        }
        for (i, server) in servers.iter().enumerate().take(n) {
            let ry = start_y + i as f32 * (row_h + row_gap);
            let hover =
                mouse.0 >= lx && mouse.0 <= lx + list_w && mouse.1 >= ry && mouse.1 <= ry + row_h;
            if clicked && hover {
                *selected = i;
            }
            let bg = if i == *selected {
                [0.25, 0.35, 0.55, 0.9]
            } else {
                [0.12, 0.16, 0.22, 0.85]
            };
            hud.rect(lx, ry, list_w, row_h, bg);
            let name_line = format!("{}  -  {}", server.name, server.addr);
            let name_px = hud
                .text_pixel_to_fit(list_w - 20.0 * px, &name_line)
                .min(mpx);
            hud.text_shadow(
                lx + 10.0 * px,
                (ry + 5.0 * px).round(),
                name_px,
                [0.9, 0.95, 1.0, 1.0],
                &name_line,
            );
            let meta = server.meta();
            let meta_px = hud.text_pixel_to_fit(list_w - 20.0 * px, &meta).min(mpx);
            hud.text_shadow(
                lx + 10.0 * px,
                (ry + 21.0 * px).round(),
                meta_px,
                [0.65, 0.8, 0.9, 1.0],
                &meta,
            );
        }

        // Direct IP row
        let direct_idx = servers.len();
        let direct_hover = mouse.0 >= lx
            && mouse.0 <= lx + list_w
            && mouse.1 >= direct_y
            && mouse.1 <= direct_y + direct_row_h;
        if clicked && direct_hover {
            *selected = direct_idx;
            text_fields.focus(TextFieldId::FindDirect);
        }
        let dbg = if *selected == direct_idx {
            [0.25, 0.35, 0.55, 0.9]
        } else {
            [0.12, 0.16, 0.22, 0.85]
        };
        hud.rect(lx, direct_y, list_w, direct_row_h, dbg);
        let dlabel = "IP:puerto";
        let dlabel_px = px.min(hud.text_pixel_to_fit(84.0 * px, dlabel));
        hud.text_shadow(
            lx + 10.0 * px,
            (direct_y + direct_row_h * 0.5 - 3.5 * dlabel_px).round(),
            dlabel_px,
            [0.72, 0.78, 0.88, 1.0],
            dlabel,
        );
        let direct_id = TextFieldId::FindDirect;
        let direct_focused = text_fields.focused() == Some(direct_id);
        let direct_input = text_fields.get_mut(direct_id);
        draw_text_input(
            hud,
            direct_input,
            lx + 92.0 * px,
            (direct_y + direct_row_h * 0.5 - 4.5 * mpx).round(),
            (list_w - 102.0 * px).max(40.0),
            mpx,
            direct_focused,
            [1.0, 0.9, 0.5, 1.0],
            "127.0.0.1:27015",
        );

        // Scan
        let sx = (cx - btn_w - gap * 0.5).round();
        let scan_hover =
            mouse.0 >= sx && mouse.0 <= sx + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
        hud.rect(
            sx,
            by,
            btn_w,
            btn_h,
            if scanning {
                [0.12, 0.15, 0.2, 0.85]
            } else if scan_hover {
                [0.3, 0.5, 0.8, 0.9]
            } else {
                [0.15, 0.2, 0.3, 0.8]
            },
        );
        let sl = if scanning {
            "Buscando..."
        } else {
            "Buscar LAN"
        };
        let sl_px = hud.text_pixel_to_fit(btn_w - 16.0 * px, sl).min(mpx);
        hud.text_shadow(
            (sx + (btn_w - hud.text_width(sl_px, sl)) * 0.5).round(),
            (by + btn_h * 0.5 - 3.5 * sl_px).round(),
            sl_px,
            if scanning {
                [0.6, 0.65, 0.7, 1.0]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            },
            sl,
        );
        if clicked && scan_hover && !scanning {
            action = MenuAction::ScanLan;
        }
        // Connect
        let conn_x = (cx + gap * 0.5).round();
        let conn_hover = mouse.0 >= conn_x
            && mouse.0 <= conn_x + btn_w
            && mouse.1 >= by
            && mouse.1 <= by + btn_h;
        hud.rect(
            conn_x,
            by,
            btn_w,
            btn_h,
            if conn_hover {
                [0.3, 0.6, 0.4, 0.95]
            } else {
                [0.18, 0.35, 0.25, 0.9]
            },
        );
        let cl = "Conectar";
        let cl_px = hud.text_pixel_to_fit(btn_w - 16.0 * px, cl).min(mpx);
        hud.text_shadow(
            (conn_x + (btn_w - hud.text_width(cl_px, cl)) * 0.5).round(),
            (by + btn_h * 0.5 - 3.5 * cl_px).round(),
            cl_px,
            [1.0, 1.0, 1.0, 1.0],
            cl,
        );
        if clicked && conn_hover {
            action = MenuAction::Connect;
        }
        // Back
        let bx = (cx - btn_w * 0.5).round();
        let back_hover = mouse.0 >= bx
            && mouse.0 <= bx + btn_w
            && mouse.1 >= back_y
            && mouse.1 <= back_y + btn_h;
        hud.rect(
            bx,
            back_y,
            btn_w,
            btn_h,
            if back_hover {
                [0.3, 0.5, 0.8, 0.9]
            } else {
                [0.15, 0.2, 0.3, 0.8]
            },
        );
        let bl = "Volver";
        let bl_px = hud.text_pixel_to_fit(btn_w - 16.0 * px, bl).min(mpx);
        hud.text_shadow(
            (bx + (btn_w - hud.text_width(bl_px, bl)) * 0.5).round(),
            (back_y + btn_h * 0.5 - 3.5 * bl_px).round(),
            bl_px,
            [1.0, 1.0, 1.0, 1.0],
            bl,
        );
        if clicked && back_hover {
            action = MenuAction::Back;
        }

        // Hint entre el título y la lista; en ventanas bajas no hay hueco y se
        // solaparía con ambos, así que se omite.
        if h >= 480.0 {
            let hint = if scanning {
                "Buscando servidores en la LAN..."
            } else {
                "R: buscar LAN. Enter: conectar. Backspace: volver."
            };
            let hint_px = hud.text_pixel_to_fit(w - 32.0 * px, hint).min(mpx);
            centered_shadow(hud, cx, h * 0.165, hint_px, [0.6, 0.6, 0.6, 1.0], hint);
        }

        if let Err(e) = hud.draw(gl) {
            log::error!("hud: {e}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
        action
    }

    /// Dibuja el chat sobre la escena. Con el chat cerrado solo aparecen las
    /// últimas líneas, desvaneciéndose; al abrirlo se muestra el historial, la
    /// barra de entrada y el cursor del campo de texto.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_chat(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        chat: &ChatState,
        input: &mut crate::ui::TextInput,
        _my_name: &str,
        connected: bool,
        // Borde superior del teclado en pantalla: con teclado, el chat se
        // ancla sobre él en vez de sobre la barra de vida.
        kb_top: Option<f32>,
    ) {
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let text_px = px.clamp(2.0, 3.0);
        let (w, h) = (width as f32, height as f32);
        let box_w = (w * 0.58).min(820.0 * px).max(300.0 * px);
        let box_x = 8.0 * px;
        // El chat se ancla por encima de la barra de vida (que ocupa los
        // últimos 32 px). Antes llegaba hasta el borde inferior y tapaba el HP.
        // Con el teclado en pantalla se apoya sobre él, para que el campo de
        // escritura no quede tapado por las teclas.
        let chat_bottom = match kb_top {
            Some(top) => (h - top) + 8.0 * px,
            None => 44.0 * px,
        };
        let line_h = 9.0 * text_px;
        let max_chars = ((box_w - 16.0 * px) / (6.0 * text_px)).floor().max(8.0) as usize;
        let visible = chat.visible(if chat.open {
            200
        } else {
            crate::chat::CLOSED_LINES
        });

        let mut wrapped: Vec<(String, [f32; 4], f32)> = Vec::new();
        for (line, alpha) in visible {
            let color = line.kind.color();
            for segment in wrap_chat(&line.display(), max_chars) {
                wrapped.push((segment, color, alpha));
            }
        }

        if chat.open {
            let box_h = (h * 0.46).min(380.0 * px).max(170.0 * px);
            let box_y = (h - box_h - chat_bottom).max(0.0);
            hud.rect(box_x, box_y, box_w, box_h, [0.0, 0.0, 0.0, 0.58]);
            hud.rect(box_x, box_y, box_w, 2.0 * px, [0.35, 0.55, 0.85, 0.7]);
            let input_h = 16.0 * px.max(2.0);
            let input_y = box_y + box_h - input_h - 4.0 * px;
            hud.rect(
                box_x,
                input_y - 2.0 * px,
                box_w,
                input_h + 4.0 * px,
                [0.02, 0.03, 0.06, 0.8],
            );
            let prefix = ">";
            hud.text(
                box_x + 8.0 * px,
                (input_y + 3.0 * px).round(),
                text_px,
                [0.55, 0.9, 0.6, 1.0],
                prefix,
            );
            draw_text_input(
                hud,
                input,
                box_x + 20.0 * px,
                (input_y + 3.0 * px).round(),
                (box_w - 28.0 * px).max(40.0),
                text_px,
                true,
                [0.96, 0.98, 1.0, 1.0],
                "Escribe un mensaje o /comando",
            );
            let hint = if kb_top.is_some() {
                "Escribe con el teclado · ENVIAR envía · CERRAR cierra"
            } else {
                "Tab autocompleta · Enter envía · Esc cierra"
            };
            let hint_px = px.min(hud.text_pixel_to_fit(box_w - 16.0 * px, hint));
            hud.text_shadow(
                box_x + 8.0 * px,
                (box_y + 5.0 * px).round(),
                hint_px,
                [0.55, 0.62, 0.72, 1.0],
                hint,
            );
            let area_top = box_y + 8.0 * px + 9.0 * hint_px;
            let area_bottom = input_y - 4.0 * px;
            let max_lines = (((area_bottom - area_top) / line_h).floor() as usize).max(1);
            let start = wrapped.len().saturating_sub(max_lines);
            let mut y = area_bottom - (wrapped.len() - start) as f32 * line_h;
            for (text, color, alpha) in &wrapped[start..] {
                hud.text_shadow(
                    box_x + 8.0 * px,
                    y.round(),
                    text_px,
                    [color[0], color[1], color[2], color[3] * alpha],
                    text,
                );
                y += line_h;
            }
            if !connected {
                let msg = "Sin conexión: modo local";
                let msg_px = px.min(hud.text_pixel_to_fit(box_w - 16.0 * px, msg));
                hud.text_shadow(
                    box_x + 8.0 * px,
                    (box_y + box_h - input_h - 12.0 * px).round(),
                    msg_px,
                    [1.0, 0.6, 0.4, 0.9],
                    msg,
                );
            }
        } else {
            let max_lines = crate::chat::CLOSED_LINES * 2;
            let start = wrapped.len().saturating_sub(max_lines);
            let mut y = h - chat_bottom - (wrapped.len() - start) as f32 * line_h;
            for (text, color, alpha) in &wrapped[start..] {
                hud.text_shadow(
                    box_x,
                    y.round(),
                    text_px,
                    [color[0], color[1], color[2], color[3] * alpha],
                    text,
                );
                y += line_h;
            }
        }

        if let Err(e) = hud.draw(gl) {
            log::error!("hud chat: {e}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
    }

    /// Teclado en pantalla para el táctil: caja, teclas y etiquetas. Se
    /// dibuja el último, por encima de chat y menús, con la misma geometría
    /// que usa la app para el hit-test (`keyboard::KeyboardLayout`).
    pub fn draw_touch_keyboard(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        layout: &crate::keyboard::KeyboardLayout,
        state: &crate::keyboard::KeyboardState,
        enter: &str,
    ) {
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let rim = (2.0 * px).max(2.0);
        let (kx, ky, kw, kh) = layout.rect;
        hud.rect(kx, ky, kw, kh, [0.03, 0.04, 0.07, 0.94]);
        hud.rect(kx, ky, kw, rim, [0.35, 0.55, 0.85, 0.8]);
        let text_px = hud.text_scale();
        for (key, rect) in layout.keys() {
            let (x, y, w, h) = *rect;
            let active = matches!(key, crate::keyboard::Key::Shift if state.shift)
                || matches!(key, crate::keyboard::Key::Compose if state.compose);
            let base = match key {
                crate::keyboard::Key::Enter => [0.16, 0.42, 0.24, 0.95],
                crate::keyboard::Key::Close => [0.45, 0.20, 0.20, 0.95],
                _ if active => [0.30, 0.50, 0.82, 0.95],
                crate::keyboard::Key::Char(_) => [0.10, 0.13, 0.19, 0.95],
                _ => [0.14, 0.17, 0.24, 0.95],
            };
            hud.rect(x, y, w, h, base);
            hud.rect(x, y, w, rim, [0.65, 0.75, 0.92, 0.55]);
            hud.rect(x, y + h - rim, w, rim, [0.05, 0.07, 0.10, 0.55]);
            let label = crate::keyboard::key_label(*key, *state, enter);
            let label_px = hud
                .text_pixel_to_fit(w - 8.0 * px, &label)
                .min(text_px)
                .max(2.0);
            centered_shadow(
                hud,
                (x + w * 0.5).round(),
                (y + h * 0.5 - 3.5 * label_px).round(),
                label_px,
                [1.0, 1.0, 1.0, 0.95],
                &label,
            );
        }
        if let Err(e) = hud.draw(gl) {
            log::error!("hud teclado: {e}");
        }
        unsafe {
            gl.disable(glow::BLEND);
        }
    }
}

/// Parte una línea de chat en trozos que caben en el ancho del panel. Respeta
/// palabras cuando puede y corta las palabras larguísimas.
fn wrap_chat(text: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(1);
    let mut out = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if word_len > max_chars {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            let chars: Vec<char> = word.chars().collect();
            for chunk in chars.chunks(max_chars) {
                out.push(chunk.iter().collect());
            }
            continue;
        }
        let extra = if current.is_empty() { 0 } else { 1 };
        if current.chars().count() + extra + word_len > max_chars {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Índice de una acción en `BindAction::ALL`; el rebinding usa índices
/// estables en toda la UI.
fn bind_index(action: BindAction) -> usize {
    BindAction::ALL
        .iter()
        .position(|candidate| *candidate == action)
        .unwrap_or(0)
}

/// Nombre legible de un dispositivo; la cadena vacía es el predeterminado.
fn device_name(devices: &[VoiceDevice], id: &str) -> String {
    if id.trim().is_empty() {
        return "Predeterminado".to_string();
    }
    devices
        .iter()
        .find(|device| device.id == id)
        .map(|device| device.name.clone())
        .unwrap_or_else(|| "Desconocido".to_string())
}

/// Cicla entre el predeterminado y los dispositivos enumerados. `delta`
/// positivo avanza; negativo retrocede.
fn cycle_device(devices: &[VoiceDevice], current: &str, delta: i32) -> String {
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

/// Tamaño, margen y recorrido disponible del minimapa para una escala de HUD.
/// Centro en píxeles de pantalla de un control dentro de un layout, si está
/// visible. El joystick oculto tiene radio 0 y no se puede arrastrar.
fn touch_target_center(layout: &TouchLayout, target: TouchTarget) -> Option<(f32, f32)> {
    match target {
        TouchTarget::Joystick => (layout.joy.2 > 0.0).then_some((layout.joy.0, layout.joy.1)),
        TouchTarget::Button(button) => layout
            .buttons
            .iter()
            .find(|(other, _)| *other == button)
            .map(|(_, rect)| (rect.0 + rect.2 * 0.5, rect.1 + rect.3 * 0.5)),
    }
}

/// Ajuste guardado de un control (botón o joystick).
fn touch_cfg_of(settings: &TouchSettings, target: TouchTarget) -> TouchButtonCfg {
    match target {
        TouchTarget::Joystick => settings.joy,
        TouchTarget::Button(button) => settings.cfg(button),
    }
}

fn touch_set_cfg(settings: &mut TouchSettings, target: TouchTarget, cfg: TouchButtonCfg) {
    match target {
        TouchTarget::Joystick => settings.joy = cfg,
        TouchTarget::Button(button) => settings.set_cfg(button, cfg),
    }
}

fn minimap_geometry(w: f32, h: f32, scale: f32) -> (f32, f32, f32, f32) {
    let size = (128.0 * scale).round().max(1.0);
    // Margen extra: el panel nunca toca el borde ni invade el resto de la
    // pantalla, y el recorte del mapa queda dentro del marco.
    let margin = 8.0 * scale;
    let avail_x = (w - size - margin * 2.0).max(0.0);
    let avail_y = (h - size - margin * 2.0).max(0.0);
    (size, margin, avail_x, avail_y)
}

/// Esquina superior izquierda del minimapa a partir de su posición normalizada.
fn minimap_layout(w: f32, h: f32, scale: f32, x: f32, y: f32) -> (f32, f32, f32) {
    let (size, margin, avail_x, avail_y) = minimap_geometry(w, h, scale);
    let mx = (margin + x.clamp(0.0, 1.0) * avail_x).round();
    let my = (margin + y.clamp(0.0, 1.0) * avail_y).round();
    (mx, my, size)
}

/// Snap magnético de una coordenada a la cuadrícula del editor. Si el punto
/// está a menos de `tolerance` de una línea, se pega; si no, conserva su
/// posición para que el arrastre siga siendo libre.
fn snap_to_grid(value: f32, origin: f32, step: f32, tolerance: f32) -> f32 {
    let step = step.max(1.0);
    let nearest = origin + ((value - origin) / step).round() * step;
    if (value - nearest).abs() <= tolerance {
        nearest
    } else {
        value
    }
}

/// Valor que se muestra a la derecha de una fila de Ajustes.
fn setting_value(settings: &Settings, id: SettingId, devices: &VoiceDevices) -> String {
    match id {
        SettingId::VoiceInput => device_name(&devices.inputs, &settings.voice_input_id),
        SettingId::VoiceOutput => device_name(&devices.outputs, &settings.voice_output_id),
        _ => settings.value(id),
    }
}

/// Escala del HUD para un tamaño de ventana. Debe coincidir con
/// `hud::Hud::begin`; se usa para calcular la vista previa antes de que el
/// HUD prepare el frame y para maquetar los controles táctiles.
/// Base de la escala de UI, sin redondear: crece de forma continua con el
/// tamaño de la pantalla (1× en 1280×760, 1,42× en 1920×1080…).
pub(crate) fn ui_scale_base(width: f32, height: f32) -> f32 {
    (height / 760.0).min(width / 1280.0).clamp(1.0, 3.0)
}

pub(crate) fn ui_scale(width: f32, height: f32) -> f32 {
    let base = ui_scale_base(width, height);
    // En escritorio la escala sigue siendo un escalón entero (1, 2, 3), como
    // siempre: el aspecto de la UI no cambia. En Android, en cambio, el
    // escalón dejaba los 1080p con la misma escala que los 720p, y unos
    // botones de 108 px salen ~6 mm en un móvil de 5,1" (frente a ~10 mm en
    // uno de 6,2" con la misma escala): el redondeo a la baja era el motivo.
    let base = if cfg!(target_os = "android") {
        base
    } else {
        base.round()
    };
    base * hud::TOUCH_UI_MUL
}

/// Punto dentro de un rectángulo `(x, y, ancho, alto)`.
fn inside_rect(rect: (f32, f32, f32, f32), pos: (f32, f32)) -> bool {
    pos.0 >= rect.0 && pos.0 <= rect.0 + rect.2 && pos.1 >= rect.1 && pos.1 <= rect.1 + rect.3
}

/// Rectángulo fijo de la vista previa del jugador en el menú principal. Se
/// ancla abajo a la derecha para no tapar los botones; solo el modelo gira.
pub fn menu_preview_rect(width: u32, height: u32) -> (f32, f32, f32, f32) {
    let (w, h) = (width as f32, height as f32);
    let px = ui_scale(w, h);
    let ph = (h * 0.44).clamp(170.0, 430.0);
    let pw = (ph * 0.72).clamp(130.0, 320.0);
    let margin = 24.0 * px;
    let x = (w - pw - margin).max(8.0);
    let y = (h - ph - 58.0 * px).max(8.0);
    (x.round(), y.round(), pw.round(), ph.round())
}

/// Geometría compartida por la pantalla APARIENCIA y su vista previa 3D.
pub struct AppearanceLayout {
    pub header_y: f32,
    pub content_x: f32,
    pub content_w: f32,
    pub list_w: f32,
    pub detail_x: f32,
    pub detail_w: f32,
    pub panel_top: f32,
    pub panel_bottom: f32,
    /// Marco de la vista previa 3D, a la izquierda del detalle.
    pub preview: (f32, f32, f32, f32),
    /// Columna de texto a la derecha de la vista previa.
    pub detail_text_x: f32,
    pub detail_text_w: f32,
}

pub fn appearance_layout(width: u32, height: u32) -> AppearanceLayout {
    let (w, h) = (width as f32, height as f32);
    let px = ui_scale(w, h);
    let mpx = hud::text_scale_from(px);
    let title_px = mpx * 2.0;
    let title_y = (h * 0.055).round();
    let subtitle_y = (title_y + title_px * 8.5).round();
    let message_y = (subtitle_y + mpx * 8.5 + 6.0 * px).round();
    // Dos líneas de mensaje reservadas siempre: así el panel no salta al
    // aplicar una piel y la vista previa conserva su sitio.
    let header_y = (message_y + 2.0 * mpx * 8.5 + 8.0 * px).round();

    let margin = (w * 0.05).max(24.0 * px);
    let content_w = (w - margin * 2.0).min(1120.0 * px);
    let content_x = ((w - content_w) * 0.5).round();
    let col_gap = 20.0 * px;
    let list_w = (content_w * 0.38)
        .min(content_w - 240.0 * px)
        .max(230.0 * px);
    let detail_x = content_x + list_w + col_gap;
    let detail_w = (content_w - list_w - col_gap).max(180.0 * px);
    let button_h = (38.0 * px).max(28.0);
    let back_y = (h - 14.0 * px - button_h).round();
    let panel_top = (header_y + 10.0 * mpx).round();
    let panel_bottom = (back_y - 14.0 * px).max(panel_top + 1.0);
    let pad = 8.0 * px;
    // La vista previa ocupa el alto útil y deja a su derecha una columna de
    // detalle: así el modelo se ve grande aunque la pantalla sea apaisada.
    let preview_w = (detail_w * 0.40)
        .clamp(110.0 * px, 240.0 * px)
        .min((detail_w - 170.0 * px).max(90.0 * px));
    let preview = (
        (detail_x + pad).round(),
        (panel_top + pad).round(),
        preview_w.round(),
        (panel_bottom - panel_top - pad * 2.0).max(60.0).round(),
    );
    let detail_text_x = (preview.0 + preview.2 + 14.0 * px).round();
    let detail_text_w = (detail_x + detail_w - detail_text_x).max(60.0 * px).round();

    AppearanceLayout {
        header_y,
        content_x,
        content_w,
        list_w,
        detail_x,
        detail_w,
        panel_top,
        panel_bottom,
        preview,
        detail_text_x,
        detail_text_w,
    }
}

/// Rectángulo interior de la vista previa 3D en APARIENCIA.
pub fn appearance_preview_rect(width: u32, height: u32) -> (f32, f32, f32, f32) {
    appearance_layout(width, height).preview
}

/// Dibuja los controles táctiles: joystick a la izquierda (base y mando) y
/// botones de acción a la derecha y en las esquinas. Los rectángulos salen
/// del mismo `TouchLayout` que usa la app para el hit-test, así que lo que se
/// ve y lo que se pulsa coinciden siempre.
fn draw_touch_overlay(hud: &mut hud::Hud, overlay: &crate::touch::TouchOverlay) {
    let px = overlay.layout.scale;
    let rim = (2.0 * px).max(2.0);
    // La base vive donde se apoyó el dedo; en reposo, en su sitio habitual.
    let (jx, jy) = overlay.base;
    let jr = overlay.layout.joy.2;
    let border = [0.75, 0.82, 0.95, 0.35];
    hud.rect(
        jx - jr,
        jy - jr,
        jr * 2.0,
        jr * 2.0,
        [0.05, 0.07, 0.10, 0.35],
    );
    hud.rect(jx - jr, jy - jr, jr * 2.0, rim, border);
    hud.rect(jx - jr, jy + jr - rim, jr * 2.0, rim, border);
    hud.rect(jx - jr, jy - jr, rim, jr * 2.0, border);
    hud.rect(jx + jr - rim, jy - jr, rim, jr * 2.0, border);
    // El mando sigue al dedo, pero nunca sale de su base.
    let kr = jr * 0.45;
    let (kx, ky) = overlay.knob;
    hud.rect(kx - kr, ky - kr, kr * 2.0, kr * 2.0, [0.85, 0.9, 1.0, 0.55]);

    let text_px = hud.text_scale();
    for (button, rect) in &overlay.layout.buttons {
        let (x, y, w, h) = *rect;
        let held = overlay.held.contains(button);
        let base = if held {
            [0.30, 0.50, 0.82, 0.75]
        } else {
            [0.06, 0.09, 0.14, 0.50]
        };
        hud.rect(x, y, w, h, base);
        hud.rect(x, y, w, rim, [0.65, 0.75, 0.92, 0.55]);
        hud.rect(x, y + h - rim, w, rim, [0.05, 0.07, 0.10, 0.55]);
        let label = button.label();
        let label_px = hud
            .text_pixel_to_fit(w - 8.0 * px, label)
            .min(text_px)
            .max(2.0);
        centered_shadow(
            hud,
            (x + w * 0.5).round(),
            (y + h * 0.5 - 3.5 * label_px).round(),
            label_px,
            [1.0, 1.0, 1.0, 0.95],
            label,
        );
    }
}

/// Dibuja texto centrado horizontalmente en `cx`, con sombra y alineado a
/// píxel entero. Usa `chars().count()` a través de `Hud::text_width`, no la
/// longitud en bytes.
#[allow(clippy::too_many_arguments)]
fn draw_menu_button(
    hud: &mut hud::Hud,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    enabled: bool,
    hover: bool,
    px: f32,
    mpx: f32,
) {
    let background = if !enabled {
        [0.10, 0.12, 0.16, 0.72]
    } else if hover {
        [0.30, 0.50, 0.80, 0.90]
    } else {
        [0.15, 0.20, 0.30, 0.85]
    };
    hud.rect(x, y, w, h, background);
    let label_px = hud.text_pixel_to_fit(w - 16.0 * px, label).min(mpx);
    let color = if enabled {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        [0.52, 0.56, 0.64, 1.0]
    };
    centered_shadow(
        hud,
        (x + w * 0.5).round(),
        (y + h * 0.5 - 3.5 * label_px).round(),
        label_px,
        color,
        label,
    );
}

/// Parte el texto en líneas por palabras sin partir palabras largas. La fuente
/// del HUD es monoespaciada, así que basta con contar caracteres.
fn wrap_words(text: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if current.is_empty() {
            if word_len <= max_chars {
                current.push_str(word);
            } else {
                for chunk in word.chars().collect::<Vec<_>>().chunks(max_chars) {
                    lines.push(chunk.iter().collect());
                }
            }
        } else if current.chars().count() + 1 + word_len <= max_chars {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(current);
            current = String::new();
            if word_len <= max_chars {
                current.push_str(word);
            } else {
                for chunk in word.chars().collect::<Vec<_>>().chunks(max_chars) {
                    lines.push(chunk.iter().collect());
                }
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn centered_shadow(hud: &mut hud::Hud, cx: f32, y: f32, pixel: f32, color: [f32; 4], text: &str) {
    let width = hud.text_width(pixel, text);
    hud.text_shadow((cx - width * 0.5).round(), y.round(), pixel, color, text);
}

#[cfg(test)]
mod tests {
    use super::{
        minimap_geometry, minimap_layout, scoreboard_columns, snap_to_grid, ui_scale, ui_scale_base,
    };

    #[test]
    fn las_columnas_del_marcador_estan_encuadradas() {
        let origin = 10.0;
        let inner = 712.0;
        let cols = scoreboard_columns(origin, inner, true);
        let headers = cols.headers();
        assert_eq!(
            headers.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
            vec!["Nombre", "Equipo", "Bajas", "Muertes", "Estado", "Ping"]
        );
        // Sin solapes ni huecos: cada columna empieza donde termina la
        // anterior y la última acaba en el ancho útil. Así la cabecera y el
        // valor de una columna caen en el mismo sitio (antes los números iban
        // a la derecha y las cabeceras a la izquierda, con lo que el valor de
        // Bajas caía bajo «Muertes» y las muertes se pegaban a «Vivo»).
        for pair in headers.windows(2) {
            let (_, a) = pair[0];
            let (_, b) = pair[1];
            assert!(
                (b.x - (a.x + a.w)).abs() < 0.001,
                "{a:?} y {b:?} no encuadran"
            );
        }
        let (_, last) = *headers.last().expect("hay columnas");
        assert!((last.x + last.w - (origin + inner)).abs() < 0.001);
        // Alineación: números a la derecha, texto a la izquierda, y la
        // cabecera de cada columna igual que su valor.
        assert!(!cols.name.right);
        assert!(!cols.state.right);
        assert!(!cols.team.expect("hay equipo").right);
        assert!(cols.kills.right && cols.deaths.right && cols.ping.right);
    }

    #[test]
    fn sin_equipos_desaparece_la_columna_ffa() {
        let with_team = scoreboard_columns(0.0, 712.0, true);
        let without = scoreboard_columns(0.0, 712.0, false);
        assert!(with_team.team.is_some());
        assert!(without.team.is_none(), "en FFA no se muestra «FFA»");
        assert_eq!(
            without
                .headers()
                .iter()
                .map(|(label, _)| *label)
                .collect::<Vec<_>>(),
            vec!["Nombre", "Bajas", "Muertes", "Estado", "Ping"]
        );
        // El hueco de la columna de equipo se lo queda el nombre.
        assert!(without.name.w > with_team.name.w);
    }

    #[test]
    fn la_escala_de_ui_crece_con_la_pantalla() {
        // 1280×760 es la referencia: exactamente 1×.
        assert_eq!(ui_scale_base(1280.0, 760.0), 1.0);
        // Un 1080p escala más que un 720p: antes el redondeo a la baja
        // dejaba a ambos en el mismo escalón y la UI salía ~40 % más
        // pequeña en pantalla de más píxeles.
        let samsung = ui_scale_base(1920.0, 1080.0);
        assert!(
            samsung > 1.4 && samsung < 1.43,
            "1920×1080 debe escalar ~1,42×, dio {samsung}"
        );
        assert_eq!(ui_scale_base(1520.0, 720.0), 1.0, "sin bajar de 1×");
        assert_eq!(ui_scale_base(6400.0, 3000.0), 3.0, "tope en 3×");
        assert_eq!(ui_scale_base(320.0, 240.0), 1.0, "suelo en 1×");
        // En escritorio la escala efectiva sigue siendo un entero: el
        // aspecto de la UI no cambia (TOUCH_UI_MUL es 1.0 fuera de Android).
        assert_eq!(ui_scale(1920.0, 1080.0), 1.0);
        assert_eq!(ui_scale(1280.0, 760.0), 1.0);
    }

    #[test]
    fn la_posicion_del_minimapa_se_guarda_normalizada() {
        let (size, margin, avail_x, avail_y) = minimap_geometry(1280.0, 720.0, 1.0);
        assert_eq!(size, 128.0);
        assert_eq!(margin, 8.0);
        assert_eq!(avail_x, 1136.0);
        assert_eq!(avail_y, 576.0);

        let (x, y, _) = minimap_layout(1280.0, 720.0, 1.0, 0.0, 0.0);
        assert_eq!((x, y), (8.0, 8.0));
        let (x, y, _) = minimap_layout(1280.0, 720.0, 1.0, 1.0, 1.0);
        assert_eq!((x, y), (8.0 + 1136.0, 8.0 + 576.0));
        // Valores fuera de rango se recortan a la zona segura.
        assert_eq!(
            minimap_layout(1280.0, 720.0, 1.0, 2.0, -1.0),
            (8.0 + 1136.0, 8.0, 128.0)
        );
    }

    #[test]
    fn el_snap_solo_actua_cerca_de_la_cuadricula() {
        let origin = 500.0;
        let step = 20.0;
        assert_eq!(snap_to_grid(503.0, origin, step, 6.0), 500.0);
        assert_eq!(snap_to_grid(497.0, origin, step, 6.0), 500.0);
        assert_eq!(snap_to_grid(510.0, origin, step, 6.0), 510.0);
        assert_eq!(snap_to_grid(540.0, origin, step, 6.0), 540.0);
        assert_eq!(snap_to_grid(534.0, origin, step, 6.0), 540.0);
    }
}
