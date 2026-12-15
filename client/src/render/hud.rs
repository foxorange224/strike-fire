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

/// Multiplicador de la interfaz en pantallas táctiles. El layout (botones,
/// paneles, barras) crece un 50 % para que los dedos tengan sitio; en
/// escritorio es 1 y no cambia nada.
#[cfg(target_os = "android")]
pub const TOUCH_UI_MUL: f32 = 1.5;
#[cfg(not(target_os = "android"))]
pub const TOUCH_UI_MUL: f32 = 1.0;

/// Tamaño de letra de los menús para una escala de layout dada. Debe seguir
/// a `Hud::begin`: en escritorio coincide con `px.max(2.0)` (2 px salvo a
/// partir de 1440p), y en táctil el texto crece al ritmo del layout para que
/// siga siendo legible sobre un móvil.
pub fn text_scale_from(layout: f32) -> f32 {
    #[cfg(target_os = "android")]
    {
        (layout * 2.0).round().clamp(2.0, 3.0)
    }
    #[cfg(not(target_os = "android"))]
    {
        layout.round().clamp(2.0, 3.0)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct HudVertex {
    pos: [f32; 2],
    color: [f32; 4],
}

/// Estado resumido del jugador que alimenta la animación de la mira.
#[derive(Debug, Clone, Copy, Default)]
pub struct CrosshairState {
    /// 0 quieto, 1 caminando, >1 esprintando.
    pub walk: f32,
    /// 0 sin esprintar, 1 esprintando a tope.
    pub sprint: f32,
    /// 0 de pie, 1 totalmente agachado.
    pub crouch: f32,
    /// 0 sin deslizar, 1 deslizándose.
    pub slide: f32,
    /// Fase del ciclo de caminar, en radianes.
    pub phase: f32,
    /// Tiempo acumulado para la respiración en reposo.
    pub time: f32,
    /// Golpe de melee reciente, de 0 a 1.
    pub melee_flash: f32,
}

/// Pose ya resuelta de la mira, en píxeles de pantalla.
#[derive(Debug, Clone, Copy)]
pub struct CrosshairPose {
    pub gap: f32,
    pub arm: f32,
    pub thickness: f32,
    pub tilt_deg: f32,
    pub offset: [f32; 2],
    pub color: [f32; 4],
    /// 0 oculto, 1 punto central visible (al agacharse).
    pub dot_alpha: f32,
}

impl CrosshairPose {
    /// Traduce el estado del jugador a una pose sutil: el centro queda fijo
    /// (solo un balanceo de como máximo un píxel), y lo que cambia sobre todo
    /// es la separación, el largo de los brazos, la inclinación y el color.
    pub fn from_state(state: CrosshairState, scale: f32) -> Self {
        let s = scale.max(1.0);
        let walk = state.walk.clamp(0.0, 1.35);
        let sprint = state.sprint.clamp(0.0, 1.0);
        let crouch = state.crouch.clamp(0.0, 1.0);
        let slide = state.slide.clamp(0.0, 1.0);
        let melee = state.melee_flash.clamp(0.0, 1.0);

        let breathing = (state.time * 2.1).sin() * 0.35 * s;
        let step = (state.phase * 2.0).sin() * 0.8 * walk * s;
        let gap = ((4.0 + walk * 3.2 + sprint * 2.4 + slide * 10.0 - crouch * 0.8) * s
            + breathing
            + step
            + melee * 3.0 * s)
            .max(2.0 * s);
        let arm = ((8.0 + crouch * 2.5 - sprint * 1.5 - slide - melee * 1.5) * s).max(5.0 * s);
        let thickness = (2.0 * s).max(1.0);

        // Al deslizar la mira se inclina y oscila un poco, como si derrapara.
        let tilt_deg = slide * (6.0 + 2.5 * (state.phase * 1.6).sin());

        let max_bob = 1.2 * s;
        let offset = [
            ((state.phase.sin() * 0.45 * walk * s + (state.time * 0.9).sin() * 0.15 * s)
                .clamp(-max_bob, max_bob)),
            ((-(state.phase * 2.0).sin().abs() * 0.4 * walk * s
                + (state.time * 0.7).cos() * 0.1 * s)
                .clamp(-max_bob, max_bob)),
        ];

        let mut color = [0.92, 0.96, 1.0, 0.95];
        color = mix_color(color, [0.55, 1.0, 0.9, 0.95], crouch * 0.65);
        color = mix_color(color, [1.0, 0.82, 0.5, 0.9], sprint * 0.55);
        color = mix_color(color, [1.0, 0.6, 0.3, 0.95], slide * 0.8);
        color = mix_color(color, [1.0, 1.0, 1.0, 1.0], melee * 0.4);

        Self {
            gap,
            arm,
            thickness,
            tilt_deg,
            offset,
            color,
            // El punto es de precisión: desaparece al deslizar, que es todo lo
            // contrario a un estado de puntería estable.
            dot_alpha: ((crouch - 0.55) / 0.45).clamp(0.0, 1.0) * (1.0 - slide),
        }
    }
}

fn mix_color(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

const VERTEX_SHADER: &str = r#"
attribute vec2 a_pos;
attribute vec4 a_color;
varying vec4 v_color;
void main() {
    v_color = a_color;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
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
        // `ui_scale`: entero y dependiente de ambas dimensiones para que en
        // ventanas estrechas el HUD no crezca de más. 1x hasta 1080p, 2x a
        // partir de 1440p. Nunca fracciones: la fuente pixel-art quedaría
        // borrosa y los rectángulos caerían en medios píxeles.
        //
        // En táctil se multiplica por `TOUCH_UI_MUL` (1.5) para agrandar la
        // interfaz en el móvil. La geometría sigue redondeándose al dibujar y
        // los tamaños de letra pasan por `text_scale`, que sí son enteros.
        let by_height = height / 760.0;
        let by_width = width / 1280.0;
        self.scale = by_height.min(by_width).round().clamp(1.0, 3.0) * TOUCH_UI_MUL;
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Tamaño de letra de los menús para la escala de este frame. Siempre
    /// entero: a 1.5x de layout el texto sube de 2 a 3 px sin borrosidad.
    pub fn text_scale(&self) -> f32 {
        text_scale_from(self.scale)
    }

    /// Ancho exacto de un texto, contando caracteres (no bytes UTF-8) y con
    /// el mismo redondeo que usa `text`. Es la base de todos los centrados.
    pub fn text_width(&self, pixel: f32, text: &str) -> f32 {
        let pixel = pixel.round().max(1.0);
        text.chars().count() as f32 * font::ADVANCE as f32 * pixel
    }

    /// Mayor tamaño de píxel de glifo que cabe en `max_width`, manteniendo la
    /// escala entera. Evita que una etiqueta larga se salga de su botón.
    pub fn text_pixel_to_fit(&self, max_width: f32, text: &str) -> f32 {
        let chars = text.chars().count().max(1) as f32;
        (max_width / (chars * font::ADVANCE as f32))
            .floor()
            .max(1.0)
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

    /// Triángulo relleno en píxeles de pantalla, sin redondear. Se usa para
    /// formas con diagonales (la flecha del minimapa) y para los brazos
    /// rotados de la mira.
    pub fn triangle(&mut self, a: [f32; 2], b: [f32; 2], c: [f32; 2], color: [f32; 4]) {
        let (sw, sh) = self.screen;
        let v = |p: [f32; 2]| HudVertex {
            pos: [p[0] / sw * 2.0 - 1.0, 1.0 - p[1] / sh * 2.0],
            color,
        };
        self.vertices.extend_from_slice(&[v(a), v(b), v(c)]);
    }

    /// Quad convexo o cóncavo formado por dos triángulos. El orden de los
    /// puntos debe recorrer el contorno; el culling está desactivado en el HUD.
    pub fn quad(&mut self, points: [[f32; 2]; 4], color: [f32; 4]) {
        self.triangle(points[0], points[1], points[2], color);
        self.triangle(points[0], points[2], points[3], color);
    }

    /// Flecha del jugador compartida por el minimapa y el mapa completo. Con
    /// `yaw_deg = 0` apunta hacia arriba; el resto de ángulos la giran como la
    /// dirección de vista en el mapa.
    pub fn player_arrow(&mut self, cx: f32, cy: f32, yaw_deg: f32, len: f32, fill: [f32; 4]) {
        let (sin_yaw, cos_yaw) = yaw_deg.to_radians().sin_cos();
        let fx = -sin_yaw;
        let fy = -cos_yaw;
        let px = -fy;
        let py = fx;
        let tip = [cx + fx * len * 0.6, cy + fy * len * 0.6];
        let left = [
            cx - fx * len * 0.4 + px * len * 0.42,
            cy - fy * len * 0.4 + py * len * 0.42,
        ];
        let right = [
            cx - fx * len * 0.4 - px * len * 0.42,
            cy - fy * len * 0.4 - py * len * 0.42,
        ];
        let notch = [cx - fx * len * 0.1, cy - fy * len * 0.1];
        let outline = |point: [f32; 2]| [cx + (point[0] - cx) * 1.28, cy + (point[1] - cy) * 1.28];
        let outline_color = [0.02, 0.03, 0.05, 0.92];
        self.triangle(outline(notch), outline(tip), outline(left), outline_color);
        self.triangle(outline(notch), outline(right), outline(tip), outline_color);
        self.triangle(notch, tip, left, fill);
        self.triangle(notch, right, tip, fill);
    }

    /// Texto con la fuente 5×7. `pixel` es el tamaño de un píxel de glifo.
    /// Se fuerza a píxeles enteros para que el texto se vea nítido sin
    /// subpixel blur ni aliasing.
    pub fn text(&mut self, x: f32, y: f32, pixel: f32, color: [f32; 4], text: &str) {
        let pixel = pixel.round().max(1.0);
        let mut cursor = x.round();
        let y = y.round();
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

    /// Texto con sombra de 1 píxel para legibilidad sobre fondos oscuros o
    /// con colores. Dibuja primero una sombra negra translúcida desplazada
    /// (1,1) y luego el texto real encima.
    pub fn text_shadow(&mut self, x: f32, y: f32, pixel: f32, color: [f32; 4], text: &str) {
        self.text(x + pixel, y + pixel, pixel, [0.0, 0.0, 0.0, 0.6], text);
        self.text(x, y, pixel, color, text);
    }

    /// Crosshair centrada con contorno oscuro para que se lea sobre cualquier
    /// fondo. La pose llega ya calculada; aquí solo se dibujan cuatro brazos
    /// rotados alrededor del centro.
    pub fn crosshair(&mut self, pose: CrosshairPose) {
        let s = self.scale;
        let (cx, cy) = (
            self.screen.0 * 0.5 + pose.offset[0],
            self.screen.1 * 0.5 + pose.offset[1],
        );
        let (sin, cos) = pose.tilt_deg.to_radians().sin_cos();
        let directions = [[0.0, -1.0], [0.0, 1.0], [-1.0, 0.0], [1.0, 0.0]];
        let outline = s;
        let dark = [0.02, 0.03, 0.05, 0.65];

        // Primero todos los contornos y después todos los brazos claros: así
        // los segundos no quedan tapados por el contorno de otro brazo.
        for pass in 0..2 {
            let (color, gap, arm, thick) = if pass == 0 {
                (
                    dark,
                    (pose.gap - outline).max(0.0),
                    pose.arm + outline * 2.0,
                    pose.thickness + outline * 2.0,
                )
            } else {
                (pose.color, pose.gap, pose.arm, pose.thickness)
            };
            let half = thick * 0.5;
            for d in directions {
                let dx = d[0] * cos - d[1] * sin;
                let dy = d[0] * sin + d[1] * cos;
                let perp_x = -dy;
                let perp_y = dx;
                let inner_x = cx + dx * gap;
                let inner_y = cy + dy * gap;
                let outer_x = cx + dx * (gap + arm);
                let outer_y = cy + dy * (gap + arm);
                self.quad(
                    [
                        [inner_x + perp_x * half, inner_y + perp_y * half],
                        [outer_x + perp_x * half, outer_y + perp_y * half],
                        [outer_x - perp_x * half, outer_y - perp_y * half],
                        [inner_x - perp_x * half, inner_y - perp_y * half],
                    ],
                    color,
                );
            }
        }

        if pose.dot_alpha > 0.01 {
            let dot = (2.0 * s).max(1.0);
            self.rect(
                cx - dot * 0.5 - outline,
                cy - dot * 0.5 - outline,
                dot + outline * 2.0,
                dot + outline * 2.0,
                [dark[0], dark[1], dark[2], dark[3] * pose.dot_alpha],
            );
            self.rect(
                cx - dot * 0.5,
                cy - dot * 0.5,
                dot,
                dot,
                [
                    pose.color[0],
                    pose.color[1],
                    pose.color[2],
                    pose.color[3] * pose.dot_alpha,
                ],
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(state: CrosshairState) -> CrosshairPose {
        CrosshairPose::from_state(state, 1.0)
    }

    #[test]
    fn crouching_tightens_the_crosshair_and_shows_the_center_dot() {
        let idle = pose(CrosshairState::default());
        let crouched = pose(CrosshairState {
            crouch: 1.0,
            ..CrosshairState::default()
        });

        assert!(crouched.gap < idle.gap);
        assert!(crouched.arm > idle.arm);
        assert_eq!(idle.dot_alpha, 0.0);
        assert_eq!(crouched.dot_alpha, 1.0);
    }

    #[test]
    fn movement_opens_the_crosshair_and_sliding_opens_it_the_most() {
        let idle = pose(CrosshairState::default());
        let walking = pose(CrosshairState {
            walk: 1.0,
            ..CrosshairState::default()
        });
        let sprinting = pose(CrosshairState {
            walk: 1.35,
            sprint: 1.0,
            ..CrosshairState::default()
        });
        let sliding = pose(CrosshairState {
            walk: 1.35,
            sprint: 1.0,
            slide: 1.0,
            phase: 0.7,
            ..CrosshairState::default()
        });

        assert!(walking.gap > idle.gap);
        assert!(sprinting.gap > walking.gap);
        assert!(sliding.gap > sprinting.gap);
        assert!(sliding.tilt_deg.abs() > 0.0);
        assert_eq!(sprinting.tilt_deg, 0.0);
        assert_eq!(sliding.dot_alpha, 0.0);
    }

    #[test]
    fn melee_flash_kicks_the_crosshair_open() {
        let idle = pose(CrosshairState::default());
        let hit = pose(CrosshairState {
            melee_flash: 1.0,
            ..CrosshairState::default()
        });

        assert!(hit.gap > idle.gap);
        assert!(hit.arm < idle.arm);
    }

    #[test]
    fn idle_bob_stays_within_one_pixel() {
        for step in 0..240 {
            let p = pose(CrosshairState {
                time: step as f32 / 60.0,
                ..CrosshairState::default()
            });
            assert!(p.offset[0].abs() <= 1.2);
            assert!(p.offset[1].abs() <= 1.2);
        }
    }
}
