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

use std::collections::BTreeMap;
use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use glow::HasContext;
use sf_common::world::{Block, Floor, World};

use super::gl::Shader;
use super::texture::{self, Texture};

/// Lado de un chunk en bloques. El mapa del MVP es pequeño, pero dividir los
/// bloques permite descartar los que quedan fuera de cámara cuando los mods
/// añadan mapas grandes.
const CHUNK_SIZE: f32 = 8.0;

#[derive(Clone, Copy)]
struct Chunk {
    first: i32,
    count: i32,
    min: Vec3,
    max: Vec3,
}

struct Plane {
    normal: Vec3,
    d: f32,
}

/// Seis planos del frustum extraídos de la matriz vista-proyección. Compatible
/// con OpenGL (NDC -1..1).
struct Frustum {
    planes: [Plane; 6],
}

impl Frustum {
    fn from_view_projection(vp: &Mat4) -> Self {
        let row = |i: usize| vp.row(i);
        let raw = [
            row(3) + row(0),
            row(3) - row(0),
            row(3) + row(1),
            row(3) - row(1),
            row(3) + row(2),
            row(3) - row(2),
        ];
        let planes = raw.map(|p| {
            let normal = p.truncate();
            let len = normal.length().max(1e-6);
            Plane {
                normal: normal / len,
                d: p.w / len,
            }
        });
        Self { planes }
    }

    fn intersects(&self, min: Vec3, max: Vec3) -> bool {
        for plane in &self.planes {
            let positive = Vec3::new(
                if plane.normal.x >= 0.0 { max.x } else { min.x },
                if plane.normal.y >= 0.0 { max.y } else { min.y },
                if plane.normal.z >= 0.0 { max.z } else { min.z },
            );
            if plane.normal.dot(positive) + plane.d < 0.0 {
                return false;
            }
        }
        true
    }
}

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
varying vec3 v_world;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    v_world = a_pos;
    gl_Position = u_vp * vec4(a_pos, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
#version 120
uniform sampler2D u_tex;
uniform vec3 u_camera_pos;
uniform vec3 u_fog_color;
varying vec2 v_uv;
varying vec3 v_color;
varying vec3 v_world;
void main() {
    vec4 texel = texture2D(u_tex, v_uv);
    float dist = distance(v_world, u_camera_pos);
    // Niebla de distancia: oculta el borde del mapa y da profundidad. No
    // sustituye al LOD, pero es gratis y compatible con GL 2.1.
    float fog = clamp((dist - 34.0) / 46.0, 0.0, 1.0);
    vec3 lit = texel.rgb * v_color;
    gl_FragColor = vec4(mix(lit, u_fog_color, fog), 1.0);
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
    u_camera_pos: glow::UniformLocation,
    u_fog_color: glow::UniformLocation,
    floor_texture: Texture,
    block_texture: Texture,
    floor_vertices: i32,
    block_first: i32,
    chunks: Vec<Chunk>,
}

impl WorldRenderer {
    /// Libera los recursos GL al reconstruir la malla por un cambio de bloque.
    /// El contexto debe seguir vivo, igual que en `Texture::delete`.
    pub fn delete(&self, gl: &glow::Context) {
        self.shader.delete(gl);
        unsafe { gl.delete_buffer(self.vbo) };
        self.floor_texture.delete(gl);
        self.block_texture.delete(gl);
    }

    pub fn new(gl: &glow::Context, world: &World) -> Result<Self, String> {
        let tile = texture::TILE_SIZE;
        let floor_texture =
            Texture::new_mipmapped(gl, tile as u32, tile as u32, &texture::floor_tile())?;
        let block_texture =
            Texture::new_mipmapped(gl, tile as u32, tile as u32, &texture::block_tile())?;

        let mut floor_vertices = Vec::new();
        push_floor(&world.floor, &mut floor_vertices);

        // Agrupa los bloques por chunk para poder descartarlos por frustum.
        let mut by_chunk: BTreeMap<(i32, i32), (Vec<WorldVertex>, Vec3, Vec3)> = BTreeMap::new();
        for block in &world.blocks {
            let key = (
                (block.min.x / CHUNK_SIZE).floor() as i32,
                (block.min.z / CHUNK_SIZE).floor() as i32,
            );
            let entry = by_chunk
                .entry(key)
                .or_insert_with(|| (Vec::new(), block.min, block.max));
            entry.1 = entry.1.min(block.min);
            entry.2 = entry.2.max(block.max);
            push_block(world, block, &mut entry.0);
        }
        let mut block_vertices = Vec::new();
        let mut chunks = Vec::with_capacity(by_chunk.len());
        for (_, (vertices, min, max)) in by_chunk {
            let first = block_vertices.len() as i32;
            block_vertices.extend(vertices);
            chunks.push(Chunk {
                first,
                count: block_vertices.len() as i32 - first,
                min,
                max,
            });
        }

        // Un solo VBO: [piso][bloques].
        let mut all = floor_vertices;
        let floor_count = all.len() as i32;
        let block_first = floor_count;
        all.extend_from_slice(&block_vertices);

        let shader = Shader::new(
            gl,
            VERTEX_SHADER,
            FRAGMENT_SHADER,
            &["a_pos", "a_uv", "a_color"],
        )?;
        let u_vp = shader.uniform(gl, "u_vp")?;
        let u_camera_pos = shader.uniform(gl, "u_camera_pos")?;
        let u_fog_color = shader.uniform(gl, "u_fog_color")?;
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
            u_camera_pos,
            u_fog_color,
            floor_texture,
            block_texture,
            floor_vertices: floor_count,
            block_first,
            chunks,
        })
    }

    pub fn draw(&self, gl: &glow::Context, view_projection: &Mat4, camera_pos: Vec3) {
        unsafe {
            self.shader.bind(gl);
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_vp),
                false,
                &view_projection.to_cols_array(),
            );
            gl.uniform_3_f32(
                Some(&self.u_camera_pos),
                camera_pos.x,
                camera_pos.y,
                camera_pos.z,
            );
            // Mismo color que el horizonte del cielo.
            gl.uniform_3_f32(Some(&self.u_fog_color), 0.78, 0.87, 0.95);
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
            let frustum = Frustum::from_view_projection(view_projection);
            for chunk in &self.chunks {
                if frustum.intersects(chunk.min, chunk.max) {
                    gl.draw_arrays(glow::TRIANGLES, self.block_first + chunk.first, chunk.count);
                }
            }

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
            if floor.holes.iter().any(|hole| hole.contains(center)) {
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

fn push_block(world: &World, block: &Block, out: &mut Vec<WorldVertex>) {
    let (min, max) = (block.min, block.max);
    let base = block.material.tint();
    let shade = |k: f32| [base[0] * k, base[1] * k, base[2] * k];

    let size = max - min;
    let uv_x = Vec2::new(size.z, size.y);
    let uv_y = Vec2::new(size.x, size.z);
    let uv_z = Vec2::new(size.x, size.y);

    // Oclusión ambiental horneada: cada esquina se oscurece si hay otro bloque
    // o el suelo cerca. Es barato (el mapa es estático) y da contacto visual
    // sin necesidad de SSAO ni shadow maps en OpenGL 2.1.
    let mut face = |corners: [Vec3; 4], uv: Vec2, k: f32| {
        let color = shade(k);
        let ao = corners.map(|p| ambient_occlusion(world, block, p));
        push_quad_ao(out, corners, uv, color, ao);
    };

    // +X
    face(
        [
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(max.x, max.y, max.z),
        ],
        uv_x,
        SHADE_X,
    );
    // -X
    face(
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(min.x, max.y, min.z),
        ],
        uv_x,
        SHADE_X,
    );
    // +Y
    face(
        [
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, max.y, min.z),
        ],
        uv_y,
        SHADE_TOP,
    );
    // -Y
    face(
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(min.x, min.y, max.z),
        ],
        uv_y,
        SHADE_BOTTOM,
    );
    // +Z
    face(
        [
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(min.x, max.y, max.z),
        ],
        uv_z,
        SHADE_Z,
    );
    // -Z
    face(
        [
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(max.x, max.y, min.z),
        ],
        uv_z,
        SHADE_Z,
    );
}

