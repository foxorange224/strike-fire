//! Piel de jugador cargada desde un mod.
//! Contiene el modelo `.mimodel` parseado y el atlas combinado listo para
//! OpenGL.

use crate::render::skin::atlas::{self, Atlas};
use crate::render::skin::model::Mimodel;

/// Skin completa cargada de un mod.
pub struct Skin {
    /// Modelo parseado.
    pub model: Mimodel,
    /// Atlas combinado (textura OpenGL + metadatos de UV).
    pub atlas: Atlas,
}

impl Skin {
    /// Carga una piel desde un directorio de mod.
    pub fn load(
        gl: &glow::Context,
        mod_dir: &std::path::Path,
        manifest: &crate::render::skin::loader::SkinManifest,
    ) -> Result<Self, String> {
        // 1. Parsear el modelo .mimodel
        let model_path = mod_dir.join(&manifest.model);
        let model_data = std::fs::read_to_string(&model_path)
            .map_err(|e| format!("no se pudo leer {model_path:?}: {e}"))?;
        let model: Mimodel = serde_json::from_str(&model_data)
            .map_err(|e| format!("no se pudo parsear {model_path:?}: {e}"))?;

        // 2. Cargar la textura principal del atlas
        let atlas_path = mod_dir.join(&manifest.texture);
        let main = load_png(&atlas_path)?;

        // 3. Cargar texturas de caras (PNG crudos para empaquetar en el atlas)
        let mut face_pngs: Vec<(String, u32, u32, Vec<u8>)> = Vec::new();
        for file in manifest.face_textures.keys() {
            let path = mod_dir.join(file);
            let tex = load_png(&path)?;
            face_pngs.push((file.clone(), tex.width, tex.height, tex.rgba));
        }

        // 4. Crear el atlas combinado y subirlo a OpenGL
        let atlas = atlas::create_atlas(
            gl,
            &manifest.texture,
            main.width,
            main.height,
            &main.rgba,
            &face_pngs,
        )
        .map_err(|e| format!("no se pudo crear el atlas de texturas: {e}"))?;

        Ok(Self { model, atlas })
    }
}

/// Carga un archivo PNG y lo devuelve como RGBA.
fn load_png(path: &std::path::Path) -> Result<RgbaImageData, String> {
    let img = image::open(path)
        .map_err(|e| format!("no se pudo leer PNG {path:?}: {e}"))?
        .into_rgba8();
    let (width, height) = img.dimensions();
    let rgba = img.into_raw();
    Ok(RgbaImageData {
        width,
        height,
        rgba,
    })
}

/// Datos de una imagen RGBA cargada.
#[derive(Debug, Clone)]
struct RgbaImageData {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
