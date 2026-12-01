//! Renderer del cliente.
//!
//! Orden de un frame: limpiar → cielo degradado (sin profundidad) → piso +
//! bloques (con depth test y back-face culling) → modelo del jugador (tercera
//! persona) o mano (primera persona) → HUD (sin profundidad).

pub mod font;
pub mod gl;
pub mod hud;
pub mod player;
pub mod sky;
pub mod texture;
pub mod world;

use glow::HasContext;
use sf_common::world::World;

use crate::app::FrameStats;
use crate::app::MenuAction;
use crate::app::MenuScreen;
use crate::app::GameMode;
use crate::view::Camera;
use crate::settings::Settings;

use self::player::PlayerView;

/// Azul del cénit.
pub const SKY_TOP: [f32; 3] = [0.24, 0.50, 0.84];
/// Color del horizonte (también se usa como color de limpieza).
pub const SKY_HORIZON: [f32; 3] = [0.78, 0.87, 0.95];

pub struct Renderer {
    hud: hud::Hud,
    sky: sky::Sky,
    world: world::WorldRenderer,
    world_data: World,
    player: player::PlayerModel,
    grenade_shader: gl::Shader,
    grenade_vbo: glow::Buffer,
    u_vp_grenade: glow::UniformLocation,
}

impl Renderer {
    pub fn new(gl: &glow::Context, world: &World) -> Result<Self, String> {
        let hud = hud::Hud::new(gl)?;
        let sky = sky::Sky::new(gl, SKY_TOP, SKY_HORIZON)?;
        let world_renderer = world::WorldRenderer::new(gl, world)?;
        let player = player::PlayerModel::new(gl)?;
        let grenade_shader = gl::Shader::new(
            gl,
            r#"#version 120
uniform mat4 u_vp;
attribute vec3 a_pos;
attribute vec3 a_color;
varying vec3 v_color;
void main() {
    v_color = a_color;
    gl_Position = u_vp * vec4(a_pos, 1.0);
}"#,
            r#"#version 120
varying vec3 v_color;
void main() {
    gl_FragColor = vec4(v_color, 1.0);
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
            grenade_shader,
            grenade_vbo,
            u_vp_grenade,
        })
    }

    pub fn frame(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        camera: &Camera,
        view: &PlayerView,
        stats: &FrameStats,
        show_scoreboard: bool,
        settings: &Settings,
        server_mode: GameMode,
    ) {
        self.frame_with_combat(gl, width, height, camera, view, stats, show_scoreboard, settings, server_mode, &[], 0.0, 0.0);
    }

    pub fn frame_with_combat(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        camera: &Camera,
        view: &PlayerView,
        stats: &FrameStats,
        show_scoreboard: bool,
        settings: &Settings,
        server_mode: GameMode,
        grenades: &[glam::Vec3],
        melee_flash: f32,
        explosion_flash: f32,
    ) {
        let aspect = width as f32 / height.max(1) as f32;
        let view_projection = camera.view_projection(aspect);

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
        self.world.draw(gl, &view_projection);

        if view.first_person {
            // La mano se dibuja encima del mundo (como en cualquier FPS): si
            // estuviera en profundidad, una pared pegada la taparía.
            unsafe { gl.disable(glow::DEPTH_TEST) };
            self.player
                .draw_hand(gl, &view_projection, camera, view.walk_phase, view.walk_amount, view.crouch, melee_flash);
        } else {
            self.player.draw(gl, &view_projection, view);
        }

        // Granadas.
        self.draw_grenades(gl, &view_projection, grenades);

        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
        }
        self.draw_hud(gl, width, height, stats, view.health, melee_flash);

        // Flash de explosion.
        if explosion_flash > 0.0 {
            unsafe {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            }
            self.hud.begin(width as f32, height as f32);
            self.hud.rect(0.0, 0.0, width as f32, height as f32, [1.0, 1.0, 1.0, explosion_flash * 0.7]);
            let _ = self.hud.draw(gl);
            unsafe { gl.disable(glow::BLEND); }
        }

        // Minimapa: se dibuja despues del HUD, usando world y posicion/yaw del jugador.
        self.draw_minimap(gl, width, height, view, settings, server_mode);

        // Vignette roja de pantalla completa cuando health <= 15.
        if view.health <= 15.0 {
            unsafe {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            }
            let alpha = ((15.0 - view.health) / 15.0).clamp(0.0, 1.0) * 0.7;
            let (w, h) = (width as f32, height as f32);
            let t = 80.0_f32;
            let col = [1.0, 0.0, 0.0, alpha];
            let soft = [1.0, 0.0, 0.0, alpha * 0.15];
            self.hud.begin(w, h);
            // tiras en los 4 bordes
            self.hud.rect(0.0, 0.0, w, t, col);
            self.hud.rect(0.0, h - t, w, t, col);
            self.hud.rect(0.0, 0.0, t, h, col);
            self.hud.rect(w - t, 0.0, t, h, col);
            // overlay central suave
            self.hud.rect(0.0, 0.0, w, h, soft);
            let _ = self.hud.draw(gl);
            unsafe { gl.disable(glow::BLEND); }
        }