/// Factor de oclusión de una esquina: 1.0 sin contacto, baja hasta 0.55 en
/// esquinas muy cerradas. Se excluye el propio bloque para no oscurecerse a sí
/// mismo.
fn ambient_occlusion(world: &World, source: &Block, point: Vec3) -> f32 {
    let mut contacts = 0;
    for other in &world.blocks {
        if other.min == source.min && other.max == source.max {
            continue;
        }
        let closest = point.clamp(other.min, other.max);
        if closest.distance_squared(point) < 0.35 * 0.35 {
            contacts += 1;
        }
    }
    let mut ao = 1.0 - 0.14 * contacts as f32;
    // Contacto con el suelo: las esquinas inferiores de un bloque se oscurecen.
    if point.y < 0.25 {
        ao -= (1.0 - (point.y / 0.25).clamp(0.0, 1.0)) * 0.18;
    }
    ao.clamp(0.55, 1.0)
}

/// Emite dos triángulos (A,B,C y A,C,D) con UVs `(0,0),(u,0),(u,v),(0,v)`.
fn push_quad(out: &mut Vec<WorldVertex>, corners: [Vec3; 4], uv_max: Vec2, color: [f32; 3]) {
    push_quad_ao(out, corners, uv_max, color, [1.0; 4]);
}

fn push_quad_ao(
    out: &mut Vec<WorldVertex>,
    corners: [Vec3; 4],
    uv_max: Vec2,
    color: [f32; 3],
    ao: [f32; 4],
) {
    let uvs = [
        Vec2::new(0.0, 0.0),
        Vec2::new(uv_max.x, 0.0),
        Vec2::new(uv_max.x, uv_max.y),
        Vec2::new(0.0, uv_max.y),
    ];
    let vertex = |index: usize| WorldVertex {
        pos: corners[index].to_array(),
        uv: uvs[index].to_array(),
        color: [
            color[0] * ao[index],
            color[1] * ao[index],
            color[2] * ao[index],
        ],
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

#[cfg(test)]
mod tests {
    use super::*;

    fn frustum() -> Frustum {
        let vp =
            glam::camera::rh::proj::opengl::perspective(70f32.to_radians(), 16.0 / 9.0, 0.1, 100.0)
                * glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        Frustum::from_view_projection(&vp)
    }

    #[test]
    fn el_frustum_ve_lo_que_esta_delante() {
        let f = frustum();
        assert!(f.intersects(Vec3::new(-1.0, -1.0, -5.0), Vec3::new(1.0, 1.0, -3.0)));
    }

    #[test]
    fn el_frustum_descarta_lo_que_esta_detras() {
        let f = frustum();
        assert!(!f.intersects(Vec3::new(-1.0, -1.0, 3.0), Vec3::new(1.0, 1.0, 5.0)));
    }

    #[test]
    fn el_frustum_descarta_lo_que_esta_muy_lejos() {
        let f = frustum();
        assert!(!f.intersects(Vec3::new(-1.0, -1.0, -300.0), Vec3::new(1.0, 1.0, -250.0)));
    }
}
