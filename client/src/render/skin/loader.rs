//! Descarga y carga de mods de piel desde la carpeta `mods/`.
//!
//! Cada mod es una subcarpeta de `mods/` que contiene un `skin.json`. El
//! loader se queda con el primer mod válido y lo carga. Si no hay ninguno,
//! se usa la piel procedimental actual.

use crate::render::skin::Skin;
use crate::render::skin::model::Mimodel;
use serde::Deserialize;

/// Manifiesto de un mod de piel (`skin.json`).
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct SkinManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub model: String,
    pub texture: String,
    #[serde(default)]
    pub texture_size: [i32; 2],
    #[serde(default)]
    pub face_textures: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
}

/// Resultado de la detección de mods: el skin cargado o `None` si no hay
/// ningún mod válido (se usará la piel procedimental).
pub enum SkinSource {
    /// Skin cargada de un mod.
    Mod(Skin),
    /// Sin mods válidos: usar la piel procedimental por defecto.
    Default,
}

/// Busca la carpeta `mods/` relativa al ejecutable actual o al directorio de
/// trabajo. Devuelve la primera ruta que exista.
fn find_mods_dir() -> Option<std::path::PathBuf> {
    let exe_mods = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("mods")));
    let cwd_mods = std::env::current_dir().ok().map(|p| p.join("mods"));
    exe_mods.into_iter().chain(cwd_mods).find(|p| p.is_dir())
}

/// Escanea `mods/` y devuelve el primer skin válido, o `None` si no hay
/// mods válidos o no existe la carpeta.
pub fn discover(gl: &glow::Context) -> Result<SkinSource, String> {
    let Some(mods_dir) = find_mods_dir() else {
        return Ok(SkinSource::Default);
    };

    let mut entries: Vec<_> = std::fs::read_dir(&mods_dir)
        .map_err(|e| format!("no se pudo leer mods/: {e}"))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let mod_dir = entry.path();
        let manifest_path = mod_dir.join("skin.json");
        if !manifest_path.is_file() {
            log::warn!("mod {mod_dir:?} no tiene skin.json, se salta");
            continue;
        }

        let manifest_data = match std::fs::read_to_string(&manifest_path) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("no se pudo leer {manifest_path:?}: {e}");
                continue;
            }
        };

        let manifest: SkinManifest = match serde_json::from_str(&manifest_data) {
            Ok(m) => m,
            Err(e) => {
                log::warn!("skin.json inválido en {mod_dir:?}: {e}");
                continue;
            }
        };

        // Validar que el archivo del modelo existe.
        let model_path = mod_dir.join(&manifest.model);
        if !model_path.is_file() {
            log::warn!("modelo {model_path:?} no encontrado, se salta mod {mod_dir:?}");
            continue;
        }

        // Validar que la textura del atlas existe.
        let texture_path = mod_dir.join(&manifest.texture);
        if !texture_path.is_file() {
            log::warn!("textura {texture_path:?} no encontrada, se salta mod {mod_dir:?}");
            continue;
        }

        // Intentar cargar el modelo (parsear JSON) antes de subir texturas.
        let model_data = match std::fs::read_to_string(&model_path) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("no se pudo leer {model_path:?}: {e}");
                continue;
            }
        };
        let _model: Mimodel = match serde_json::from_str(&model_data) {
            Ok(m) => m,
            Err(e) => {
                log::warn!("modelo {model_path:?} inválido: {e}, se salta mod {mod_dir:?}");
                continue;
            }
        };

        log::info!("cargando mod de piel '{}' desde {mod_dir:?}", manifest.name);

        match Skin::load(gl, &mod_dir, &manifest) {
            Ok(skin) => {
                log::info!("piel '{}' cargada correctamente", manifest.name);
                return Ok(SkinSource::Mod(skin));
            }
            Err(e) => {
                log::warn!("no se pudo cargar el mod '{mod_dir:?}': {e}");
                continue;
            }
        }
    }

    Ok(SkinSource::Default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_skin_manifest() {
        let json = r#"{
            "id": "boykisser",
            "name": "Boykisser",
            "description": "Piel de gato",
            "version": "1.0.0",
            "model": "boykisser.mimodel",
            "texture": "texture128.png",
            "texture_size": [128, 128],
            "face_textures": {
                "ojos.png": "ojos",
                "boca.png": "boca"
            },
            "author": "test",
            "license": "MIT"
        }"#;

        let manifest: SkinManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.id, "boykisser");
        assert_eq!(manifest.name, "Boykisser");
        assert_eq!(manifest.model, "boykisser.mimodel");
        assert_eq!(manifest.texture, "texture128.png");
        assert_eq!(manifest.texture_size, [128, 128]);
        assert_eq!(manifest.face_textures.len(), 2);
        assert_eq!(
            manifest.face_textures.get("ojos.png"),
            Some(&"ojos".to_string())
        );
        assert_eq!(manifest.author, Some("test".to_string()));
        assert_eq!(manifest.license, Some("MIT".to_string()));
    }

    #[test]
    fn test_parse_skin_manifest_minimal() {
        let json = r#"{
            "id": "test",
            "name": "Test",
            "description": "",
            "version": "1.0",
            "model": "model.mimodel",
            "texture": "texture.png"
        }"#;

        let manifest: SkinManifest = serde_json::from_str(json).unwrap();
        assert_eq!(manifest.face_textures.len(), 0);
        assert_eq!(manifest.author, None);
        assert_eq!(manifest.license, None);
    }

    #[test]
    fn test_parse_invalid_manifest() {
        let json = "no es json";
        let result: Result<SkinManifest, _> = serde_json::from_str(json);
        assert!(result.is_err());
    }
}
