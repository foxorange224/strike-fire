//! Creación del atlas combinado y generación de geometría a partir de las
//! formas del modelo `.mimodel`.
//!
//! El atlas combina la textura del cuerpo con las texturas de caras (ojos,
//! boca, nariz, cejas). Cada forma del modelo se convierte en vértices con UVs
//! mapeadas al atlas combinado.
//!
//! La geometría sigue las convenciones de Modelbench:
//! - Las coordenadas del `.mimodel` tienen Y hacia arriba y Z hacia delante.
//! - Las UVs son texeles con origen en la esquina superior izquierda.
//! - Un bloque usa el layout de caja de Modelbench (las seis caras ocupan un
//!   rectángulo del atlas).
//! - Un plano es un rectángulo vertical en XY a Z constante.
//! - `position`, `rotation` y `scale` de una forma se aplican a **todos** los
//!   vértices, no solo a las esquinas `from`/`to`.

use crate::render::skin::model::{Mimodel, Part, Shape};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::collections::HashMap;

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
#[allow(dead_code)]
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
    /// Ruta declarada en el manifiesto → clave lógica del atlas.
    pub paths: HashMap<String, String>,
}

/// Sombreado por orientación de cara.
const SHADE_TOP: f32 = 1.0;
const SHADE_BOTTOM: f32 = 0.48;
const SHADE_X: f32 = 0.80;
const SHADE_Z: f32 = 0.90;

/// Sombreado de una cara según su normal **real** después de rotar la forma.
///
/// El brillo se hornea por cara local (arriba/abajo/laterales), pero una forma
/// rotada lleva su cara inferior a otra dirección: las nalgas del boykisser
/// van a 46,6°, así que su tapa inferior mira hacia detrás y es lo primero que
/// ve la cámara trasera en la cintura. Sombreada como «abajo» (0,48) parecía
/// una banda negra que partía el cuerpo en dos; sombreada por su orientación
/// real luce el brillo de cara trasera y se funde con el torso. En formas sin
/// rotación la normal es el eje de la cara y el resultado es idéntico.
fn shade_oriented(normal: Vec3) -> f32 {
    // Con ~45° de inclinación las componentes empatan y el redondeo de
    // `sin`/`cos` decidiría distinto entre x86 y ARM: con la tolerancia el
    // empate lo gana el eje horizontal, que es como se sombreaban antes las
    // caras frontales de una rampa.
    const EPS: f32 = 1e-3;
    let (ax, ay, az) = (normal.x.abs(), normal.y.abs(), normal.z.abs());
    if ay > ax + EPS && ay > az + EPS {
        if normal.y >= 0.0 {
            SHADE_TOP
        } else {
            SHADE_BOTTOM
        }
    } else if ax >= az + EPS {
        SHADE_X
    } else {
        SHADE_Z
    }
}

/// Articulación del rig del jugador a la que se puede anclar una parte del
/// modelo custom.
/// Articulaciones del rig de las pieles custom. Son las mismas seis que usa
/// el modelo procedural y **no incluyen cuello**: la cabeza se une al torso
/// directamente, como en Minecraft. Las futuras pieles PNG de Minecraft
/// reutilizarán estas articulaciones sin añadir geometría de cuello.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigJoint {
    Body,
    Head,
    RightArm,
    LeftArm,
    RightLeg,
    LeftLeg,
}

impl RigJoint {
    pub fn index(self) -> usize {
        match self {
            RigJoint::Body => 0,
            RigJoint::Head => 1,
            RigJoint::RightArm => 2,
            RigJoint::LeftArm => 3,
            RigJoint::RightLeg => 4,
            RigJoint::LeftLeg => 5,
        }
    }
}

/// Variante de un rango según el estado de parpadeo. Los rangos que no son
/// ojos se dibujan siempre; los de ojos alternan entre abierto y cerrado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlinkFrame {
    Always,
    Open,
    Closed,
}

/// Rango de vértices de una parte del modelo, con su matriz jerárquica y la
/// cadena de articulaciones que la animan.
pub struct CustomRange {
    pub first: usize,
    pub count: usize,
    /// Matriz que lleva de espacio local de la parte a espacio del modelo
    /// (incluye la rotación raíz de 180°).
    pub hierarchy: Mat4,
    /// Articulaciones desde la raíz hasta la más cercana a esta parte.
    pub rig: Vec<RigJoint>,
    /// Variante de textura de ojos que representa este rango.
    pub blink: BlinkFrame,
}

/// Información del brazo derecho para el viewmodel en primera persona.
pub struct HandModel {
    pub first: usize,
    pub count: usize,
    pub hierarchy: Mat4,
    /// Centro de la base de la pata, en espacio normalizado del modelo.
    pub paw: Vec3,
    /// Anchura y profundidad medias del brazo, en espacio normalizado. El
    /// viewmodel las usa para igualar la sección de la mano predeterminada.
    pub width: f32,
    pub depth: f32,
}

/// Resultado de `generate_geometry`.
pub struct GeometryResult {
    pub vertices: Vec<CustomVertex>,
    pub ranges: Vec<CustomRange>,
    /// Matriz que normaliza el modelo: escala para altura=32 píxeles y
    /// traslación para que los pies queden en y=0.
    pub normalize: Mat4,
    /// Pivotes de las articulaciones, en espacio normalizado.
    pub pivots: [Vec3; 6],
    /// Caja envolvente de la geometría de cada articulación, en espacio
    /// normalizado. El ragdoll las usa para anclar cada pieza por su costura.
    pub bounds: [JointBounds; 6],
    /// Brazo derecho listo para el viewmodel (si existe).
    pub hand: Option<HandModel>,
}

