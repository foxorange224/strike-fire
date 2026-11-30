//! Malla estática del mundo: piso por baldosas + bloques.
//!
//! Todo se hornea en **coordenadas de mundo** (sin modelo por bloque): el mapa
//! del MVP es estático y así cada pasada es una sola llamada de dibujo. El test
//! de escala es directo: una baldosa = 1 bloque = 1 unidad.
//!
//! Las caras se emiten con *winding* antihorario visto desde fuera, para poder
//! usar `GL_CULL_FACE`. El sombreado va horneado en el color de vértice (arriba
//! más claro, abajo más oscuro). Piso y bloques comparten shader pero usan
//! texturas distintas, por eso son dos rangos del mismo VBO.

use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use glow::HasContext;
use sf_common::world::{Block, Floor, World};

use super::gl::Shader;
use super::texture::{self, Texture};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct WorldVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 3],
}

const VERTEX_SHADER: &str = r#"
#version 120
uniform mat4 u_vp;
attribute vec3 a_pos;
attribute vec2 a_uv;
attribute vec3 a_color;
varying vec2 v_uv;
varying vec3 v_color;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    gl_Position = u_vp * vec4(a_pos, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
#version 120
uniform sampler2D u_tex;
varying vec2 v_uv;
varying vec3 v_color;
void main() {
    vec4 texel = texture2D(u_tex, v_uv);
    gl_FragColor = vec4(texel.rgb * v_color, 1.0);
}
"#;

/// Tinte del piso (la rejilla ya viene en la textura).
const FLOOR_TINT: [f32; 3] = [0.70, 0.72, 0.68];

/// Sombreado por orientación de cara, para que los volúmenes se lean sin luces.
const SHADE_TOP: f32 = 1.0;
const SHADE_BOTTOM: f32 = 0.45;
const SHADE_X: f32 = 0.80;
const SHADE_Z: f32 = 0.90;

pub struct WorldRenderer {
    shader: Shader,
    vbo: glow::Buffer,
    u_vp: glow::UniformLocation,
    floor_texture: Texture,
    block_texture: Texture,
    floor_vertices: i32,
    block_vertices: i32,
    block_first: i32,
}

impl WorldRenderer {
    pub fn new(gl: &glow::Context, world: &World) -> Result<Self, String> {
        let tile = texture::TILE_SIZE;
        let floor_texture =
            Texture::new_mipmapped(gl, tile as u32, tile as u32, &texture::floor_tile())?;
        let block_texture =
            Texture::new_mipmapped(gl, tile as u32, tile as u32, &texture::block_tile())?;

        let mut floor_vertices = Vec::new();
        push_floor(&world.floor, &mut floor_vertices);

        let mut block_vertices = Vec::new();
        for block in &world.blocks {
            push_block(block, &mut block_vertices);
        }

        // Un solo VBO: [piso][bloques].
        let mut all = floor_vertices;
        let floor_count = all.len() as i32;
        let block_first = floor_count;
        all.extend_from_slice(&block_vertices);
        let block_count = all.len() as i32 - block_first;

        let shader = Shader::new(
            gl,
            VERTEX_SHADER,
            FRAGMENT_SHADER,
            &["a_pos", "a_uv", "a_color"],
        )?;
        let u_vp = shader.uniform(gl, "u_vp")?;
        let u_tex = shader.uniform(gl, "u_tex")?;

        let vbo = unsafe { gl.create_buffer()? };
        unsafe {
            shader.bind(gl);
            gl.uniform_1_i32(Some(&u_tex), 0);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&all),
                glow::STATIC_DRAW,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }

        // Evita el parpadeo de costuras entre bloques adyacentes: mipmaps sí,
        // pero sin mezcla lineal entre niveles (NEAREST_MIPMAP_NEAREST).
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(block_texture.id));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST_MIPMAP_NEAREST as i32,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        Ok(Self {
            shader,
            vbo,
            u_vp,
            floor_texture,
            block_texture,
            floor_vertices: floor_count,
            block_vertices: block_count,
            block_first,
        })
    }

    pub fn draw(&self, gl: &glow::Context, view_projection: &Mat4) {
        unsafe {
            self.shader.bind(gl);
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_vp),
                false,
                &view_projection.to_cols_array(),
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));

            let stride = size_of::<WorldVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 3, glow::FLOAT, false, stride, 20);

            self.floor_texture.bind(gl, 0);
            gl.draw_arrays(glow::TRIANGLES, 0, self.floor_vertices);

            self.block_texture.bind(gl, 0);
            gl.draw_arrays(glow::TRIANGLES, self.block_first, self.block_vertices);

            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.disable_vertex_attrib_array(2);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }
}

