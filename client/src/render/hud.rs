//! HUD: un único batch de quads en coordenadas de píxel.
//!
//! Todo el HUD (crosshair y texto) se acumula en un `Vec` y se sube en una
//! sola llamada de dibujo por frame. Los quads se alinean a píxel entero
//! (`round`) para que no aparezcan medios píxeles borrosos.

use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glow::HasContext;

use super::font::{self, GLYPH_H, GLYPH_W};
use super::gl::Shader;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct HudVertex {
    pos: [f32; 2],
    color: [f32; 4],
}

const VERTEX_SHADER: &str = r#"
#version 120
attribute vec2 a_pos;
attribute vec4 a_color;
varying vec4 v_color;
void main() {
    v_color = a_color;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
#version 120
varying vec4 v_color;
void main() {
    gl_FragColor = v_color;
}
"#;

pub struct Hud {
    shader: Shader,
    vbo: glow::Buffer,
    vertices: Vec<HudVertex>,
    screen: (f32, f32),
    scale: f32,
}

impl Hud {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let shader = Shader::new(gl, VERTEX_SHADER, FRAGMENT_SHADER, &["a_pos", "a_color"])?;
        let vbo = unsafe { gl.create_buffer()? };
        Ok(Self {
            shader,
            vbo,
            vertices: Vec::with_capacity(4096),
            screen: (1.0, 1.0),
            scale: 1.0,
        })
    }

    /// Prepara un frame: fija el tamaño de pantalla y vacía el batch.
    pub fn begin(&mut self, width: f32, height: f32) {
        self.screen = (width.max(1.0), height.max(1.0));
        self.vertices.clear();
        // Escala entera del HUD: 1x a 720p, 2x a 1440p. Nunca fracciones.
        self.scale = (height / 760.0).round().max(1.0);
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Rectángulo en píxeles de pantalla, origen arriba-izquierda.
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let (sw, sh) = self.screen;
        let x0 = x / sw * 2.0 - 1.0;
        let x1 = (x + w) / sw * 2.0 - 1.0;
        let y0 = 1.0 - y / sh * 2.0;
        let y1 = 1.0 - (y + h) / sh * 2.0;

        let v = |px: f32, py: f32| HudVertex {
            pos: [px, py],
            color,
        };
        self.vertices.extend_from_slice(&[
            v(x0, y0),
            v(x1, y0),
            v(x1, y1),
            v(x0, y0),
            v(x1, y1),
            v(x0, y1),
        ]);
    }

    /// Texto con la fuente 5×7. `pixel` es el tamaño de un píxel de glifo.
    pub fn text(&mut self, x: f32, y: f32, pixel: f32, color: [f32; 4], text: &str) {
        let mut cursor = x;
        for ch in text.chars() {
            if let Some(rows) = font::glyph(ch) {
                debug_assert_eq!(rows.len(), GLYPH_H);
                for (row, bits) in rows.iter().enumerate() {
                    for col in 0..GLYPH_W {
                        let lit = bits & (1 << (GLYPH_W - 1 - col)) != 0;
                        if lit {
                            self.rect(
                                cursor + col as f32 * pixel,
                                y + row as f32 * pixel,
                                pixel,
                                pixel,
                                color,
                            );
                        }
                    }
                }
            }
            cursor += font::ADVANCE as f32 * pixel;
        }
    }

    /// Crosshair centrada con contorno oscuro para que se lea sobre cualquier
    /// fondo.
    pub fn crosshair(&mut self) {
        let s = self.scale;
        let (cx, cy) = (self.screen.0 * 0.5, self.screen.1 * 0.5);
        let gap = 3.0 * s;
        let arm = 8.0 * s;
        let thick = 2.0 * s;
        let outline = s;

        let arms = [
            (cx - thick * 0.5, cy - gap - arm, thick, arm),
            (cx - thick * 0.5, cy + gap, thick, arm),
            (cx - gap - arm, cy - thick * 0.5, arm, thick),
            (cx + gap, cy - thick * 0.5, arm, thick),
        ];

        let dark = [0.02, 0.03, 0.05, 0.65];
        let light = [0.92, 0.96, 1.0, 0.95];

        for (x, y, w, h) in arms {
            self.rect(
                x - outline,
                y - outline,
                w + outline * 2.0,
                h + outline * 2.0,
                dark,
            );
        }
        for (x, y, w, h) in arms {
            self.rect(x, y, w, h, light);
        }
    }

    pub fn draw(&mut self, gl: &glow::Context) -> Result<(), String> {
        if self.vertices.is_empty() {
            return Ok(());
        }
        unsafe {
            self.shader.bind(gl);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&self.vertices),
                glow::STREAM_DRAW,
            );

            let stride = size_of::<HudVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, stride, 8);

            gl.draw_arrays(glow::TRIANGLES, 0, self.vertices.len() as i32);

            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        Ok(())
    }
}
