//! Cielo degradado.
//!
//! Se dibuja como un quad a pantalla completa con profundidad desactivada,
//! **antes** que el mundo. El degradado se calcula en el fragment shader para
//! que no dependa de la resolución: horizonte claro abajo, azul arriba, con una
//! curva suave para que la transición no parezca una banda.

use bytemuck::{Pod, Zeroable};
use glow::HasContext;

use super::gl::Shader;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkyVertex {
    pos: [f32; 2],
    /// 0 = borde inferior de la pantalla, 1 = borde superior.
    height: f32,
}

const VERTEX_SHADER: &str = r#"
#version 120
attribute vec2 a_pos;
attribute float a_height;
varying float v_height;
void main() {
    v_height = a_height;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
#version 120
uniform vec3 u_top;
uniform vec3 u_horizon;
varying float v_height;
void main() {
    float t = clamp(v_height, 0.0, 1.0);
    gl_FragColor = vec4(mix(u_horizon, u_top, pow(t, 0.75)), 1.0);
}
"#;

pub struct Sky {
    shader: Shader,
    vbo: glow::Buffer,
}

impl Sky {
    pub fn new(gl: &glow::Context, top: [f32; 3], horizon: [f32; 3]) -> Result<Self, String> {
        let shader = Shader::new(gl, VERTEX_SHADER, FRAGMENT_SHADER, &["a_pos", "a_height"])?;
        let u_top = shader.uniform(gl, "u_top")?;
        let u_horizon = shader.uniform(gl, "u_horizon")?;

        let vertices = [
            SkyVertex {
                pos: [-1.0, -1.0],
                height: 0.0,
            },
            SkyVertex {
                pos: [1.0, -1.0],
                height: 0.0,
            },
            SkyVertex {
                pos: [1.0, 1.0],
                height: 1.0,
            },
            SkyVertex {
                pos: [-1.0, -1.0],
                height: 0.0,
            },
            SkyVertex {
                pos: [1.0, 1.0],
                height: 1.0,
            },
            SkyVertex {
                pos: [-1.0, 1.0],
                height: 1.0,
            },
        ];

        let vbo = unsafe { gl.create_buffer()? };
        unsafe {
            shader.bind(gl);
            gl.uniform_3_f32(Some(&u_top), top[0], top[1], top[2]);
            gl.uniform_3_f32(Some(&u_horizon), horizon[0], horizon[1], horizon[2]);

            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STATIC_DRAW,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }

        Ok(Self { shader, vbo })
    }

    pub fn draw(&self, gl: &glow::Context) {
        unsafe {
            self.shader.bind(gl);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));

            let stride = std::mem::size_of::<SkyVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, stride, 8);

            gl.draw_arrays(glow::TRIANGLES, 0, 6);

            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }
}