/// Caja envolvente de una articulación, en espacio normalizado (0..32).
#[derive(Clone, Copy, Debug)]
pub struct JointBounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl JointBounds {
    /// Caja vacía: se rellena con la geometría de la articulación.
    fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    /// ¿Se quedó sin geometría?
    fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }

    /// Centro lateral (X/Z) de la caja; Y queda a cero.
    pub(crate) fn lateral_center(&self) -> Vec3 {
        Vec3::new(
            (self.min.x + self.max.x) * 0.5,
            0.0,
            (self.min.z + self.max.z) * 0.5,
        )
    }
}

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

    // Calcular tamaño del atlas: ancho = textura principal + caras.
    let mut face_x = main_w as i32;
    let mut max_h = main_h as i32;
    for (_, fw, fh, _) in faces {
        max_h = max_h.max(*fh as i32);
        face_x += *fw as i32 + 2; // margen de 2 px entre texturas
    }
    let width = face_x.max(main_w as i32) as u32;
    let height = max_h as u32;

    // Potencia de dos para OpenGL 2.1 (NPOT funciona, pero POT es más seguro).
    let mut pot_w = 1u32;
    while pot_w < width {
        pot_w *= 2;
    }
    let mut pot_h = 1u32;
    while pot_h < height {
        pot_h *= 2;
    }

    let mut pixels = vec![0u8; (pot_w * pot_h * 4) as usize];

    // Colocar textura principal en (0, 0), conservando la orientación de la
    // imagen: la fila 0 de los datos es la fila superior del PNG.
    for y in 0..main_h {
        for x in 0..main_w {
            let src = ((y * main_w + x) * 4) as usize;
            let dst = ((y * pot_w + x) * 4) as usize;
            pixels[dst..dst + 4].copy_from_slice(&main_rgba[src..src + 4]);
        }
    }

    // Copiar cada textura de cara.
    let mut texture_meta: Vec<(String, u32, u32, u32, u32)> = Vec::new();
    texture_meta.push((main_name.to_string(), 0, 0, main_w, main_h));

    let mut cx = main_w;
    for (name, fw, fh, rgba) in faces {
        for y in 0..*fh {
            for x in 0..*fw {
                let src = ((y * *fw + x) * 4) as usize;
                let dst = (((y) * pot_w + cx + x) * 4) as usize;
                pixels[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
            }
        }
        texture_meta.push((name.clone(), cx, 0, *fw, *fh));
        cx += *fw + 2;
    }

    // Subir a OpenGL.
    let id = unsafe {
        let id = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(id));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_S,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_WRAP_T,
            glow::CLAMP_TO_EDGE as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::NEAREST as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::NEAREST as i32,
        );
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            // GLES 2.0 no admite un internalformat con tamaño; `RGBA` ya
            // implica 8 bits por canal.
            glow::RGBA as i32,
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

    let textures = texture_meta
        .into_iter()
        .map(|(name, x, y, w, h)| AtlasTexture {
            name,
            x,
            y,
            w,
            h,
            id,
        })
        .collect();

    Ok(Atlas {
        id,
        width: pot_w,
        height: pot_h,
        textures,
        paths: HashMap::new(),
    })
}

/// Busca una textura del atlas por nombre.
fn find_texture<'a>(atlas: &'a Atlas, name: &str) -> Option<&'a AtlasTexture> {
    atlas.textures.iter().find(|t| t.name == name)
}

/// Traduce una referencia del `.mimodel` (normalmente un archivo, como
/// `cuerpo.png`) a la clave lógica registrada en el manifiesto.
fn texture_key<'a>(atlas: &'a Atlas, reference: &'a str) -> &'a str {
    atlas
        .paths
        .get(reference)
        .map(String::as_str)
        .unwrap_or(reference)
}

/// Textura de respaldo: `body`, o la primera del atlas si un mod antiguo no
/// declara esa clave.
fn body_texture(atlas: &Atlas) -> &AtlasTexture {
    find_texture(atlas, "body").unwrap_or_else(|| {
        // `create_atlas` siempre registra la textura principal.
        &atlas.textures[0]
    })
}

/// Busca la variante cerrada de los ojos registrada por el manifiesto. El
/// renderer no adivina nombres de archivo: la clave lógica es `eyes_closed`.
fn closed_eye_texture(atlas: &Atlas) -> Option<&AtlasTexture> {
    find_texture(atlas, "eyes_closed")
}

/// Textura efectiva de una forma: la de la forma, si no la de la parte,
/// si no la del modelo. Las referencias del `.mimodel` se traducen a la
/// clave lógica del manifiesto; si la clave no está en el atlas se usa
/// `body` para que un mod incompleto no rompa la carga.
fn resolve_texture<'a>(
    shape: &Shape,
    part_texture: &str,
    model: &Mimodel,
    atlas: &'a Atlas,
) -> &'a AtlasTexture {
    if let Some(reference) = &shape.texture
        && let Some(tex) = find_texture(atlas, texture_key(atlas, reference))
    {
        return tex;
    }
    if let Some(tex) = find_texture(atlas, texture_key(atlas, part_texture)) {
        return tex;
    }
    if let Some(tex) = find_texture(atlas, texture_key(atlas, &model.texture)) {
        return tex;
    }
    body_texture(atlas)
}

/// Calcula el eje principal de un conjunto de puntos (iteración de potencia)
/// y devuelve el centro del extremo más cercano a la base de la pata.
fn hand_paw(points: &[Vec3], paw_hint: Vec3) -> Vec3 {
    let center = points.iter().copied().sum::<Vec3>() / points.len() as f32;
    let mut axis = Vec3::new(1.0, 0.3, 0.2).normalize();
    for _ in 0..32 {
        let mut next = Vec3::ZERO;
        for p in points {
            let d = *p - center;
            next += d * d.dot(axis);
        }
        let len = next.length();
        if len < 1e-6 {
            break;
        }
        axis = next / len;
    }

    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for p in points {
        let t = p.dot(axis);
        lo = lo.min(t);
        hi = hi.max(t);
    }
    let margin = ((hi - lo) * 0.15).max(1e-4);
    let mut lo_sum = Vec3::ZERO;
    let mut hi_sum = Vec3::ZERO;
    let mut lo_count = 0usize;
    let mut hi_count = 0usize;
    for p in points {
        let t = p.dot(axis);
        if t <= lo + margin {
            lo_sum += *p;
            lo_count += 1;
        }
        if t >= hi - margin {
            hi_sum += *p;
            hi_count += 1;
        }
    }
    let lo_center = lo_sum / lo_count.max(1) as f32;
    let hi_center = hi_sum / hi_count.max(1) as f32;
    if lo_center.distance_squared(paw_hint) <= hi_center.distance_squared(paw_hint) {
        lo_center
    } else {
        hi_center
    }
}

/// Añade un rango si la parte ha generado vértices. Se usa para separar la
/// geometría normal de las variantes de ojos abiertos/cerrados.
fn push_custom_range(
    ranges: &mut Vec<CustomRange>,
    vertex_count: usize,
    first: usize,
    hierarchy: Mat4,
    rig: &[RigJoint],
    blink: BlinkFrame,
) {
    let count = vertex_count.saturating_sub(first);
    if count > 0 {
        ranges.push(CustomRange {
            first,
            count,
            hierarchy,
            rig: rig.to_vec(),
            blink,
        });
    }
}

