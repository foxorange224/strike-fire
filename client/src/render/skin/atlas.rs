//! Creación del atlas combinado y generación de geometría a partir de las
//! formas del modelo `.mimodel`.
//!
//! El atlas combina la textura del cuerpo (128×128) con las texturas de caras
//! (24×24 cada una). Cada forma del modelo se convierte en vértices con UVs
//! mapeados al atlas combinado.

use crate::render::skin::model::{Mimodel, Part, Shape};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

/// Vértice del modelo de piel personalizada.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct CustomVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 3],
}

/// Una textura dentro del atlas combinado, con su rectángulo y su ID OpenGL.
#[derive(Debug, Clone)]
pub struct AtlasTexture {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub id: glow::Texture,
}

/// Resultado de crear el atlas: textura OpenGL, dimensiones y mapa de texturas.
pub struct Atlas {
    pub id: glow::Texture,
    pub width: u32,
    pub height: u32,
    pub textures: Vec<AtlasTexture>,
}

/// Sombreado por orientación de cara.
const SHADE_TOP: f32 = 1.0;
const SHADE_BOTTOM: f32 = 0.48;
const SHADE_X: f32 = 0.80;
const SHADE_Z: f32 = 0.90;

/// Crea un atlas combinado: coloca la textura principal en (0,0) y cada
// Crea un atlas combinado: coloca la textura principal en (0,0) y cada
/// Crea un atlas combinado: coloca la textura principal en (0,0) y cada
/// textura de cara después, empaquetadas en una fila.
pub fn create_atlas(
    gl: &glow::Context,
    main_name: &str,
    main_w: u32,
    main_h: u32,
    main_rgba: &[u8],
    faces: &[(String, u32, u32, Vec<u8>)],
) -> Result<Atlas, String> {
    use glow::HasContext;

    // Calcular tamaño del atlas: ancho = max(main_w, suma de caras), alto = main_h
    let mut face_x = main_w as i32;
    let mut max_h = main_h as i32;
    for (_, fw, fh, _) in faces {
        max_h = max_h.max(*fh as i32);
        face_x += *fw as i32 + 2; // margen de 1 px entre texturas
    }
    let width = face_x.max(main_w as i32) as u32;
    let height = max_h as u32;

    // Potencia de dos para OpenGL 2.1 (NPOT funciona, pero POT es más seguro)
    let mut pot_w = 1u32;
    while pot_w < width {
        pot_w *= 2;
    }
    let mut pot_h = 1u32;
    while pot_h < height {
        pot_h *= 2;
    }

    let mut pixels = vec![0u8; (pot_w * pot_h * 4) as usize];

    // Colocar textura principal en (0, 0)
    for y in 0..main_h {
        for x in 0..main_w {
            let src = ((y * main_w + x) * 4) as usize;
            let dst = ((y * pot_w + x) * 4) as usize;
            pixels[dst..dst + 4].copy_from_slice(&main_rgba[src..src + 4]);
        }
    }

    // Recopilar metadatos de las texturas (sin ID de GL todavía).
    let mut texture_meta: Vec<(String, u32, u32, u32, u32)> = Vec::new();
    texture_meta.push((main_name.to_string(), 0, 0, main_w, main_h));

    let mut cx = main_w as i32;
    for (name, fw, fh, _rgba) in faces {
        texture_meta.push((name.clone(), cx as u32, 0, *fw, *fh));
        cx += *fw as i32 + 2;
    }

    // Subir a OpenGL
    let id = unsafe {
        let id = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(id));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            pot_w as i32,
            pot_h as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&pixels)),
        );
        gl.bind_texture(glow::TEXTURE_2D, None);
        id
    };

    // Construir las entradas del atlas con el ID de textura de OpenGL.
    let textures = texture_meta
        .into_iter()
        .map(|(name, x, y, w, h)| AtlasTexture { name, x, y, w, h, id })
        .collect();

    Ok(Atlas {
        id,
        width: pot_w,
        height: pot_h,
        textures,
    })
}

