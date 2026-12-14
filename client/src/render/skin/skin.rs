//! Piel de jugador cargada desde un mod.
//! Contiene el modelo `.mimodel` parseado y el atlas combinado listo para
//! OpenGL.

use crate::render::skin::atlas::{self, Atlas};
use crate::render::skin::model::Mimodel;
use sf_common::lua::validate_relative_path;

/// Skin completa cargada de un mod.
pub struct Skin {
    /// Modelo parseado.
    pub model: Mimodel,
    /// Atlas combinado (textura OpenGL + metadatos de UV).
    pub atlas: Atlas,
}

impl Skin {
    /// Carga una piel desde un directorio de mod. Solo la textura `body` es
    /// obligatoria; una textura opcional ausente o ilegible usa el cuerpo y
    /// deja un aviso, sin invalidar el mod.
    pub fn load(
        gl: &glow::Context,
        mod_dir: &std::path::Path,
        manifest: &crate::render::skin::loader::SkinManifest,
    ) -> Result<Self, String> {
        // 1. Parsear el modelo .mimodel
        validate_relative_path(&manifest.model).map_err(|e| format!("modelo: {e}"))?;
        let model_path = mod_dir.join(&manifest.model);
        let model_data = std::fs::read_to_string(&model_path)
            .map_err(|e| format!("no se pudo leer {model_path:?}: {e}"))?;
        let model: Mimodel = serde_json::from_str(&model_data)
            .map_err(|e| format!("no se pudo parsear {model_path:?}: {e}"))?;

        // 2. Cargar la textura principal (clave `body`).
        let body_path = manifest
            .textures
            .get("body")
            .ok_or_else(|| "falta la textura lógica 'body'".to_string())?;
        validate_relative_path(body_path).map_err(|e| format!("textura body: {e}"))?;
        let main = load_png(&mod_dir.join(body_path)).map_err(|e| format!("textura body: {e}"))?;

        // 3. Cargar el resto de texturas con clave lógica. Si falta una
        // opcional se avisa y el renderer cae en `body`.
        let mut extra_pngs: Vec<(String, u32, u32, Vec<u8>)> = Vec::new();
        for (key, path) in &manifest.textures {
            if key == "body" {
                continue;
            }
            if let Err(error) = validate_relative_path(path) {
                log::warn!("textura '{key}' con ruta inválida ({error}); se usará body");
                continue;
            }
            let full = mod_dir.join(path);
            if !full.is_file() {
                log::warn!("falta la textura '{key}' ({path}); se usará body");
                continue;
            }
            match load_png(&full) {
                Ok(tex) => extra_pngs.push((key.clone(), tex.width, tex.height, tex.rgba)),
                Err(error) => {
                    log::warn!("textura '{key}' inválida ({error}); se usará body");
                }
            }
        }

        // 4. Crear el atlas combinado y subirlo a OpenGL. La textura principal
        // se registra como `body`; las claves lógicas son las que consultan
        // las formas del modelo.
        let mut atlas =
            atlas::create_atlas(gl, "body", main.width, main.height, &main.rgba, &extra_pngs)
                .map_err(|e| format!("no se pudo crear el atlas de texturas: {e}"))?;
        atlas.paths = manifest
            .textures
            .iter()
            .map(|(key, path)| (path.clone(), key.clone()))
            .collect();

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