/// Genera todos los vértices del modelo a partir de las formas del `.mimodel`.
pub fn generate_geometry(model: &Mimodel, atlas: &Atlas) -> Result<GeometryResult, String> {
    let mut vertices: Vec<CustomVertex> = Vec::new();
    let mut ranges: Vec<CustomRange> = Vec::new();
    let mut pivots = [Vec3::ZERO; 6];
    let mut hand: Option<HandModel> = None;

    // El modelo de Modelbench mira hacia +Z; el juego hacia -Z.
    let root = Mat4::from_rotation_y(std::f32::consts::PI);

    struct PartInfo {
        hierarchy: Mat4,
        rig: Vec<RigJoint>,
        introduces: Option<RigJoint>,
    }

    fn part_matrix(part: &Part) -> Mat4 {
        let rot = Mat4::from_rotation_x(part.rotation[0].to_radians())
            * Mat4::from_rotation_y(part.rotation[1].to_radians())
            * Mat4::from_rotation_z(part.rotation[2].to_radians());
        Mat4::from_translation(Vec3::from_array(part.position))
            * rot
            * Mat4::from_scale(Vec3::from_array(part.scale))
    }

    /// Decide qué articulación introduce esta parte, si alguna.
    fn classify_joint(
        part: &Part,
        limb_root: Option<&str>,
        origin_x: f32,
        rig: &[RigJoint],
    ) -> Option<RigJoint> {
        let name = part.name.to_ascii_lowercase();
        if name == "body" {
            return Some(RigJoint::Body);
        }
        if name == "head" {
            return Some(RigJoint::Head);
        }
        if let Some(root_name) = limb_root {
            // Solo las extremidades introducen articulación. Otras hijas de
            // Arms/Legs (por ejemplo "Butt") siguen a la raíz sin hueso.
            let non_limb = [
                "butt", "tail", "torso", "body", "head", "chest", "skirt", "hip", "pelvis",
            ]
            .iter()
            .any(|word| name.contains(word));
            let is_limb = !non_limb;
            if is_limb
                && !rig
                    .iter()
                    .any(|j| matches!(j, RigJoint::RightArm | RigJoint::LeftArm))
                && !rig
                    .iter()
                    .any(|j| matches!(j, RigJoint::RightLeg | RigJoint::LeftLeg))
            {
                // Con el modelo mirando a +Z, su derecha es -X. La raíz de
                // 180° invierte X, así que -X local acaba en +X de cámara.
                let left = origin_x >= 0.0;
                return Some(match (root_name.eq_ignore_ascii_case("arms"), left) {
                    (true, true) => RigJoint::LeftArm,
                    (true, false) => RigJoint::RightArm,
                    (false, true) => RigJoint::LeftLeg,
                    (false, false) => RigJoint::RightLeg,
                });
            }
        }
        None
    }

    // Pase 1: recorrer la jerarquía, calcular matrices y el bounding box.
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut part_infos: Vec<PartInfo> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn walk_bbox(
        part: &Part,
        parent_matrix: Mat4,
        parent_limb: Option<String>,
        parent_texture: &str,
        parent_rig: &[RigJoint],
        root: Mat4,
        model: &Mimodel,
        atlas: &Atlas,
        min: &mut Vec3,
        max: &mut Vec3,
        part_infos: &mut Vec<PartInfo>,
    ) -> Result<(), String> {
        let matrix = part_matrix(part);
        let origin = (parent_matrix * Mat4::from_translation(Vec3::from_array(part.position)))
            .transform_point3(Vec3::ZERO);
        let rig = parent_rig.to_vec();
        let introduces = classify_joint(part, parent_limb.as_deref(), origin.x, &rig);
        let mut rig = rig;
        if let Some(joint) = introduces {
            rig.push(joint);
        }

        let part_texture = part.texture.as_deref().unwrap_or(parent_texture);
        let hierarchy = root * parent_matrix * matrix;
        let mut temp = Vec::new();
        for shape in &part.shapes {
            let tex = resolve_texture(shape, part_texture, model, atlas);
            push_shape_vertices(shape, tex, atlas, &mut temp)?;
            for v in &temp {
                let p = hierarchy.transform_point3(Vec3::from_array(v.pos));
                *min = min.min(p);
                *max = max.max(p);
            }
            temp.clear();
        }

        // Las partes hijas heredan la pertenencia a Arms/Legs.
        let limb =
            if part.name.eq_ignore_ascii_case("arms") || part.name.eq_ignore_ascii_case("legs") {
                Some(part.name.clone())
            } else {
                parent_limb
            };

        part_infos.push(PartInfo {
            hierarchy,
            rig: rig.clone(),
            introduces,
        });

        for child in &part.parts {
            walk_bbox(
                child,
                parent_matrix * matrix,
                limb.clone(),
                part_texture,
                &rig,
                root,
                model,
                atlas,
                min,
                max,
                part_infos,
            )?;
        }
        Ok(())
    }

    for part in &model.parts {
        walk_bbox(
            part,
            Mat4::IDENTITY,
            None,
            &model.texture,
            &[],
            root,
            model,
            atlas,
            &mut min,
            &mut max,
            &mut part_infos,
        )?;
    }

    if min.x == f32::INFINITY {
        return Ok(GeometryResult {
            vertices,
            ranges,
            normalize: Mat4::IDENTITY,
            bounds: bounds_from_pivots(&pivots),
            pivots,
            hand: None,
        });
    }

    // Normalizar: altura = 32 px y pies en y = 0.
    let height = max.y - min.y;
    let scale = if height > 0.0 { 32.0 / height } else { 1.0 };
    let normalize =
        Mat4::from_scale(Vec3::splat(scale)) * Mat4::from_translation(Vec3::new(0.0, -min.y, 0.0));

    // Pase 2: generar vértices y rangos.

    #[allow(clippy::too_many_arguments)]
    fn walk_gen(
        part: &Part,
        parent_matrix: Mat4,
        parent_limb: Option<String>,
        parent_texture: &str,
        model: &Mimodel,
        atlas: &Atlas,
        normalize: Mat4,
        vertices: &mut Vec<CustomVertex>,
        ranges: &mut Vec<CustomRange>,
        pivots: &mut [Vec3; 6],
        hand: &mut Option<HandModel>,
        part_infos: &[PartInfo],
        info_idx: &mut usize,
    ) -> Result<(), String> {
        let matrix = part_matrix(part);
        let info = &part_infos[*info_idx];
        *info_idx += 1;

        if let Some(joint) = info.introduces {
            let pivot = normalize.transform_point3(info.hierarchy.transform_point3(Vec3::ZERO));
            pivots[joint.index()] = pivot;
        }

        let part_texture = part.texture.as_deref().unwrap_or(parent_texture);
        let part_first = vertices.len();
        // Los ojos con variante cerrada se emiten dos veces: un rango con la
        // textura abierta y otro con la cerrada. El renderer dibuja uno u otro
        // según `mod_pose.blink`, sin tocar la geometría.
        let mut range_first = vertices.len();
        let mut range_blink = BlinkFrame::Always;
        let mut range_active = false;
        for shape in &part.shapes {
            let tex = resolve_texture(shape, part_texture, model, atlas);
            if tex.name == "eyes"
                && let Some(closed) = closed_eye_texture(atlas)
            {
                if range_active {
                    push_custom_range(
                        ranges,
                        vertices.len(),
                        range_first,
                        info.hierarchy,
                        &info.rig,
                        range_blink,
                    );
                    range_active = false;
                }
                let open_first = vertices.len();
                push_shape_vertices(shape, tex, atlas, vertices)?;
                push_custom_range(
                    ranges,
                    vertices.len(),
                    open_first,
                    info.hierarchy,
                    &info.rig,
                    BlinkFrame::Open,
                );
                let closed_first = vertices.len();
                push_shape_vertices(shape, closed, atlas, vertices)?;
                push_custom_range(
                    ranges,
                    vertices.len(),
                    closed_first,
                    info.hierarchy,
                    &info.rig,
                    BlinkFrame::Closed,
                );
                range_first = vertices.len();
            } else {
                if range_active && range_blink != BlinkFrame::Always {
                    push_custom_range(
                        ranges,
                        vertices.len(),
                        range_first,
                        info.hierarchy,
                        &info.rig,
                        range_blink,
                    );
                    range_active = false;
                }
                if !range_active {
                    range_first = vertices.len();
                    range_blink = BlinkFrame::Always;
                    range_active = true;
                }
                push_shape_vertices(shape, tex, atlas, vertices)?;
            }
        }
        if range_active {
            push_custom_range(
                ranges,
                vertices.len(),
                range_first,
                info.hierarchy,
                &info.rig,
                range_blink,
            );
        }
        let part_count = vertices.len() - part_first;

        if part_count > 0 && info.introduces == Some(RigJoint::RightArm) {
            let mut mn = Vec3::splat(f32::INFINITY);
            let mut mx = Vec3::splat(f32::NEG_INFINITY);
            let m = normalize * info.hierarchy;
            let mut points = Vec::with_capacity(part_count);
            for v in &vertices[part_first..part_first + part_count] {
                let p = m.transform_point3(Vec3::from_array(v.pos));
                mn = mn.min(p);
                mx = mx.max(p);
                points.push(p);
            }
            let paw_hint = Vec3::new((mn.x + mx.x) * 0.5, mn.y, (mn.z + mx.z) * 0.5);
            let paw = hand_paw(&points, paw_hint);
            let shoulder = m.transform_point3(Vec3::ZERO);
            let axis = (paw - shoulder).normalize_or_zero();
            let mut z_src = Vec3::NEG_Z - axis * axis.dot(Vec3::NEG_Z);
            z_src = z_src.normalize_or_zero();
            if z_src.length_squared() < 0.5 {
                z_src = Vec3::Z;
            }
            let x_src = axis.cross(z_src).normalize_or_zero();
            let x_src = if x_src.length_squared() < 0.5 {
                Vec3::X
            } else {
                x_src
            };
            let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in &points {
                let delta = *p - paw;
                let x = delta.dot(x_src);
                let z = delta.dot(z_src);
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_z = min_z.min(z);
                max_z = max_z.max(z);
            }
            *hand = Some(HandModel {
                first: part_first,
                count: part_count,
                hierarchy: info.hierarchy,
                paw,
                width: (max_x - min_x).max(1e-4),
                depth: (max_z - min_z).max(1e-4),
            });
        }

        let limb =
            if part.name.eq_ignore_ascii_case("arms") || part.name.eq_ignore_ascii_case("legs") {
                Some(part.name.clone())
            } else {
                parent_limb
            };

        for child in &part.parts {
            walk_gen(
                child,
                parent_matrix * matrix,
                limb.clone(),
                part_texture,
                model,
                atlas,
                normalize,
                vertices,
                ranges,
                pivots,
                hand,
                part_infos,
                info_idx,
            )?;
        }
        Ok(())
    }

    let mut info_idx = 0;
    for part in &model.parts {
        walk_gen(
            part,
            Mat4::IDENTITY,
            None,
            &model.texture,
            model,
            atlas,
            normalize,
            &mut vertices,
            &mut ranges,
            &mut pivots,
            &mut hand,
            &part_infos,
            &mut info_idx,
        )?;
    }

    let bounds = joint_bounds(&ranges, &vertices, normalize, &pivots);

    Ok(GeometryResult {
        vertices,
        ranges,
        normalize,
        pivots,
        bounds,
        hand,
    })
}

