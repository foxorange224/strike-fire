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

/// Resultado de `generate_geometry`: vértices, rangos y matriz de normalización.
pub struct GeometryResult {
    pub vertices: Vec<CustomVertex>,
    pub ranges: Vec<(String, usize, usize, Mat4, Option<usize>)>,
    /// Matriz que normaliza el modelo: escala para altura=32 píxeles y
    /// traslación para que los pies queden en y=0. Se aplica después de
    /// `root_matrix(view)` y antes de `hierarchy_matrix` en el dibujo.
    pub normalize: Mat4,
}

/// Genera todos los vértices del modelo a partir de las formas del .mimodel.
///
/// Los vértices se generan en espacio local (sin matriz de modelo aplicada).
/// Devuelve un `GeometryResult` con vértices, rangos y matriz de normalización.
/// Cada rango es (nombre, primero, conteo, matriz_jerárquica, índice_del_rig).
/// La matriz_jerárquica incluye la raíz (180° alrededor de Y) y la acumulación
/// de las partes padre. El índice_del_rig es `Some(0..5)` si la parte se anima
/// con el rig del jugador (cabeza, cuerpo, brazos, piernas), o `None` si se
/// dibuja estática (orejas, cola, etc.).
pub fn generate_geometry(
    model: &Mimodel,
    atlas: &Atlas,
) -> Result<GeometryResult, String> {
    let mut vertices: Vec<CustomVertex> = Vec::new();
    let mut ranges: Vec<(String, usize, usize, Mat4, Option<usize>)> = Vec::new();

    // Matriz raíz: 180° alrededor de Y (el modelo mira +Z, el juego -Z)
    let root = Mat4::from_rotation_y(std::f32::consts::PI);

    /// Determina el índice del rig (0-5) para una parte, o None si no se
    /// anima con el rig del jugador.
    ///
    /// Usa principalmente el nombre de la parte (más fiable que la posición X)
    /// para adivinar a qué parte del rig pertenece.
    fn rig_index_for(part_name: &str) -> Option<usize> {
        let name = part_name.to_lowercase();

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

        // Brazos: partes que contienen "arm" o "arm" en el nombre
        if name.contains("arm") {
            if name.contains("left") {
                return Some(3); // LeftArm
            }
            if name.contains("right") {
                return Some(2); // RightArm
            }
            return None; // Raíz de brazos (ej. "Arms"): sin animación de rig
        }

        // Piernas: partes bajo "Legs" (se llaman "Left"/"Right") o que contienen "leg"
        if name == "legs" {
            return None; // Raíz de piernas: sin animación de rig
        }
        if name.contains("leg") || name == "left" || name == "right" {
            if name.contains("left") {
                return Some(5); // LeftLeg
            }
            if name.contains("right") {
                return Some(4); // RightLeg
            }
        }

        None
    }

    // Estructura para pasar datos entre pase 1 (bounding box) y pase 2 (generar vértices).
    struct PartInfo {
        hierarchy_matrix: Mat4,
        rig_idx: Option<usize>,
        shape_count: usize,
    }

    // Pase 1: recorrer jerarquía, calcular matrices jerárquicas, transformar
    // vértices de formas para obtener el bounding box del modelo completo.
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut part_infos: Vec<PartInfo> = Vec::new();

    fn walk_part_bbox(
        part: &Part,
        parent_matrix: Mat4,
        root: Mat4,
        model: &Mimodel,
        atlas: &Atlas,
        min: &mut Vec3,
        max: &mut Vec3,
        part_infos: &mut Vec<PartInfo>,
    ) -> Result<(), String> {
        let pos = Vec3::from_array(part.position);
        let rot = Mat4::from_rotation_x(part.rotation[0].to_radians())
            * Mat4::from_rotation_y(part.rotation[1].to_radians())
            * Mat4::from_rotation_z(part.rotation[2].to_radians());
        let sca = Vec3::from_array(part.scale);
        let part_matrix = parent_matrix
            * Mat4::from_translation(pos)
            * rot
            * Mat4::from_scale(sca);

        let hierarchy_matrix = root * part_matrix;
        let rig_idx = rig_index_for(&part.name);

        // Calcular bbox de las formas de esta parte transformadas por hierarchy_matrix.
        let mut part_first = None;
        let mut part_vertex_count = 0;
        for shape in &part.shapes {
            // Generar vértices temporales en espacio local para calcular bbox.
            let mut temp_verts: Vec<CustomVertex> = Vec::new();
            push_shape_vertices(shape, model, atlas, &mut temp_verts)?;

            for v in &temp_verts {
                let pos = hierarchy_matrix.transform_point3(Vec3::from_array(v.pos));
                *min = min.min(pos);
                *max = max.max(pos);
            }

            if part_first.is_none() {
                part_first = Some(temp_verts.len());
            }
            part_vertex_count += temp_verts.len();
        }

        part_infos.push(PartInfo {
            hierarchy_matrix,
            rig_idx,
            shape_count: part_vertex_count,
        });

        // Recorrer subpartes.
        for child in &part.parts {
            walk_part_bbox(child, part_matrix, root, model, atlas, min, max, part_infos)?;
        }

        Ok(())
    }

    for part in &model.parts {
        walk_part_bbox(part, Mat4::IDENTITY, root, model, atlas, &mut min, &mut max, &mut part_infos)?;
    }

    // Si no hay vértices, no hay nada que normalizar.
    if min.x == f32::INFINITY {
        return Ok(GeometryResult {
            vertices,
            ranges,
            normalize: Mat4::IDENTITY,
        });
    }

    // Calcular matriz de normalización: altura=32 píxeles, pies en y=0.
    let height = max.y - min.y;
    let scale = if height > 0.0 { 32.0 / height } else { 1.0 };
    // Trasladar para que min.y quede en 0, luego escalar.
    let normalize = Mat4::from_translation(Vec3::new(0.0, -min.y, 0.0)) * Mat4::from_scale(Vec3::splat(scale));

    // Pase 2: generar vértices con normalización aplicada.
    // Los vértices se transforman por normalize * hierarchy_matrix en el dibujo.
    let mut info_idx = 0;
    fn walk_part_gen(
        part: &Part,
        parent_matrix: Mat4,
        root: Mat4,
        model: &Mimodel,
        atlas: &Atlas,
        normalize: Mat4,
        vertices: &mut Vec<CustomVertex>,
        ranges: &mut Vec<(String, usize, usize, Mat4, Option<usize>)>,
        part_infos: &[PartInfo],
        info_idx: &mut usize,
    ) -> Result<(), String> {
        let pos = Vec3::from_array(part.position);
        let rot = Mat4::from_rotation_x(part.rotation[0].to_radians())
            * Mat4::from_rotation_y(part.rotation[1].to_radians())
            * Mat4::from_rotation_z(part.rotation[2].to_radians());
        let sca = Vec3::from_array(part.scale);
        let part_matrix = parent_matrix
            * Mat4::from_translation(pos)
            * rot
            * Mat4::from_scale(sca);

        let hierarchy_matrix = root * part_matrix;
        let info = &part_infos[*info_idx];
        *info_idx += 1;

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
                info.rig_idx,
            ));
        }

        // Recorrer subpartes.
        for child in &part.parts {
            walk_part_gen(child, part_matrix, root, model, atlas, normalize, vertices, ranges, part_infos, info_idx)?;
        }

        Ok(())
    }

    let mut info_idx = 0;
    for part in &model.parts {
        walk_part_gen(
            part, Mat4::IDENTITY, root, model, atlas, normalize,
            &mut vertices, &mut ranges, &part_infos, &mut info_idx,
        )?;
    }

    Ok(GeometryResult {
        vertices,
        ranges,
        normalize,
    })
}