/// Busca una textura del atlas por nombre.
fn find_texture<'a>(atlas: &'a Atlas, name: &str) -> Option<&'a AtlasTexture> {
    atlas.textures.iter().find(|t| t.name == name)
}

/// Convierte coordenadas UV de texeles (0..texture_size) a UV normalizadas
/// del atlas, volteando Y (OpenGL tiene v=0 abajo).
fn uv_to_atlas(
    uv_x: i32,
    uv_y: i32,
    w: i32,
    h: i32,
    tex: &AtlasTexture,
    atlas_w: u32,
    atlas_h: u32,
) -> ([f32; 2], [f32; 2]) {
    let u0 = (tex.x as f32 + uv_x as f32) / atlas_w as f32;
    let u1 = (tex.x as f32 + (uv_x + w) as f32) / atlas_w as f32;
    // Volver Y: OpenGL v=0 abajo, el atlas se pinta de arriba abajo
    let v0 = (tex.y as f32 + (tex.h as i32 - uv_y - h) as f32) / atlas_h as f32;
    let v1 = (tex.y as f32 + (tex.h as i32 - uv_y) as f32) / atlas_h as f32;
    ([u0, v0], [u1, v1])
}

/// Genera todos los vértices del modelo a partir de las formas del .mimodel.
///
/// Los vértices se generan en espacio local (sin matriz de modelo aplicada).
/// Devuelve (vértices, rangos) donde cada rango es (nombre, primero, conteo,
/// matriz_jerárquica, índice_del_rig). La matriz_jerárquica incluye la raíz
/// (180° alrededor de Y) y la acumulación de las partes padre. El
/// índice_del_rig es `Some(0..5)` si la parte se anima con el rig del
/// jugador (cabeza, cuerpo, brazos, piernas), o `None` si se dibuja estática
/// (orejas, cola, etc.).
pub fn generate_geometry(
    model: &Mimodel,
    atlas: &Atlas,
) -> Result<
    (
        Vec<CustomVertex>,
        Vec<(String, usize, usize, Mat4, Option<usize>)>,
    ),
    String,