/// Caja envolvente de cada articulación a partir de los rangos generados.
///
/// El ragdoll ancla cada pieza por su costura (véase `ragdoll_anchor` en el
/// renderer), así que necesita saber dónde empieza y acaba la geometría de
/// cada hueso en espacio normalizado. Una articulación sin geometría queda
/// degenerada en su pivote.
fn joint_bounds(
    ranges: &[CustomRange],
    vertices: &[CustomVertex],
    normalize: Mat4,
    pivots: &[Vec3; 6],
) -> [JointBounds; 6] {
    let mut bounds = [JointBounds::empty(); 6];
    for range in ranges {
        // Mismo criterio que el renderer al dibujar el ragdoll.
        let joint = range.rig.last().copied().unwrap_or(RigJoint::Body);
        let m = normalize * range.hierarchy;
        let bound = &mut bounds[joint.index()];
        for vertex in &vertices[range.first..range.first + range.count] {
            let p = m.transform_point3(Vec3::from_array(vertex.pos));
            bound.min = bound.min.min(p);
            bound.max = bound.max.max(p);
        }
    }
    for (index, bound) in bounds.iter_mut().enumerate() {
        if bound.is_empty() {
            bound.min = pivots[index];
            bound.max = pivots[index];
        }
    }
    bounds
}

/// Cajas degeneradas en los pivotes (modelo sin geometría).
fn bounds_from_pivots(pivots: &[Vec3; 6]) -> [JointBounds; 6] {
    std::array::from_fn(|index| JointBounds {
        min: pivots[index],
        max: pivots[index],
    })
}

/// Transformación local de una forma: `T(pos) * R(rot) * S(scale)`.
fn shape_matrix(shape: &Shape) -> Mat4 {
    let rot = Mat4::from_rotation_x(shape.rotation[0].to_radians())
        * Mat4::from_rotation_y(shape.rotation[1].to_radians())
        * Mat4::from_rotation_z(shape.rotation[2].to_radians());
    Mat4::from_translation(Vec3::from_array(shape.position))
        * rot
        * Mat4::from_scale(Vec3::from_array(shape.scale))
}

