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
use crate::view::Camera;

use self::player::PlayerView;

/// Azul del cénit.
pub const SKY_TOP: [f32; 3] = [0.24, 0.50, 0.84];
/// Color del horizonte (también se usa como color de limpieza).
pub const SKY_HORIZON: [f32; 3] = [0.78, 0.87, 0.95];

pub struct Renderer {
    hud: hud::Hud,
    sky: sky::Sky,
    world: world::WorldRenderer,
    player: player::PlayerModel,
}

impl Renderer {
    pub fn new(gl: &glow::Context, world: &World) -> Result<Self, String> {
        let hud = hud::Hud::new(gl)?;
        let sky = sky::Sky::new(gl, SKY_TOP, SKY_HORIZON)?;
        let world = world::WorldRenderer::new(gl, world)?;
        let player = player::PlayerModel::new(gl)?;
        Ok(Self {
            hud,
            sky,
            world,
            player,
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
                .draw_hand(gl, &view_projection, camera, view.walk_phase, view.walk_amount, view.crouch);
        } else {
            self.player.draw(gl, &view_projection, view);
        }

        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
        }
        self.draw_hud(gl, width, height, stats);
    }

    fn draw_hud(&mut self, gl: &glow::Context, width: u32, height: u32, stats: &FrameStats) {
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

        if let Err(err) = self.hud.draw(gl) {
            log::error!("no se pudo dibujar el HUD: {err}");
        }
    }
}
