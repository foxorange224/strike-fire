//! Piel de jugador cargada desde un mod.
//! Contiene el modelo `.mimodel` parseado, el atlas combinado y las texturas
//! de caras listas para usar en OpenGL.

use crate::render::skin::atlas::{self, Atlas};
use crate::render::texture::Texture;
use crate::render::skin::model::Mimodel;
use std::collections::HashMap;

/// Skin completa cargada de un mod.
pub struct Skin {
    /// Modelo parseado.
    pub model: Mimodel,
    /// Atlas combinado (textura OpenGL + metadatos de UV).
    pub atlas: Atlas,
    /// Texturas de caras individuales (ojos, boca, nariz, cejas), por nombre.
    pub face_textures: HashMap<String, Texture>,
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
        let mut face_textures = HashMap::new();
        for (file, label) in &manifest.face_textures {
            let path = mod_dir.join(file);
            let tex = load_png(&path)?;
            // Subir también como textura individual (para referencia directa)
            let gl_tex = Texture::new_nearest(gl, tex.width, tex.height, &tex.rgba)
                .map_err(|e| format!("no se pudo subir textura de cara {label}: {e}"))?;
            face_textures.insert(label.clone(), gl_tex);
            face_pngs.push((label.clone(), tex.width, tex.height, tex.rgba));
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

        Ok(Self {
            model,
            atlas,
            face_textures,
        })
    }

    /// Devuelve el ID de textura OpenGL del atlas combinado.
    pub fn atlas_id(&self) -> glow::Texture {
        self.atlas.id
    }

    /// Devuelve una referencia al atlas combinado (para metadatos de UV).
    #[allow(dead_code)]
    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }

    /// Devuelve el ID de textura de una cara por nombre, o el atlas si no existe.
    #[allow(dead_code)]
    pub fn face_id(&self, name: &str) -> glow::Texture {
        self.face_textures
            .get(name)
            .map(|t| t.id)
            .unwrap_or_else(|| self.atlas.id)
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
        name: path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("desconocida")
            .to_string(),
        width,
        height,
        rgba,
    })
}

/// Datos de una imagen RGBA cargada.
#[derive(Debug, Clone)]
struct RgbaImageData {
    name: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