fn push_floor(floor: &Floor, out: &mut Vec<WorldVertex>) {
    let x_start = floor.min.x.floor() as i32;
    let x_end = floor.max.x.ceil() as i32;
    let z_start = floor.min.y.floor() as i32;
    let z_end = floor.max.y.ceil() as i32;

    for iz in z_start..z_end {
        for ix in x_start..x_end {
            let (x0, x1) = (ix as f32, ix as f32 + 1.0);
            let (z0, z1) = (iz as f32, iz as f32 + 1.0);
            let center = Vec2::new(x0 + 0.5, z0 + 0.5);
            if floor
                .holes
                .iter()
                .any(|hole| hole.contains(center))
            {
                continue;
            }
            push_quad(
                out,
                [
                    Vec3::new(x0, 0.0, z1),
                    Vec3::new(x1, 0.0, z1),
                    Vec3::new(x1, 0.0, z0),
                    Vec3::new(x0, 0.0, z0),
                ],
                Vec2::splat(1.0),
                FLOOR_TINT,
            );
        }
    }
}

fn push_block(block: &Block, out: &mut Vec<WorldVertex>) {
    let (min, max) = (block.min, block.max);
    let base = block.material.tint();
    let shade = |k: f32| [base[0] * k, base[1] * k, base[2] * k];

    let size = max - min;
    let uv_x = Vec2::new(size.z, size.y);
    let uv_y = Vec2::new(size.x, size.z);
    let uv_z = Vec2::new(size.x, size.y);

    // +X
    push_quad(
        out,
        [
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(max.x, max.y, max.z),
        ],
        uv_x,
        shade(SHADE_X),
    );
    // -X
    push_quad(
        out,
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(min.x, max.y, min.z),
        ],
        uv_x,
        shade(SHADE_X),
    );
    // +Y
    push_quad(
        out,
        [
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, max.y, min.z),
        ],
        uv_y,
        shade(SHADE_TOP),
    );
    // -Y
    push_quad(
        out,
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(min.x, min.y, max.z),
        ],
        uv_y,
        shade(SHADE_BOTTOM),
    );
    // +Z
    push_quad(
        out,
        [
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(min.x, max.y, max.z),
        ],
        uv_z,
        shade(SHADE_Z),
    );
    // -Z
    push_quad(
        out,
        [
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(max.x, max.y, min.z),
        ],
        uv_z,
        shade(SHADE_Z),
    );
}

/// Emite dos triángulos (A,B,C y A,C,D) con UVs `(0,0),(u,0),(u,v),(0,v)`.
fn push_quad(out: &mut Vec<WorldVertex>, corners: [Vec3; 4], uv_max: Vec2, color: [f32; 3]) {
    let uvs = [
        Vec2::new(0.0, 0.0),
        Vec2::new(uv_max.x, 0.0),
        Vec2::new(uv_max.x, uv_max.y),
        Vec2::new(0.0, uv_max.y),
    ];
    let vertex = |index: usize| WorldVertex {
        pos: corners[index].to_array(),
        uv: uvs[index].to_array(),
        color,
    };
    out.extend_from_slice(&[
        vertex(0),
        vertex(1),
        vertex(2),
        vertex(0),
        vertex(2),
        vertex(3),
    ]);
}