> {
    let mut vertices: Vec<CustomVertex> = Vec::new();
    let mut ranges: Vec<(String, usize, usize, Mat4, Option<usize>)> = Vec::new();

    // Matriz raíz: 180° alrededor de Y (el modelo mira +Z, el juego -Z)
    let root = Mat4::from_rotation_y(std::f32::consts::PI);

    /// Determina el índice del rig (0-5) para una parte, o None si no se
    /// anima con el rig del jugador.
    ///
    /// Usa el nombre de la parte y su posición X para adivinar a qué parte
    /// del rig pertenece. Es un heurístico: para modelos arbitrarios puede
    /// no acertar, en cuyo caso la parte se dibuja con su matriz jerárquica
    /// pero sin animación de rig.
    fn rig_index_for(part_name: &str, position: [f32; 3]) -> Option<usize> {
        let name = part_name.to_lowercase();
        let x = position[0];

        // Cabeza y elementos de la cara (ojos, orejas, cejas, nariz, boca)
        if name == "head"
            || name.contains("face")
            || name.contains("ear")
            || name.contains("eye")
            || name.contains("eyebrow")
            || name.contains("nose")
            || name.contains("mouth")
        {
            return Some(0); // Head
        }

        // Cuerpo y elementos adjuntos (colo, glúteos)
        if name == "body" || name.contains("torso") || name.contains("butt") || name.contains("tail")
        {
            return Some(1); // Body
        }

        // Brazos: partes que contienen "arm"
        if name.contains("arm") {
            return if x > 0.0 { Some(2) } else { Some(3) }; // RightArm / LeftArm
        }

        // Piernas: partes bajo "Legs" (se llaman "Left"/"Right") o que contienen "leg"
        if name == "legs" || name.contains("leg") || name == "left" || name == "right" {
            return if x > 0.0 { Some(4) } else { Some(5) }; // RightLeg / LeftLeg
        }

        None
    }

    // Recorrer la jerarquía y generar vértices para cada forma.
    // Cada forma se genera en espacio local; la matriz jerárquica se guarda
    // por rango para aplicarse en el dibujo.
    fn walk_part(
        part: &Part,
        parent_matrix: Mat4,
        model: &Mimodel,
        atlas: &Atlas,
        root: Mat4,
        vertices: &mut Vec<CustomVertex>,
        ranges: &mut Vec<(String, usize, usize, Mat4, Option<usize>)>,
    ) -> Result<(), String> {
        // Matriz de esta parte: translate(pos) * rotate(rot) * scale(sca) * parent
        let pos = Vec3::from_array(part.position);
        let rot = Mat4::from_rotation_x(part.rotation[0].to_radians())
            * Mat4::from_rotation_y(part.rotation[1].to_radians())
            * Mat4::from_rotation_z(part.rotation[2].to_radians());
        let sca = Vec3::from_array(part.scale);
        let part_matrix = parent_matrix
            * Mat4::from_translation(pos)
            * rot
            * Mat4::from_scale(sca);

        // Matriz jerárquica completa (incluye raíz 180° Y)
        let hierarchy_matrix = root * part_matrix;

        // Índice del rig para esta parte (según nombre y posición)
        let rig_idx = rig_index_for(&part.name, part.position);

        // Generar vértices de las formas de esta parte (en espacio local).
        let first = vertices.len();
        for shape in &part.shapes {
            push_shape_vertices(shape, model, atlas, vertices)?;
        }
        let count = vertices.len() - first;
        if count > 0 {
            ranges.push((
                part.name.clone(),
                first,
                count,
                hierarchy_matrix,
                rig_idx,
            ));
        }

        // Recorrer subpartes.
        for child in &part.parts {
            walk_part(child, part_matrix, model, atlas, root, vertices, ranges)?;
        }

        Ok(())
    }

    for part in &model.parts {
        walk_part(part, Mat4::IDENTITY, model, atlas, root, &mut vertices, &mut ranges)?;
    }

    Ok((vertices, ranges))
}

/// Genera los vértices de una forma (block o plane) y los añade al vector.
/// Los vértices se generan en espacio local; la matriz de modelo se aplica
/// en el dibujo.
fn push_shape_vertices(
    shape: &Shape,
    model: &Mimodel,
    atlas: &Atlas,
    vertices: &mut Vec<CustomVertex>,
) -> Result<(), String> {
    // Determinar textura de esta forma.
    let tex_name = shape.texture.as_deref().unwrap_or(&model.texture);
    let tex = find_texture(atlas, tex_name).ok_or_else(|| {
        format!(
            "textura '{}' no encontrada en el atlas para la forma {:?}",
            tex_name, shape.uv
        )
    })?;

    // UV base en texeles de la textura original.
    let uv_x = shape.uv[0] as f32;
    let uv_y = shape.uv[1] as f32;

    // Tamaño de la forma en unidades del modelo.
    let size_x = (shape.to[0] - shape.from[0]).abs();
    let size_y = (shape.to[1] - shape.from[1]).abs();
    let size_z = (shape.to[2] - shape.from[2]).abs();

    match shape.r#type.as_str() {
        "block" => {
            push_block_vertices(
                shape.from, shape.to, uv_x, uv_y, size_x, size_y, size_z,
                tex, atlas, vertices,
            )?;
        }
        "plane" => {
            push_plane_vertices(
                shape.from, shape.to, uv_x, uv_y, size_x, size_z,
                vertices,
                shape.hide_front.unwrap_or(false),
                shape.hide_back.unwrap_or(false),
                shape.texture_mirror,
            )?;
        }
        other => {
            return Err(format!("tipo de forma desconocido: {other}"));
        }
    }

    Ok(())
}