/// Genera los vértices de una forma (block o plane).
fn push_shape_vertices(
    shape: &Shape,
    tex: &AtlasTexture,
    atlas: &Atlas,
    vertices: &mut Vec<CustomVertex>,
) -> Result<(), String> {
    // Las UVs se calculan con el tamaño sin transformar, igual que Modelbench
    // (`to_noscale - from_noscale`).
    let u = shape.uv[0] as f32;
    let v = shape.uv[1] as f32;

    match shape.r#type.as_str() {
        "block" => {
            push_block_vertices(shape, u, v, tex, atlas, vertices);
            Ok(())
        }
        "plane" => {
            push_plane_vertices(shape, u, v, tex, atlas, vertices);
            Ok(())
        }
        other => Err(format!("tipo de forma desconocido: {other}")),
    }
}

/// Esquinas, UVs y sombra de una cara de bloque.
type BlockFace = ([usize; 4], [(f32, f32); 4], f32);

/// Genera las seis caras de un bloque con el layout UV de Modelbench.
fn push_block_vertices(
    shape: &Shape,
    u: f32,
    v: f32,
    tex: &AtlasTexture,
    atlas: &Atlas,
    vertices: &mut Vec<CustomVertex>,
) {
    let from = shape.from;
    let to = shape.to;
    let dx = (to[0] - from[0]).abs();
    let dy = (to[1] - from[1]).abs();
    let dz = (to[2] - from[2]).abs();

    let local = [
        Vec3::new(from[0], from[1], from[2]), // 0: -X -Y -Z
        Vec3::new(to[0], from[1], from[2]),   // 1: +X -Y -Z
        Vec3::new(to[0], from[1], to[2]),     // 2: +X -Y +Z
        Vec3::new(from[0], from[1], to[2]),   // 3: -X -Y +Z
        Vec3::new(from[0], to[1], from[2]),   // 4: -X +Y -Z
        Vec3::new(to[0], to[1], from[2]),     // 5: +X +Y -Z
        Vec3::new(to[0], to[1], to[2]),       // 6: +X +Y +Z
        Vec3::new(from[0], to[1], to[2]),     // 7: -X +Y +Z
    ];

    let m = shape_matrix(shape);
    let p: Vec<Vec3> = local.iter().map(|&p| m.transform_point3(p)).collect();

    // Cada cara: esquinas en orden antihorario vistas desde fuera y UVs en
    // texeles de la textura original (origen superior izquierdo).
    let faces: [BlockFace; 6] = [
        // +X (east): ancho = profundidad, alto = altura.
        (
            [2, 1, 5, 6],
            [
                (u + dx, v + dy),
                (u + dx + dz, v + dy),
                (u + dx + dz, v),
                (u + dx, v),
            ],
            SHADE_X,
        ),
        // -X (west).
        (
            [0, 3, 7, 4],
            [(u - dz, v + dy), (u, v + dy), (u, v), (u - dz, v)],
            SHADE_X,
        ),
        // +Y (arriba): la arista -Z queda arriba en la textura.
        (
            [7, 6, 5, 4],
            [(u, v), (u + dx, v), (u + dx, v - dz), (u, v - dz)],
            SHADE_TOP,
        ),
        // -Y (abajo), volteada verticalmente en el atlas.
        (
            [0, 1, 2, 3],
            [
                (u + dx, v - dz),
                (u + 2.0 * dx, v - dz),
                (u + 2.0 * dx, v),
                (u + dx, v),
            ],
            SHADE_BOTTOM,
        ),
        // +Z (delante).
        (
            [3, 2, 6, 7],
            [(u, v + dy), (u + dx, v + dy), (u + dx, v), (u, v)],
            SHADE_Z,
        ),
        // -Z (detrás).
        (
            [1, 0, 4, 5],
            [
                (u + dx + dz, v + dy),
                (u + 2.0 * dx + dz, v + dy),
                (u + 2.0 * dx + dz, v),
                (u + dx + dz, v),
            ],
            SHADE_Z,
        ),
    ];

    let mut face_uvs: Vec<[(f32, f32); 4]> = faces.iter().map(|f| f.1).collect();

    if shape.texture_mirror {
        // Modelbench refleja cada cara en X y luego intercambia este/oeste.
        for uvs in &mut face_uvs {
            let umin = uvs.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
            let umax = uvs.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
            for uv in uvs.iter_mut() {
                uv.0 = umin + umax - uv.0;
            }
        }
        face_uvs.swap(0, 1);
    }

    for (face, uvs) in faces.iter().zip(face_uvs.iter()) {
        let (corners, _, local_shade) = face;
        let mut atlas_uvs = [[0.0f32; 2]; 4];
        for (i, uv) in uvs.iter().enumerate() {
            atlas_uvs[i] = [
                (tex.x as f32 + uv.0) / atlas.width as f32,
                (tex.y as f32 + uv.1) / atlas.height as f32,
            ];
        }
        // La normal de la cara sale de las esquinas ya rotadas: el sombreado
        // sigue la orientación real, no la local (véase `shade_oriented`).
        let p0 = p[corners[0]];
        let normal = (p[corners[1]] - p0).cross(p[corners[3]] - p0);
        let shade = if normal.length_squared() > 1e-12 {
            shade_oriented(normal)
        } else {
            *local_shade
        };
        push_quad_uvs(
            vertices,
            [p[corners[0]], p[corners[1]], p[corners[2]], p[corners[3]]],
            &atlas_uvs,
            shade,
        );
    }
}