        if show_scoreboard {
            self.draw_scoreboard(gl, width, height, view.health);
        }
    }



    pub fn draw_grenades(&mut self, gl: &glow::Context, view_projection: &glam::Mat4, grenades: &[glam::Vec3]) {
        if grenades.is_empty() { return; }
        let mut verts: Vec<f32> = Vec::new();
        for pos in grenades {
            let s = 0.2_f32;
            let (x, y, z) = (pos.x, pos.y + 0.2, pos.z);
            let color = [0.2, 0.8, 0.3];
            // cube 12 triangles
            let corners = [
                [x-s, y-s, z-s], [x+s, y-s, z-s], [x+s, y+s, z-s], [x-s, y+s, z-s],
                [x-s, y-s, z+s], [x+s, y-s, z+s], [x+s, y+s, z+s], [x-s, y+s, z+s],
            ];
            let idx = [
                (0,1,2),(0,2,3),
                (4,6,5),(4,7,6),
                (0,4,5),(0,5,1),
                (2,6,7),(2,7,3),
                (0,3,7),(0,7,4),
                (1,5,6),(1,6,2),
            ];
            for (a,b,c) in idx {
                for ci in [a,b,c] {
                    verts.extend_from_slice(&corners[ci]);
                    verts.extend_from_slice(&color);
                }
            }
        }
        unsafe {
            self.grenade_shader.bind(gl);
            gl.uniform_matrix_4_f32_slice(Some(&self.u_vp_grenade), false, &view_projection.to_cols_array());
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.grenade_vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytemuck::cast_slice(&verts), glow::DYNAMIC_DRAW);
            let stride = 6 * 4;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, stride, 12);
            gl.draw_arrays(glow::TRIANGLES, 0, (verts.len() / 6) as i32);
            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    pub fn draw_menu(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        time: f32,
        mouse: (f32, f32),
        screen: MenuScreen,
        clicked: bool,
        settings: &mut Settings,
        selected: &mut usize,
        settings_saved_timer: &mut f32,
    ) -> MenuAction {
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let (w, h) = (width as f32, height as f32);
        let cx = w * 0.5;

        // Fondo animado procedural (gradiente rotativo) detrás de los botones.
        let bands = 60usize;
        let band_h = (h / bands as f32).ceil().max(1.0);
        for i in 0..bands {
            let t = i as f32 / bands as f32;
            let hue = (time * 0.12 + t * 0.75).fract() * 6.0;
            let c = hue.fract();
            // HSV -> RGB (s=0.55, v=0.22)
            let (r, g, b) = if hue < 1.0 {
                (1.0, c, 0.0)
            } else if hue < 2.0 {
                (1.0 - c, 1.0, 0.0)
            } else if hue < 3.0 {
                (0.0, 1.0, c)
            } else if hue < 4.0 {
                (0.0, 1.0 - c, 1.0)
            } else if hue < 5.0 {
                (c, 0.0, 1.0)
            } else {
                (1.0, 0.0, 1.0 - c)
            };
            let s = 0.55_f32;
            let v = 0.22_f32;
            let r = (r * s + (1.0 - s)) * v;
            let g = (g * s + (1.0 - s)) * v;
            let b = (b * s + (1.0 - s)) * v;
            hud.rect(0.0, i as f32 * band_h, w, band_h, [r, g, b, 1.0]);
        }
        // Veladura para mantener legibles los botones.
        hud.rect(0.0, 0.0, w, h, [0.02, 0.03, 0.06, 0.5]);

        // Title
        let title = "STRIKE FIRE";
        let tw = title.len() as f32 * 6.0 * px * 2.5;
        hud.text(cx - tw * 0.5, h * 0.16, px * 2.5, [0.9, 0.95, 1.0, 1.0], title);

        if screen == MenuScreen::Settings && *settings_saved_timer > 0.0 {
            let saved_msg = "¡Ajustes guardados!";
            let sw = saved_msg.len() as f32 * 6.0 * px * 1.2;
            hud.text(cx - sw * 0.5, h * 0.22, px * 1.2, [0.3, 0.9, 0.4, 1.0], saved_msg);
        }

        let mut action = MenuAction::None;
        let btn_w = 260.0 * px;
        let btn_h = 40.0 * px;
        let gap = 16.0 * px;

        let mut buttons: Vec<(&str, MenuAction, f32)> = Vec::new();
        match screen {
            MenuScreen::Main => {
                buttons.push(("JUGAR", MenuAction::OpenPlay, 0.0));
                buttons.push(("AJUSTES", MenuAction::OpenSettings, 1.0));
                buttons.push(("SALIR", MenuAction::Quit, 2.0));
            }
            MenuScreen::Play => {
                buttons.push(("CREAR SERVIDOR", MenuAction::CreateServer, 0.0));
                buttons.push(("BUSCAR SERVIDOR", MenuAction::FindServer, 1.0));
                buttons.push(("VOLVER", MenuAction::Back, 2.0));
            }
            MenuScreen::Settings => {
                // handled below
            }
            MenuScreen::CreateServer => {
                // handled below
            }
            MenuScreen::FindServer => {
                // handled below
            }
            MenuScreen::Pause => {
                hud.text(cx - 120.0 * px, h * 0.35, px, [0.8, 0.8, 0.8, 1.0], "Ajustes (proximamente)");
                buttons.push(("VOLVER", MenuAction::Back, 0.0));
            }
        }

        if screen == MenuScreen::Settings {
            // Settings list
            let start_y = h * 0.28;
            let row_h = 52.0 * px;
            let row_gap = 10.0 * px;
            let list_w = 580.0 * px;
            let lx = cx - list_w * 0.5;
            for i in 0..Settings::COUNT {
                let ry = start_y + i as f32 * (row_h + row_gap);
                let hover = mouse.0 >= lx && mouse.0 <= lx + list_w && mouse.1 >= ry && mouse.1 <= ry + row_h;
                if clicked && hover {
                    *selected = i;
                }
                let bg = if i == *selected { [0.25, 0.35, 0.55, 0.9] } else { [0.12, 0.16, 0.22, 0.85] };
                hud.rect(lx, ry, list_w, row_h, bg);
                let label = Settings::label(i);
                hud.text(lx + 14.0 * px, ry + 8.0 * px, px * 1.1, [0.9, 0.95, 1.0, 1.0], label);
                let desc = Settings::description(i);
                hud.text(lx + 14.0 * px, ry + 28.0 * px, px * 0.9, [0.7, 0.75, 0.85, 1.0], desc);
                let val = settings.value(i);
                let val_x = lx + list_w - 200.0 * px;
                hud.text(val_x, ry + 16.0 * px, px * 1.2, [1.0, 0.9, 0.5, 1.0], &val);

                // +/- buttons (except device string and push_to_talk handled by click value)
                let btn_sz = 30.0 * px;
                let minus_x = lx + list_w - 95.0 * px;
                let plus_x = lx + list_w - 50.0 * px;
                let by = ry + (row_h - btn_sz) * 0.5;
                let minus_hover = mouse.0 >= minus_x && mouse.0 <= minus_x + btn_sz && mouse.1 >= by && mouse.1 <= by + btn_sz;
                let plus_hover = mouse.0 >= plus_x && mouse.0 <= plus_x + btn_sz && mouse.1 >= by && mouse.1 <= by + btn_sz;
                hud.rect(minus_x, by, btn_sz, btn_sz, if minus_hover { [0.4,0.4,0.6,0.9] } else { [0.2,0.2,0.3,0.9] });
                hud.text(minus_x + 9.0*px, by + 5.0*px, px*1.2, [1.0,1.0,1.0,1.0], "-");
                hud.rect(plus_x, by, btn_sz, btn_sz, if plus_hover { [0.4,0.4,0.6,0.9] } else { [0.2,0.2,0.3,0.9] });
                hud.text(plus_x + 9.0*px, by + 5.0*px, px*1.2, [1.0,1.0,1.0,1.0], "+");
                if clicked && minus_hover {
                    *selected = i;
                    settings.adjust(i, -1);
                    let _ = crate::settings::save(settings);
                    *settings_saved_timer = 2.0;
                }
                if clicked && plus_hover {
                    *selected = i;
                    settings.adjust(i, 1);
                    let _ = crate::settings::save(settings);
                    *settings_saved_timer = 2.0;
                }
                // clicking value area toggles push_to_talk
                let value_hover = mouse.0 >= val_x && mouse.0 <= val_x + 120.0*px && mouse.1 >= ry && mouse.1 <= ry + row_h;
                if clicked && value_hover && i == 6 {
                    *selected = i;
                    settings.adjust(i, 1);
                    let _ = crate::settings::save(settings);
                    *settings_saved_timer = 2.0;
                }
            }

            // Estado de voz (stub)
            let status_y = start_y + Settings::COUNT as f32 * (row_h + row_gap) + 6.0 * px;
            hud.text(cx - 150.0 * px, status_y, px * 1.1, [0.7, 0.85, 1.0, 1.0], "Estado de voz: stub (sin captura)");

            // Back button
            let by = status_y + 28.0 * px;
            let bx = cx - btn_w * 0.5;
            let hover = mouse.0 >= bx && mouse.0 <= bx + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
            let col = if hover { [0.3, 0.5, 0.8, 0.9] } else { [0.15, 0.2, 0.3, 0.8] };
            hud.rect(bx, by, btn_w, btn_h, col);
            let lw = "VOLVER".len() as f32 * 6.0 * px * 1.5;
            hud.text(bx + (btn_w - lw) * 0.5, by + btn_h * 0.3, px * 1.5, [1.0, 1.0, 1.0, 1.0], "VOLVER");
            if clicked && hover {
                action = MenuAction::Back;
            }
        } else {
            let start_y = h * 0.38;
            for (label, act, idx) in &buttons {
                let by = start_y + *idx * (btn_h + gap);
                let bx = cx - btn_w * 0.5;
                let hover = mouse.0 >= bx && mouse.0 <= bx + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
                let col = if hover { [0.3, 0.5, 0.8, 0.9] } else { [0.15, 0.2, 0.3, 0.8] };
                hud.rect(bx, by, btn_w, btn_h, col);
                let lw = label.len() as f32 * 6.0 * px * 1.5;
                hud.text(bx + (btn_w - lw) * 0.5, by + btn_h * 0.3, px * 1.5, [1.0, 1.0, 1.0, 1.0], label);
                if clicked && hover {
                    action = *act;
                }
            }
        }

        if let Err(e) = hud.draw(gl) {
            log::error!("hud: {e}");
        }
        unsafe { gl.disable(glow::BLEND); }
        action
    }

    pub fn draw_create_server(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        server_name: &mut String,
        server_max_players: &mut u32,
        server_map: &mut String,
        server_mode: &mut GameMode,
        selected: &mut usize,
    ) -> MenuAction {
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let (w, h) = (width as f32, height as f32);
        let cx = w * 0.5;

        let title = "CREAR SERVIDOR";
        let tw = title.len() as f32 * 6.0 * px * 2.0;
        hud.text(cx - tw * 0.5, h * 0.16, px * 2.0, [0.9, 0.95, 1.0, 1.0], title);

        let mut action = MenuAction::None;
        let list_w = 460.0 * px;
        let lx = cx - list_w * 0.5;
        let row_h = 40.0 * px;
        let row_gap = 10.0 * px;
        let start_y = h * 0.30;

        let labels = ["Nombre servidor", "Max jugadores", "Nombre mapa", "Modo de juego"];
        for i in 0..4usize {
            let ry = start_y + i as f32 * (row_h + row_gap);
            let hover = mouse.0 >= lx && mouse.0 <= lx + list_w && mouse.1 >= ry && mouse.1 <= ry + row_h;
            if clicked && hover {
                *selected = i;
            }
            let bg = if i == *selected { [0.25, 0.35, 0.55, 0.9] } else { [0.12, 0.16, 0.22, 0.85] };
            hud.rect(lx, ry, list_w, row_h, bg);
            hud.text(lx + 10.0 * px, ry + row_h * 0.3, px * 1.2, [0.9, 0.95, 1.0, 1.0], labels[i]);

            let val = match i {
                0 => server_name.clone(),
                1 => format!("{}", server_max_players),
                2 => server_map.clone(),
                3 => server_mode.label().to_string(),
                _ => String::new(),
            };
            let val_x = lx + list_w * 0.5;
            hud.text(val_x, ry + row_h * 0.3, px * 1.2, [1.0, 0.9, 0.5, 1.0], &val);

            // +/- for numeric and mode fields
            if i == 1 || i == 3 {
                let btn_sz = 28.0 * px;
                let minus_x = lx + list_w - 70.0 * px;
                let plus_x = lx + list_w - 34.0 * px;
                let by = ry + (row_h - btn_sz) * 0.5;
                let minus_hover = mouse.0 >= minus_x && mouse.0 <= minus_x + btn_sz && mouse.1 >= by && mouse.1 <= by + btn_sz;
                let plus_hover = mouse.0 >= plus_x && mouse.0 <= plus_x + btn_sz && mouse.1 >= by && mouse.1 <= by + btn_sz;
                hud.rect(minus_x, by, btn_sz, btn_sz, if minus_hover { [0.4,0.4,0.6,0.9] } else { [0.2,0.2,0.3,0.9] });
                hud.text(minus_x + 9.0*px, by + 5.0*px, px*1.2, [1.0,1.0,1.0,1.0], "-");
                hud.rect(plus_x, by, btn_sz, btn_sz, if plus_hover { [0.4,0.4,0.6,0.9] } else { [0.2,0.2,0.3,0.9] });
                hud.text(plus_x + 9.0*px, by + 5.0*px, px*1.2, [1.0,1.0,1.0,1.0], "+");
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
        let btn_h = 44.0 * px;
        let gap = 16.0 * px;
        let start_by = start_y + 4.0 * (row_h + row_gap) + 10.0 * px;
        let sx = cx - btn_w * 0.5;
        let start_hover = mouse.0 >= sx && mouse.0 <= sx + btn_w && mouse.1 >= start_by && mouse.1 <= start_by + btn_h;
        hud.rect(sx, start_by, btn_w, btn_h, if start_hover { [0.3, 0.6, 0.4, 0.95] } else { [0.18, 0.35, 0.25, 0.9] });
        let lbl = "INICIAR";
        let lw = lbl.len() as f32 * 6.0 * px * 1.5;
        hud.text(sx + (btn_w - lw) * 0.5, start_by + btn_h * 0.3, px * 1.5, [1.0, 1.0, 1.0, 1.0], lbl);
        if clicked && start_hover {
            action = MenuAction::CreateServer;
        }

        // Back button
        let back_by = start_by + btn_h + gap;
        let bx = cx - btn_w * 0.5;
        let back_hover = mouse.0 >= bx && mouse.0 <= bx + btn_w && mouse.1 >= back_by && mouse.1 <= back_by + btn_h;
        hud.rect(bx, back_by, btn_w, btn_h, if back_hover { [0.3, 0.5, 0.8, 0.9] } else { [0.15, 0.2, 0.3, 0.8] });
        let bl = "VOLVER";
        let blw = bl.len() as f32 * 6.0 * px * 1.5;
        hud.text(bx + (btn_w - blw) * 0.5, back_by + btn_h * 0.3, px * 1.5, [1.0, 1.0, 1.0, 1.0], bl);
        if clicked && back_hover {
            action = MenuAction::Back;
        }

        if let Err(e) = hud.draw(gl) {
            log::error!("hud: {e}");
        }
        unsafe { gl.disable(glow::BLEND); }
        action
    }

    pub fn draw_loading(&mut self, gl: &glow::Context, width: u32, height: u32, progress: f32) {
        self.hud.begin(width as f32, height as f32);
        let px = self.hud.scale();
        let (w, h) = (width as f32, height as f32);
        let cx = w * 0.5;
        let title = "CARGANDO...";
        let tw = title.len() as f32 * 6.0 * px * 2.0;
        self.hud.text(cx - tw * 0.5, h * 0.45, px * 2.0, [0.9, 0.95, 1.0, 1.0], title);
        let bar_w = 300.0 * px;
        let bar_h = 20.0 * px;
        let bx = cx - bar_w * 0.5;
        let by = h * 0.55;
        self.hud.rect(bx, by, bar_w, bar_h, [0.2, 0.2, 0.25, 0.9]);
        self.hud.rect(bx, by, bar_w * progress, bar_h, [0.3, 0.7, 0.4, 0.9]);
        let _ = self.hud.draw(gl);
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
        let (w, h) = (width as f32, height as f32);
        let cx = w * 0.5;
        // overlay semitransparente (blend activado)
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.rect(0.0, 0.0, w, h, [0.05, 0.08, 0.12, 0.85]);

        let title = "MENU DEL JUEGO";
        let tw = title.len() as f32 * 6.0 * px * 2.5;
        self.hud.text(cx - tw * 0.5, h * 0.2, px * 2.5, [0.9, 0.95, 1.0, 1.0], title);

        let mut action = MenuAction::None;
        let btn_w = 360.0 * px;
        let btn_h = 40.0 * px;
        let gap = 16.0 * px;
        let buttons = [
            ("CONTINUAR CON EL JUEGO", MenuAction::Play, 0.0f32),
            ("AJUSTES", MenuAction::OpenSettings, 1.0),
            ("DESCONECTARSE / MENU PRINCIPAL", MenuAction::Back, 2.0),
        ];
        let start_y = h * 0.4;
        for (label, act, idx) in &buttons {
            let by = start_y + *idx * (btn_h + gap);
            let bx = cx - btn_w * 0.5;
            let hover = mouse.0 >= bx && mouse.0 <= bx + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
            let col = if hover { [0.3, 0.5, 0.8, 0.9] } else { [0.15, 0.2, 0.3, 0.85] };
            self.hud.rect(bx, by, btn_w, btn_h, col);
            let lw = label.len() as f32 * 6.0 * px * 1.5;
            self.hud.text(bx + (btn_w - lw) * 0.5, by + btn_h * 0.3, px * 1.5, [1.0, 1.0, 1.0, 1.0], label);
            if clicked && hover {
                action = *act;
            }
        }
        let _ = self.hud.draw(gl);
        unsafe { gl.disable(glow::BLEND); }
        action
    }

    fn draw_hud(&mut self, gl: &glow::Context, width: u32, height: u32, stats: &FrameStats, health: f32, _melee_flash: f32) {
        let (w, h) = (width as f32, height as f32);
        self.hud.begin(w, h);
        self.hud.crosshair();

        let pixel = self.hud.scale();
        let (x, y) = (16.0 * pixel, 16.0 * pixel);
        let text = match stats.fps {
            0 => "FPS --".to_string(),
            fps => format!("FPS {fps}"),
        };

        // Sombra a 1 píxel para que el texto se lea sobre cielos claros.
        self.hud
            .text(x + pixel, y + pixel, pixel, [0.0, 0.0, 0.0, 0.55], &text);
        self.hud
            .text(x, y, pixel, [0.96, 0.98, 1.0, 1.0], &text);

        // Barra de vida esquina inferior izquierda.
        let px = self.hud.scale();
        let bar_w = 160.0 * px;
        let bar_h = 14.0 * px;
        let bx = 16.0 * px;
        let by = (height as f32) - (32.0 * px);
        self.hud.rect(bx, by, bar_w, bar_h, [0.15, 0.15, 0.18, 0.9]);
        let frac = (health / 100.0).clamp(0.0, 1.0);
        let fill_col = if health > 60.0 {
            [0.2, 0.8, 0.3, 0.95]
        } else if health > 30.0 {
            [0.85, 0.75, 0.2, 0.95]
        } else {
            [0.85, 0.2, 0.2, 0.95]
        };
        self.hud.rect(bx, by, bar_w * frac, bar_h, fill_col);
        let label = format!("HP {:.0}", health);
        self.hud.text(bx + 4.0 * px, by + 3.0 * px, px, [1.0, 1.0, 1.0, 1.0], &label);

        if let Err(err) = self.hud.draw(gl) {
            log::error!("no se pudo dibujar el HUD: {err}");
        }
    }

    pub fn draw_death_overlay(&mut self, gl: &glow::Context, width: u32, height: u32, revive_allowed: bool, countdown: i32) {
        let (w, h) = (width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let bar_h = (h * 0.12).round().max(1.0);
        self.hud.rect(0.0, 0.0, w, bar_h, [0.0, 0.0, 0.0, 1.0]);
        self.hud.rect(0.0, h - bar_h, w, bar_h, [0.0, 0.0, 0.0, 1.0]);

        if revive_allowed {
            let text = format!("Pulsa Cualquer tecla para revivir. ({}s) <-- AUTO", countdown);
            let text_px = px * 1.5;
            let tw = text.len() as f32 * 6.0 * text_px;
            let x = (w - tw) * 0.5;
            let y = h * 0.5 - (7.0 * text_px) * 0.5;
            self.hud.text(x, y, text_px, [1.0, 1.0, 1.0, 1.0], &text);
        }

        let _ = self.hud.draw(gl);
        unsafe { gl.disable(glow::BLEND); }
    }

    fn draw_minimap(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        view: &PlayerView,
        settings: &Settings,
        server_mode: GameMode,
    ) {
        let (w, h) = (width as f32, height as f32);
        self.hud.begin(w, h);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let scale = self.hud.scale();
        let size = (128.0 * scale).round().max(1.0);
        let avail_x = (w - size).max(0.0);
        let avail_y = (h - size).max(0.0);
        let mx = (settings.minimap_x.clamp(0.0, 1.0) * avail_x).round();
        let my = (settings.minimap_y.clamp(0.0, 1.0) * avail_y).round();

        // Panel de fondo.
        self.hud.rect(mx, my, size, size, [0.05, 0.08, 0.12, 0.85]);
        // Borde.
        let b = scale.max(1.0);
        self.hud.rect(mx, my, size, b, [0.8, 0.85, 0.95, 0.9]);
        self.hud.rect(mx, my + size - b, size, b, [0.8, 0.85, 0.95, 0.9]);
        self.hud.rect(mx, my, b, size, [0.8, 0.85, 0.95, 0.9]);
        self.hud.rect(mx + size - b, my, b, size, [0.8, 0.85, 0.95, 0.9]);

        // Terreno visto desde arriba: bloques solidos.
        let floor = &self.world_data.floor;
        let span_x = (floor.max.x - floor.min.x).max(0.001);
        let span_z = (floor.max.y - floor.min.y).max(0.001);
        for block in &self.world_data.blocks {
            let x0 = block.min.x;
            let x1 = block.max.x;
            let z0 = block.min.z;
            let z1 = block.max.z;
            let px0 = mx + ((x0 - floor.min.x) / span_x) * size;
            let py0 = my + ((z0 - floor.min.y) / span_z) * size;
            let px1 = mx + ((x1 - floor.min.x) / span_x) * size;
            let py1 = my + ((z1 - floor.min.y) / span_z) * size;
            let t = block.material.tint();
            let col = [t[0], t[1], t[2], 0.95];
            self.hud.rect(
                px0,
                py0,
                (px1 - px0).max(1.0),
                (py1 - py0).max(1.0),
                col,
            );
        }

        // Jugador: posicion y direccion.
        let p = view.feet;
        let pcx = mx + ((p.x - floor.min.x) / span_x) * size;
        let pcy = my + ((p.z - floor.min.y) / span_z) * size;
        let yaw = view.yaw_deg.to_radians();
        let fx = -yaw.sin();
        let fy = -yaw.cos();
        let len = size * 0.20;
        let thickness = (2.0 * scale).max(1.0);
        let arrow_col = [1.0, 0.9, 0.3, 1.0];

        // Linea del mango.
        let tail_x = pcx - fx * len * 0.6;
        let tail_y = pcy - fy * len * 0.6;
        let tip_x = pcx + fx * len;
        let tip_y = pcy + fy * len;
        draw_minimap_line(&mut self.hud, tail_x, tail_y, tip_x, tip_y, thickness, arrow_col);

        // Punta.
        let head_len = len * 0.45;
        let perp_x = -fy;
        let perp_y = fx;
        let base_x = tip_x - fx * head_len;
        let base_y = tip_y - fy * head_len;
        let left_x = base_x + perp_x * (head_len * 0.5);
        let left_y = base_y + perp_y * (head_len * 0.5);
        let right_x = base_x - perp_x * (head_len * 0.5);
        let right_y = base_y - perp_y * (head_len * 0.5);
        draw_minimap_line(&mut self.hud, tip_x, tip_y, left_x, left_y, thickness, arrow_col);
        draw_minimap_line(&mut self.hud, tip_x, tip_y, right_x, right_y, thickness, arrow_col);

        // Punto del jugador.
        let dot = (3.0 * scale).max(2.0);
        self.hud.rect(pcx - dot * 0.5, pcy - dot * 0.5, dot, dot, [1.0, 1.0, 1.0, 1.0]);

        // Indicadores de equipo (placeholder).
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
        unsafe { gl.disable(glow::BLEND); }
    }

    fn draw_scoreboard(&mut self, gl: &glow::Context, width: u32, height: u32, health: f32) {
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let (w, h) = (width as f32, height as f32);
        self.hud.begin(w, h);
        let px = self.hud.scale();
        let panel_w = 360.0 * px;
        let panel_h = 120.0 * px;
        let bx = (w - panel_w) * 0.5;
        let by = (h - panel_h) * 0.5;
        self.hud.rect(bx, by, panel_w, panel_h, [0.05, 0.08, 0.12, 0.85]);
        let title = "SCOREBOARD";
        let tw = title.len() as f32 * 6.0 * px * 1.5;
        self.hud.text(bx + (panel_w - tw) * 0.5, by + 8.0 * px, px * 1.5, [0.9, 0.95, 1.0, 1.0], title);
        // header
        self.hud.text(bx + 12.0 * px, by + 32.0 * px, px, [0.7, 0.75, 0.85, 1.0], "Jugador");
        self.hud.text(bx + 180.0 * px, by + 32.0 * px, px, [0.7, 0.75, 0.85, 1.0], "Vida");
        self.hud.text(bx + 260.0 * px, by + 32.0 * px, px, [0.7, 0.75, 0.85, 1.0], "Ping");
        // row local
        self.hud.text(bx + 12.0 * px, by + 52.0 * px, px, [1.0, 1.0, 1.0, 1.0], "Jugador");
        let hp = format!("{:.0}", health);
        self.hud.text(bx + 180.0 * px, by + 52.0 * px, px, [1.0, 1.0, 1.0, 1.0], &hp);
        self.hud.text(bx + 260.0 * px, by + 52.0 * px, px, [1.0, 1.0, 1.0, 1.0], "--");
        let _ = self.hud.draw(gl);
        unsafe { gl.disable(glow::BLEND); }
    }
    pub fn draw_find_server(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        mouse: (f32, f32),
        clicked: bool,
        servers: &mut Vec<(String, std::net::SocketAddr)>,
        selected: &mut usize,
        direct: &mut String,
    ) -> MenuAction {
        let hud = &mut self.hud;
        hud.begin(width as f32, height as f32);
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        let px = hud.scale();
        let (w, h) = (width as f32, height as f32);
        let cx = w * 0.5;

        let title = "BUSCAR SERVIDOR";
        let tw = title.len() as f32 * 6.0 * px * 2.0;
        hud.text(cx - tw * 0.5, h * 0.12, px * 2.0, [0.9, 0.95, 1.0, 1.0], title);

        let mut action = MenuAction::None;
        let list_w = 520.0 * px;
        let lx = cx - list_w * 0.5;
        let row_h = 36.0 * px;
        let row_gap = 6.0 * px;
        let start_y = h * 0.22;
        let max_rows = 8usize;
        let n = servers.len().min(max_rows);

        // Server list
        if servers.is_empty() {
            hud.text(lx, start_y, px * 1.2, [0.7, 0.7, 0.7, 1.0], "Sin servidores. Pulsa BUSCAR LAN.");
        }
        for i in 0..n {
            let ry = start_y + i as f32 * (row_h + row_gap);
            let hover = mouse.0 >= lx && mouse.0 <= lx + list_w && mouse.1 >= ry && mouse.1 <= ry + row_h;
            if clicked && hover {
                *selected = i;
            }
            let bg = if i == *selected { [0.25, 0.35, 0.55, 0.9] } else { [0.12, 0.16, 0.22, 0.85] };
            hud.rect(lx, ry, list_w, row_h, bg);
            let label = format!("{}  -  {}", servers[i].0, servers[i].1);
            hud.text(lx + 10.0 * px, ry + row_h * 0.28, px * 1.1, [0.9, 0.95, 1.0, 1.0], &label);
        }

        // Direct IP row
        let direct_idx = servers.len();
        let direct_y = start_y + n as f32 * (row_h + row_gap) + 8.0 * px;
        let direct_hover = mouse.0 >= lx && mouse.0 <= lx + list_w && mouse.1 >= direct_y && mouse.1 <= direct_y + row_h;
        if clicked && direct_hover {
            *selected = direct_idx;
        }
        let dbg = if *selected == direct_idx { [0.25, 0.35, 0.55, 0.9] } else { [0.12, 0.16, 0.22, 0.85] };
        hud.rect(lx, direct_y, list_w, row_h, dbg);
        let dlabel = if direct.is_empty() { "IP:puerto directo (ej. 127.0.0.1:27015)".to_string() } else { format!("IP:puerto: {}", direct) };
        hud.text(lx + 10.0 * px, direct_y + row_h * 0.28, px * 1.1, [1.0, 0.9, 0.5, 1.0], &dlabel);

        // Buttons
        let btn_w = 200.0 * px;
        let btn_h = 40.0 * px;
        let gap = 12.0 * px;
        let by = direct_y + row_h + 16.0 * px;
        // Scan
        let sx = cx - btn_w - gap * 0.5;
        let scan_hover = mouse.0 >= sx && mouse.0 <= sx + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
        hud.rect(sx, by, btn_w, btn_h, if scan_hover { [0.3, 0.5, 0.8, 0.9] } else { [0.15, 0.2, 0.3, 0.8] });
        let sl = "BUSCAR LAN";
        let slw = sl.len() as f32 * 6.0 * px * 1.3;
        hud.text(sx + (btn_w - slw) * 0.5, by + btn_h * 0.3, px * 1.3, [1.0, 1.0, 1.0, 1.0], sl);
        if clicked && scan_hover {
            action = MenuAction::ScanLan;
        }
        // Connect
        let conn_x = cx + gap * 0.5;
        let conn_hover = mouse.0 >= conn_x && mouse.0 <= conn_x + btn_w && mouse.1 >= by && mouse.1 <= by + btn_h;
        hud.rect(conn_x, by, btn_w, btn_h, if conn_hover { [0.3, 0.6, 0.4, 0.95] } else { [0.18, 0.35, 0.25, 0.9] });
        let cl = "CONECTAR";
        let clw = cl.len() as f32 * 6.0 * px * 1.3;
        hud.text(conn_x + (btn_w - clw) * 0.5, by + btn_h * 0.3, px * 1.3, [1.0, 1.0, 1.0, 1.0], cl);
        if clicked && conn_hover {
            action = MenuAction::Connect;
        }
        // Back
        let back_y = by + btn_h + gap;
        let bx = cx - btn_w * 0.5;
        let back_hover = mouse.0 >= bx && mouse.0 <= bx + btn_w && mouse.1 >= back_y && mouse.1 <= back_y + btn_h;
        hud.rect(bx, back_y, btn_w, btn_h, if back_hover { [0.3, 0.5, 0.8, 0.9] } else { [0.15, 0.2, 0.3, 0.8] });
        let bl = "VOLVER";
        let blw = bl.len() as f32 * 6.0 * px * 1.3;
        hud.text(bx + (btn_w - blw) * 0.5, back_y + btn_h * 0.3, px * 1.3, [1.0, 1.0, 1.0, 1.0], bl);
        if clicked && back_hover {
            action = MenuAction::Back;
        }

        // hint
        hud.text(lx, back_y + btn_h + 8.0 * px, px * 1.0, [0.6, 0.6, 0.6, 1.0], "R: buscar LAN. Enter: conectar. Backspace: volver.");

        if let Err(e) = hud.draw(gl) {
            log::error!("hud: {e}");
        }
        unsafe { gl.disable(glow::BLEND); }
        action
    }

}

fn draw_minimap_line(hud: &mut hud::Hud, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: [f32; 4]) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = x0 + dx * t;
        let y = y0 + dy * t;
        hud.rect(x - thickness * 0.5, y - thickness * 0.5, thickness, thickness, color);
    }
}