/// Genera los vértices de un bloque (6 caras).
/// Los vértices se generan en espacio local de la forma; la matriz de modelo
/// se aplica en el dibujo.
fn push_block_vertices(
    from: [f32; 3],
    to: [f32; 3],
    uv_x: f32,
    uv_y: f32,
    size_x: f32,
    size_y: f32,
    size_z: f32,
    tex: &AtlasTexture,
    atlas: &Atlas,
    vertices: &mut Vec<CustomVertex>,
) -> Result<(), String> {
    let x1 = from[0];
    let y1 = from[1];
    let z1 = from[2];
    let x2 = to[0];
    let y2 = to[1];
    let z2 = to[2];

    // UVs de cada cara en texeles de la textura original.
    // Las UVs de Modelbench: uv es la esquina inferior izquierda,
    // y cada cara usa un rectángulo del tamaño de la cara.
    let face_uvs = [
        // +X (east): uv + (size_y, 0), size_y × size_z
        (uv_x + size_y, uv_y, size_y, size_z),
        // -X (west): uv, size_y × size_z
        (uv_x, uv_y, size_y, size_z),
        // +Y (up): uv - (0, size_y), size_x × size_z
        (uv_x, uv_y - size_y, size_x, size_z),
        // -Y (down): uv + (size_x + size_y, size_y), size_x × size_z (flipped)
        (uv_x + size_x + size_y, uv_y + size_y, size_x, size_z),
        // +Z (south): uv, size_x × size_y
        (uv_x, uv_y, size_x, size_y),
        // -Z (north): uv + (size_x, 0), size_x × size_y
        (uv_x + size_x, uv_y, size_x, size_y),
    ];

    // +X cara
    push_quad(
        vertices,
        [
            Vec3::new(x2, y1, z2),
            Vec3::new(x2, y1, z1),
            Vec3::new(x2, y2, z1),
            Vec3::new(x2, y2, z2),
        ],
        face_uvs[0],
        tex, atlas, SHADE_X,
    )?;
    // -X cara
    push_quad(
        vertices,
        [
            Vec3::new(x1, y1, z1),
            Vec3::new(x1, y1, z2),
            Vec3::new(x1, y2, z2),
            Vec3::new(x1, y2, z1),
        ],
        face_uvs[1],
        tex, atlas, SHADE_X,
    )?;
    // +Y cara
    push_quad(
        vertices,
        [
            Vec3::new(x1, y2, z2),
            Vec3::new(x2, y2, z2),
            Vec3::new(x2, y2, z1),
            Vec3::new(x1, y2, z1),
        ],
        face_uvs[2],
        tex, atlas, SHADE_TOP,
    )?;
    // -Y cara
    push_quad(
        vertices,
        [
            Vec3::new(x1, y1, z1),
            Vec3::new(x2, y1, z1),
            Vec3::new(x2, y1, z2),
            Vec3::new(x1, y1, z2),
        ],
        face_uvs[3],
        tex, atlas, SHADE_BOTTOM,
    )?;
    // +Z cara
    push_quad(
        vertices,
        [
            Vec3::new(x1, y1, z2),
            Vec3::new(x2, y1, z2),
            Vec3::new(x2, y2, z2),
            Vec3::new(x1, y2, z2),
        ],
        face_uvs[4],
        tex, atlas, SHADE_Z,
    )?;
    // -Z cara
    push_quad(
        vertices,
        [
            Vec3::new(x2, y1, z1),
            Vec3::new(x1, y1, z1),
            Vec3::new(x1, y2, z1),
            Vec3::new(x2, y2, z1),
        ],
        face_uvs[5],
        tex, atlas, SHADE_Z,
    )?;

    Ok(())
}