/// Genera las dos caras de un plano vertical (XY a Z constante).
fn push_plane_vertices(
    shape: &Shape,
    u: f32,
    v: f32,
    tex: &AtlasTexture,
    atlas: &Atlas,
    vertices: &mut Vec<CustomVertex>,
) {
    let from = shape.from;
    let to = shape.to;
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let z = from[2];

    // Esquinas del rectángulo y UVs. `from` es la esquina inferior en el
    // sentido de extrusión de Modelbench; si `to` queda por debajo o a la
    // izquierda, la UV se invierte igual que en el editor.
    let mut corners = [
        Vec3::new(from[0], from[1], z),
        Vec3::new(to[0], from[1], z),
        Vec3::new(to[0], to[1], z),
        Vec3::new(from[0], to[1], z),
    ];
    let mut uvs = [(u, v + dy), (u + dx, v + dy), (u + dx, v), (u, v)];

    // Mantener el bobinado antihorario visto desde +Z.
    if dx * dy < 0.0 {
        corners.reverse();
        uvs.reverse();
    }

    if shape.texture_mirror {
        let umin = uvs.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
        let umax = uvs.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
        for uv in uvs.iter_mut() {
            uv.0 = umin + umax - uv.0;
        }
    }

    let m = shape_matrix(shape);
    let world: Vec<Vec3> = corners.iter().map(|&p| m.transform_point3(p)).collect();
    let mut atlas_uvs = [[0.0f32; 2]; 4];
    for (i, uv) in uvs.iter().enumerate() {
        atlas_uvs[i] = [
            (tex.x as f32 + uv.0) / atlas.width as f32,
            (tex.y as f32 + uv.1) / atlas.height as f32,
        ];
    }

    // Los modelos de cartulinas cruzadas son todos planos. Sombear cada
    // tarjeta según su normal hacía que las mejillas y el peto blancos
    // destacaran como un halo despegado del cuerpo. Se usa un brillo único, el
    // de las caras frontales, para que todas las tarjetas se integren con el
    // blanco opaco del cuerpo.
    if !shape.hide_front.unwrap_or(false) {
        push_quad_uvs(
            vertices,
            [world[0], world[1], world[2], world[3]],
            &atlas_uvs,
            SHADE_Z,
        );
    }
    if !shape.hide_back.unwrap_or(false) {
        push_quad_uvs(
            vertices,
            [world[2], world[1], world[0], world[3]],
            &[atlas_uvs[2], atlas_uvs[1], atlas_uvs[0], atlas_uvs[3]],
            SHADE_Z,
        );
    }
}

/// Añade un quad con UVs ya normalizadas del atlas.
fn push_quad_uvs(
    vertices: &mut Vec<CustomVertex>,
    corners: [Vec3; 4],
    uvs: &[[f32; 2]; 4],
    shade: f32,
) {
    let color = [shade, shade, shade];
    for &i in &[0usize, 1, 2, 0, 2, 3] {
        vertices.push(CustomVertex {
            pos: corners[i].to_array(),
            uv: uvs[i],
            color,
        });
    }
}

/// Modelo de jugador cargado desde un skin mod (.mimodel).
pub struct CustomModel {
    pub vbo: glow::Buffer,
    pub ranges: Vec<CustomRange>,
    /// Matriz de normalización (altura=32, pies en y=0).
    pub normalize: Mat4,
    /// Pivotes de las articulaciones, en espacio normalizado.
    pub pivots: [Vec3; 6],
    /// Caja envolvente de cada articulación, en espacio normalizado.
    pub bounds: [JointBounds; 6],
    /// Brazo derecho para el viewmodel en primera persona.
    pub hand: Option<HandModel>,
}