/// Aplica la transformación de una forma (posición, rotación, escala) a dos
/// puntos (from y to) y devuelve los puntos transformados.
fn transform_shape_points(
    from: [f32; 3],
    to: [f32; 3],
    shape: &Shape,
) -> ([f32; 3], [f32; 3]) {
    let pos = Vec3::from_array(shape.position);
    let rot = Mat4::from_rotation_x(shape.rotation[0].to_radians())
        * Mat4::from_rotation_y(shape.rotation[1].to_radians())
        * Mat4::from_rotation_z(shape.rotation[2].to_radians());
    let sca = Vec3::from_array(shape.scale);
    let shape_matrix = Mat4::from_translation(pos) * rot * Mat4::from_scale(sca);

    let from_t = shape_matrix.transform_point3(Vec3::from_array(from));
    let to_t = shape_matrix.transform_point3(Vec3::from_array(to));

    (from_t.to_array(), to_t.to_array())
}

/// Genera los vértices de una forma (block o plane) y los añade al vector.
/// Los vértices se generan en espacio local de la forma (incluyendo su
/// posición, rotación y escala); la matriz jerárquica de la parte se aplica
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

    // Aplicar transformación de la forma (posición, rotación, escala) a from/to.
    let (from_t, to_t) = transform_shape_points(shape.from, shape.to, shape);

    // Tamaño de la forma transformada en unidades del modelo.
    let size_x = (to_t[0] - from_t[0]).abs();
    let size_y = (to_t[1] - from_t[1]).abs();
    let size_z = (to_t[2] - from_t[2]).abs();

    match shape.r#type.as_str() {
        "block" => {
            push_block_vertices(
                from_t, to_t, uv_x, uv_y, size_x, size_y, size_z,
                tex, atlas, vertices,
            )?;
        }
        "plane" => {
            push_plane_vertices(
                from_t, to_t, uv_x, uv_y, size_x, size_z,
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
/// Contiene la geometría generada, los rangos de dibujo y la matriz de
/// normalización.
pub struct CustomModel {
    pub vbo: glow::Buffer,
    pub ranges: Vec<(String, usize, usize, Mat4, Option<usize>)>,
    /// Matriz de normalización (altura=32, pies en y=0).
    pub normalize: Mat4,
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

        let geom = generate_geometry(model, atlas)?;

        let vbo = unsafe { gl.create_buffer()? };
        let vertex_count = geom.vertices.len() as i32;
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&geom.vertices),
                glow::STATIC_DRAW,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }

        Ok(Self {
            vbo,
            ranges: geom.ranges,
            normalize: geom.normalize,
            vertex_count,
        })
    }
}