/// Genera los vértices de un plano (2 caras).
/// Los vértices se generan en espacio local de la forma; la matriz de modelo
/// se aplica en el dibujo.
fn push_plane_vertices(
    from: [f32; 3],
    to: [f32; 3],
    uv_x: f32,
    uv_y: f32,
    size_x: f32,
    size_z: f32,
    vertices: &mut Vec<CustomVertex>,
    hide_front: bool,
    hide_back: bool,
    mirror: bool,
) -> Result<(), String> {
    let x1 = from[0];
    let y1 = from[1];
    let z1 = from[2];
    let x2 = to[0];
    let y2 = to[1];
    let z1b = to[2];

    // Para un plano, from y to definen el rectángulo en XZ (Y constante).
    // UVs: tex1 = uv, tex2 = uv + (size_x, 0), tex3 = uv + (size_x, size_z), tex4 = uv + (0, size_z)
    let tex1 = [uv_x, uv_y];
    let tex2 = [uv_x + size_x, uv_y];
    let tex3 = [uv_x + size_x, uv_y + size_z];
    let tex4 = [uv_x, uv_y + size_z];

    let uvs = [tex1, tex2, tex3, tex4];
    let uvs_mirrored = [tex2, tex1, tex4, tex3];

    let uvs_to_use = if mirror { &uvs_mirrored } else { &uvs };

    // Cara delantera (+Y normal)
    if !hide_front {
        push_quad_uvs(
            vertices,
            [
                Vec3::new(x1, y1, z1),
                Vec3::new(x2, y1, z1),
                Vec3::new(x2, y2, z1b),
                Vec3::new(x1, y2, z1b),
            ],
            uvs_to_use,
            1.0,
        );
    }

    // Cara trasera (-Y normal)
    if !hide_back {
        push_quad_uvs(
            vertices,
            [
                Vec3::new(x2, y1, z1b),
                Vec3::new(x1, y1, z1b),
                Vec3::new(x1, y2, z1b),
                Vec3::new(x2, y2, z1b),
            ],
            uvs_to_use,
            1.0,
        );
    }

    Ok(())
}

/// Añade un quad con UVs de una cara del bloque (conversión de UVs de texeles
/// a UVs del atlas).
fn push_quad(
    vertices: &mut Vec<CustomVertex>,
    corners: [Vec3; 4],
    uv_rect: (f32, f32, f32, f32),
    tex: &AtlasTexture,
    atlas: &Atlas,
    shade: f32,
) -> Result<(), String> {
    let (uv0, uv1) = uv_to_atlas(
        uv_rect.0 as i32,
        uv_rect.1 as i32,
        uv_rect.2 as i32,
        uv_rect.3 as i32,
        tex,
        atlas.width,
        atlas.height,
    );
    let uvs = [uv0, [uv1[0], uv0[1]], uv1, [uv0[0], uv1[1]]];
    push_quad_uvs(vertices, corners, &uvs, shade);
    Ok(())
}

/// Añade un quad con UVs ya normalizadas del atlas.
/// Los vértices se guardan en espacio local (sin aplicar matriz de modelo);
/// la transformación se aplica en el dibujo.
fn push_quad_uvs(
    vertices: &mut Vec<CustomVertex>,
    corners: [Vec3; 4],
    uvs: &[[f32; 2]; 4],
    shade: f32,
) {
    let color = [shade, shade, shade];
    // Seis vértices por quad: dos triángulos (0,1,2) y (0,2,3),
    // bobinado antihorario visto desde fuera.
    for &i in &[0usize, 1, 2, 0, 2, 3] {
        vertices.push(CustomVertex {
            pos: corners[i].to_array(),
            uv: uvs[i],
            color,
        });
    }
}

/// Modelo de jugador cargado desde un skin mod (.mimodel).
/// Contiene la geometría generada y los rangos de dibujo, cada uno con su
/// matriz jerárquica e índice del rig.
pub struct CustomModel {
    pub vbo: glow::Buffer,
    pub ranges: Vec<(String, usize, usize, Mat4, Option<usize>)>,
    /// Total de vértices en el VBO.
    pub vertex_count: i32,
}

impl CustomModel {
    /// Crea el modelo custom a partir de un .mimodel y un atlas.
    pub fn new(
        gl: &glow::Context,
        model: &Mimodel,
        atlas: &Atlas,
    ) -> Result<Self, String> {
        use glow::HasContext;

        let (vertices, ranges) = generate_geometry(model, atlas)?;

        let vbo = unsafe { gl.create_buffer()? };
        let vertex_count = vertices.len() as i32;
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STATIC_DRAW,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }

        Ok(Self {
            vbo,
            ranges,
            vertex_count,
        })
    }
}