impl CustomModel {
    /// Crea el modelo custom a partir de un .mimodel y un atlas.
    pub fn new(gl: &glow::Context, model: &Mimodel, atlas: &Atlas) -> Result<Self, String> {
        use glow::HasContext;

        let geom = generate_geometry(model, atlas)?;

        let vbo = unsafe { gl.create_buffer()? };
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
            pivots: geom.pivots,
            bounds: geom.bounds,
            hand: geom.hand,
        })
    }

    /// Libera el VBO del modelo custom al cambiar de piel.
    pub fn delete(&self, gl: &glow::Context) {
        use glow::HasContext;
        unsafe { gl.delete_buffer(self.vbo) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Construye un `Atlas` sin contexto OpenGL, con el mismo empaquetado que
    /// `create_atlas`, para probar la generación de geometría. Las texturas se
    /// registran por clave lógica y ruta, como en un manifiesto real.
    fn fake_atlas(main_w: u32, main_h: u32, extras: &[(&str, &str, u32, u32)]) -> Atlas {
        let id = glow::NativeTexture(std::num::NonZeroU32::new(1).unwrap());
        let mut textures = vec![AtlasTexture {
            name: "body".to_string(),
            x: 0,
            y: 0,
            w: main_w,
            h: main_h,
            id,
        }];
        let mut paths = HashMap::from([("cuerpo.png".to_string(), "body".to_string())]);
        let mut cx = main_w;
        for (key, path, w, h) in extras {
            textures.push(AtlasTexture {
                name: (*key).to_string(),
                x: cx,
                y: 0,
                w: *w,
                h: *h,
                id,
            });
            paths.insert((*path).to_string(), (*key).to_string());
            cx += *w + 2;
        }
        let mut pot_w = 1;
        while pot_w < cx {
            pot_w *= 2;
        }
        Atlas {
            id,
            width: pot_w,
            height: main_h.next_power_of_two(),
            textures,
            paths,
        }
    }

    /// Modelo genérico con cuerpo, cabeza, ojos, boca, brazos y piernas. No
    /// depende de ningún mod instalado: solo de claves lógicas y rutas.
    fn fixture_model() -> (Mimodel, Atlas) {
        let model_json = r#"{
            "name": "fixture",
            "texture": "cuerpo.png",
            "texture_size": [64, 64],
            "parts": [
                {
                    "name": "Legs",
                    "parts": [
                        {
                            "name": "RightLeg",
                            "position": [-2, 0, 0],
                            "shapes": [
                                { "type": "block", "from": [0, 0, 0], "to": [4, 12, 4], "uv": [0, 0] }
                            ]
                        },
                        {
                            "name": "LeftLeg",
                            "position": [2, 0, 0],
                            "shapes": [
                                { "type": "block", "from": [0, 0, 0], "to": [4, 12, 4], "uv": [0, 0] }
                            ]
                        }
                    ]
                },
                {
                    "name": "Body",
                    "position": [0, 12, 0],
                    "shapes": [
                        { "type": "block", "from": [0, 0, 0], "to": [8, 12, 4], "uv": [0, 0] }
                    ]
                },
                {
                    "name": "Head",
                    "position": [0, 24, 0],
                    "shapes": [
                        { "type": "block", "from": [0, 0, 0], "to": [8, 8, 8], "uv": [0, 0] },
                        {
                            "type": "plane", "from": [2, 2, 8], "to": [6, 6, 8],
                            "uv": [0, 0], "texture": "ojos.png"
                        },
                        {
                            "type": "plane", "from": [2, 0, 8.1], "to": [6, 2, 8.1],
                            "uv": [0, 0], "texture": "boca.png"
                        }
                    ]
                },
                {
                    "name": "Arms",
                    "position": [0, 20, 0],
                    "parts": [
                        {
                            "name": "RightArm",
                            "position": [-6, 0, 0],
                            "shapes": [
                                { "type": "block", "from": [0, 0, 0], "to": [4, 10, 4], "uv": [0, 0] }
                            ]
                        },
                        {
                            "name": "LeftArm",
                            "position": [6, 0, 0],
                            "shapes": [
                                { "type": "block", "from": [0, 0, 0], "to": [4, 10, 4], "uv": [0, 0] }
                            ]
                        }
                    ]
                }
            ]
        }"#;
        let model: Mimodel = serde_json::from_str(model_json).unwrap();
        let atlas = fake_atlas(
            64,
            64,
            &[
                ("eyes", "ojos.png", 24, 24),
                ("eyes_closed", "ojos_cerrados.png", 24, 24),
                ("mouth", "boca.png", 24, 24),
            ],
        );
        (model, atlas)
    }

    #[test]
    fn la_geometria_usa_el_registro_de_texturas() {
        let (model, atlas) = fixture_model();
        let geom = generate_geometry(&model, &atlas).unwrap();

        assert!(!geom.vertices.is_empty());
        assert_eq!(geom.vertices.len() % 6, 0);

        // La piel usa body; los planos de cara usan las claves lógicas.
        let mut counts = std::collections::HashMap::<&str, usize>::new();
        for tri in geom.vertices.as_chunks::<3>().0 {
            let cu = tri.iter().map(|v| v.uv[0]).sum::<f32>() / 3.0 * atlas.width as f32;
            let cv = tri.iter().map(|v| v.uv[1]).sum::<f32>() / 3.0 * atlas.height as f32;
            for tex in &atlas.textures {
                let (x0, y0) = (tex.x as f32, tex.y as f32);
                let (x1, y1) = (x0 + tex.w as f32, y0 + tex.h as f32);
                if cu >= x0 && cu < x1 && cv >= y0 && cv < y1 {
                    *counts.entry(tex.name.as_str()).or_default() += 1;
                    break;
                }
            }
        }
        assert!(counts.get("body").copied().unwrap_or(0) > 0);
        assert!(counts.get("mouth").copied().unwrap_or(0) > 0);
        // El plano de ojos se duplica con la variante cerrada.
        assert!(counts.get("eyes").copied().unwrap_or(0) > 0);
        assert!(counts.get("eyes_closed").copied().unwrap_or(0) > 0);
        assert!(geom.ranges.iter().any(|r| r.blink == BlinkFrame::Open));
        assert!(geom.ranges.iter().any(|r| r.blink == BlinkFrame::Closed));
    }

    #[test]
    fn la_textura_opcional_ausente_cae_en_body() {
        let (model, _) = fixture_model();
        // Sin `eyes`, `eyes_closed` ni `mouth`, todas las referencias del
        // modelo se resuelven contra `body` y no se genera el frame cerrado.
        let atlas = fake_atlas(64, 64, &[]);
        let head = model
            .parts
            .iter()
            .find(|part| part.name == "Head")
            .expect("cabeza del fixture");
        let eyes = head
            .shapes
            .iter()
            .find(|shape| shape.texture.as_deref() == Some("ojos.png"))
            .expect("plano de ojos");
        let tex = resolve_texture(eyes, &model.texture, &model, &atlas);
        assert_eq!(tex.name, "body");

        let geom = generate_geometry(&model, &atlas).unwrap();
        assert!(!geom.vertices.is_empty());
        assert!(
            !geom
                .ranges
                .iter()
                .any(|range| range.blink == BlinkFrame::Closed)
        );
    }

    #[test]
    fn la_normalizacion_y_los_pivotes_siguen_el_rig() {
        let (model, atlas) = fixture_model();
        let geom = generate_geometry(&model, &atlas).unwrap();

        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for range in &geom.ranges {
            let m = geom.normalize * range.hierarchy;
            for v in &geom.vertices[range.first..range.first + range.count] {
                let y = m.transform_point3(Vec3::from_array(v.pos)).y;
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        assert!(min_y.abs() < 0.01, "pies en y={min_y}");
        assert!((max_y - 32.0).abs() < 0.01, "altura={max_y}");

        let p = geom.pivots;
        assert!((p[RigJoint::Body.index()].y - 12.0).abs() < 0.1);
        assert!((p[RigJoint::Head.index()].y - 24.0).abs() < 0.1);
        assert!(p[RigJoint::RightArm.index()].x > 0.0);
        assert!(p[RigJoint::LeftArm.index()].x < 0.0);
        assert!(p[RigJoint::RightLeg.index()].x > 0.0);
        assert!(p[RigJoint::LeftLeg.index()].x < 0.0);

        let hand = geom.hand.expect("el brazo derecho debe existir");
        assert!(hand.count > 0);
        assert!(hand.width > 0.0 && hand.depth > 0.0);
    }

    /// Un solo bloque, opcionalmente rotado, para aislar el sombreado por cara.
    fn bloque_rotado(rotation: [f32; 3]) -> Mimodel {
        let json = format!(
            r#"{{
                "name": "prueba",
                "texture": "cuerpo.png",
                "texture_size": [64, 64],
                "parts": [{{
                    "name": "Body",
                    "position": [0, 0, 0],
                    "shapes": [{{
                        "type": "block",
                        "from": [0, 0, 0],
                        "to": [8, 8, 8],
                        "uv": [0, 0],
                        "rotation": [{}, {}, {}]
                    }}]
                }}]
            }}"#,
            rotation[0], rotation[1], rotation[2]
        );
        serde_json::from_str(&json).expect("modelo sintético")
    }

    /// Las caras se sombrean por su normal **después** de rotar la forma.
    ///
    /// Sin rotación el resultado es el de siempre (abajo = 0,48). A 46,6° —
    /// el ángulo de las nalgas del boykisser — la tapa inferior del bloque
    /// mira hacia detrás y debe lucir el brillo de cara trasera: sombreada
    /// como «abajo» dibujaba una banda casi negra que partía el cuerpo.
    #[test]
    fn el_sombreado_de_formas_rotadas_sigue_su_normal_real() {
        let atlas = fake_atlas(64, 64, &[]);

        let recta = generate_geometry(&bloque_rotado([0.0; 3]), &atlas).unwrap();
        // Orden de caras de `push_block_vertices`: +X, -X, +Y, -Y, +Z, -Z.
        let abajo = &recta.vertices[3 * 6..4 * 6];
        assert!(
            abajo
                .iter()
                .all(|v| (v.color[0] - SHADE_BOTTOM).abs() < 1e-6),
            "sin rotación la cara inferior sigue sombreada como abajo"
        );

        let girada = generate_geometry(&bloque_rotado([46.58882, 0.0, 0.0]), &atlas).unwrap();
        let abajo = &girada.vertices[3 * 6..4 * 6];
        assert!(
            abajo.iter().all(|v| (v.color[0] - SHADE_Z).abs() < 1e-6),
            "a 46,6° la tapa inferior mira detrás: {abajo:?}"
        );
        assert!(
            abajo
                .iter()
                .all(|v| (v.color[0] - SHADE_BOTTOM).abs() > 1e-3),
            "la banda de 0,48 no debe volver"
        );
    }

    /// Caja de cada pieza del modelo en el mundo, con la pose de un ragdoll.
    fn cajas_del_ragdoll(
        geom: &GeometryResult,
        pose: &crate::render::player::RagdollPose,
    ) -> [JointBounds; 6] {
        let mut boxes = [JointBounds::empty(); 6];
        for range in &geom.ranges {
            let joint = range.rig.last().copied().unwrap_or(RigJoint::Body);
            let m = crate::render::player::ragdoll_range_matrix(
                &geom.bounds,
                geom.normalize,
                range.hierarchy,
                joint,
                pose,
            );
            let bound = &mut boxes[joint.index()];
            for vertex in &geom.vertices[range.first..range.first + range.count] {
                let p = m.transform_point3(Vec3::from_array(vertex.pos));
                bound.min = bound.min.min(p);
                bound.max = bound.max.max(p);
            }
        }
        boxes
    }

    /// Al morir, el ragdoll del boykisser no debe partir el cuerpo.
    ///
    /// Cada pieza se ancla por su costura (véase `ragdoll_range_matrix`): con
    /// el anclaje anterior por pivote la cintura se abría 11 px sobre los 32 px
    /// del cuerpo y el personaje se desarmaba entre torso y piernas. En la pose
    /// de pie con la que arranca el ragdoll las costuras deben coincidir.
    #[test]
    fn el_ragdoll_del_boykisser_no_separa_la_cintura() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../mods/boykisser/boykisser.mimodel"
        );
        let raw = std::fs::read_to_string(path).expect("el mod boykisser está en el repo");
        let model: Mimodel = serde_json::from_str(&raw).expect("modelo boykisser válido");
        let geom = generate_geometry(&model, &fake_atlas(128, 128, &[])).expect("geometría");

        let pose = crate::ragdoll::Ragdoll::from_death(
            Vec3::ZERO,
            0.0,
            sf_common::consts::PLAYER_EYE_HEIGHT,
            sf_common::protocol::DeathInfo {
                zone: sf_common::combat::HitZone::Torso,
                impulse: Vec3::ZERO,
            },
        )
        .pose();
        let boxes = cajas_del_ragdoll(&geom, &pose);

        // En píxeles de modelo (0..32), como la geometría normalizada.
        let to_px = |v: f32| v / crate::render::player::MODEL_SCALE;
        let torso = boxes[RigJoint::Body.index()];
        let legs_top = boxes[RigJoint::LeftLeg.index()]
            .max
            .y
            .max(boxes[RigJoint::RightLeg.index()].max.y);
        let cintura = to_px(torso.min.y - legs_top);
        assert!(
            cintura.abs() < 0.5,
            "la cintura se abre {cintura:.2} px (torso baja a {:.2}, piernas suben a {:.2})",
            to_px(torso.min.y),
            to_px(legs_top)
        );

        // La cabeza y los brazos también deben engancharse al torso. La nuca
        // se mete en el pecho (el diseño del modelo lo hace así), pero nunca
        // por debajo de 6 px: con más, la cara quedaría enterrada.
        let cabeza = boxes[RigJoint::Head.index()];
        let hueco_cabeza = to_px(cabeza.min.y - torso.max.y);
        assert!(
            (-6.0..0.5).contains(&hueco_cabeza),
            "la cabeza se despega {hueco_cabeza:.2} px del torso"
        );
        for joint in [RigJoint::LeftArm, RigJoint::RightArm] {
            let brazo = boxes[joint.index()];
            let desfase = to_px((brazo.max.y - torso.max.y).abs());
            assert!(
                desfase < 1.0,
                "el hombro {joint:?} queda {desfase:.2} px por encima del torso"
            );
        }
    }

    /// El torso del boykisser debe seguir la pose del torso y la cabeza la de
    /// la cabeza. `RagdollPose::parts` está indexado por `Part::index()` (cabeza
    /// 0, torso 1), no por `RigJoint::index()` (torso 0, cabeza 1): indexarlo
    /// con el de la articulación dibujaba el torso con la pose de la cabeza y
    /// la cabeza con la del torso, y al caer los brazos quedaban separados del
    /// cuerpo. De pie ambas poses casi coinciden y el test de costuras no lo
    /// detecta, así que aquí la cabeza va desplazada 16 px a un lado.
    #[test]
    fn el_ragdoll_del_boykisser_mantiene_torso_y_cabeza_al_caer() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../mods/boykisser/boykisser.mimodel"
        );
        let raw = std::fs::read_to_string(path).expect("el mod boykisser está en el repo");
        let model: Mimodel = serde_json::from_str(&raw).expect("modelo boykisser válido");
        let geom = generate_geometry(&model, &fake_atlas(128, 128, &[])).expect("geometría");

        let ms = crate::render::player::MODEL_SCALE;
        let torso_center = Vec3::new(0.0, 18.0 * ms, 0.0);
        let head_center = Vec3::new(16.0 * ms, 28.0 * ms, 0.0);
        let mut parts = [Mat4::IDENTITY; 6];
        parts[crate::render::player::Part::Head.index()] =
            crate::render::player::ragdoll_part_matrix(0, head_center, Mat4::IDENTITY);
        parts[crate::render::player::Part::Body.index()] =
            crate::render::player::ragdoll_part_matrix(1, torso_center, Mat4::IDENTITY);
        let pose = crate::render::player::RagdollPose { parts };
        let boxes = cajas_del_ragdoll(&geom, &pose);

        let to_px = |v: Vec3| v / ms;
        let centro = |b: JointBounds| (b.min + b.max) * 0.5;
        let torso_custom = to_px(centro(boxes[RigJoint::Body.index()]));
        let cabeza_custom = to_px(centro(boxes[RigJoint::Head.index()]));
        let torso = to_px(torso_center);
        let cabeza = to_px(head_center);
        assert!(
            torso_custom.distance(torso) < 4.0,
            "el torso custom se fue a {torso_custom:?} px y el torso está en {torso:?}"
        );
        assert!(
            cabeza_custom.distance(cabeza) < 4.0,
            "la cabeza custom se fue a {cabeza_custom:?} px y la cabeza está en {cabeza:?}"
        );
    }
}
