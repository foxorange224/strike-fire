//! Descubrimiento y carga de mods de piel desde la carpeta `mods/`.
//!
//! Cada mod es una subcarpeta de `mods/` que contiene un `skin.json`. El
//! catálogo separa el escaneo (sin OpenGL) de la carga real de texturas, para
//! que el gestor del menú pueda listar también los mods inválidos y explicar
//! por qué no se pueden usar.

use crate::render::skin::Skin;
use crate::render::skin::model::Mimodel;
use serde::Deserialize;
use sf_common::lua::{LuaModMeta, ModHost, ModKind, ModRuntime};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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

/// Un mod encontrado en `mods/`, válido o no.
#[derive(Debug, Clone)]
pub struct ModEntry {
    /// Nombre de la carpeta dentro de `mods/`.
    pub folder: String,
    /// Ruta absoluta a la carpeta del mod.
    pub dir: PathBuf,
    /// Manifiesto de piel. Procede de `mod.lua` o, en mods antiguos, de
    /// `skin.json`. Es `None` en addons sin modelo.
    pub manifest: Option<SkinManifest>,
    /// Manifiesto/behavior de `mod.lua`. `None` en mods de solo `skin.json`.
    pub lua: Option<LuaModMeta>,
    /// Motivo por el que el mod no se puede usar; `None` si es válido.
    pub error: Option<String>,
}

impl ModEntry {
    pub fn is_valid(&self) -> bool {
        self.error.is_none()
    }

    pub fn id(&self) -> Option<&str> {
        self.lua
            .as_ref()
            .map(|lua| lua.id.as_str())
            .or_else(|| self.manifest.as_ref().map(|manifest| manifest.id.as_str()))
    }

    pub fn name(&self) -> &str {
        self.lua
            .as_ref()
            .map(|lua| lua.name.as_str())
            .or_else(|| {
                self.manifest
                    .as_ref()
                    .map(|manifest| manifest.name.as_str())
            })
            .filter(|name| !name.is_empty())
            .unwrap_or(self.folder.as_str())
    }

    /// Tipo declarado en `mod.lua`; los mods antiguos con `skin.json` son
    /// pieles.
    pub fn kind(&self) -> ModKind {
        self.lua
            .as_ref()
            .map(|lua| lua.kind)
            .unwrap_or(if self.manifest.is_some() {
                ModKind::Skin
            } else {
                ModKind::Addon
            })
    }

    /// Tiene geometría/textura de piel.
    pub fn has_skin(&self) -> bool {
        self.manifest.is_some() && self.kind() != ModKind::Addon
    }

    /// Declara hooks de comportamiento en `mod.lua`.
    pub fn has_hooks(&self) -> bool {
        self.lua.as_ref().is_some_and(|lua| lua.is_addon())
    }

    pub fn has_scripts(&self) -> bool {
        self.lua.is_some()
    }
}

/// Resultado de escanear `mods/`. Un error de lectura de la carpeta se guarda
/// en `error`; los mods concretos que fallan se marcan en su `ModEntry`.
#[derive(Debug, Clone, Default)]
pub struct ModCatalog {
    pub mods: Vec<ModEntry>,
    pub error: Option<String>,
}

impl ModCatalog {
    /// Busca un mod válido por el `id` de su manifiesto.
    pub fn find(&self, id: &str) -> Option<&ModEntry> {
        self.mods
            .iter()
            .find(|entry| entry.is_valid() && entry.id() == Some(id))
    }

    /// Busca cualquier mod por `id`, aunque sea inválido. Sirve para explicar
    /// por qué una selección guardada ya no se puede cargar.
    pub fn find_any(&self, id: &str) -> Option<&ModEntry> {
        self.mods
            .iter()
            .find(|entry| entry.manifest.as_ref().is_some_and(|m| m.id == id))
    }

    /// Índice dentro de `mods`, solo para entradas válidas.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.mods
            .iter()
            .position(|entry| entry.is_valid() && entry.id() == Some(id))
    }

    /// Mods que pueden elegirse en APARIENCIA: solo el que está aplicado y
    /// aporta una piel. Los mods instalados pero inactivos siguen en MODS,
    /// aunque no deben aparecer como aspectos disponibles.
    pub fn appearance_entries(&self, active_id: Option<&str>) -> Vec<&ModEntry> {
        let Some(active) = active_id else {
            return Vec::new();
        };
        self.mods
            .iter()
            .filter(|entry| entry.has_skin() && entry.is_valid() && entry.id() == Some(active))
            .collect()
    }
}

/// Piel resuelta al arrancar. Si la selección guardada ya no existe o falla,
/// se usa la piel predeterminada y se devuelve un aviso para la UI.
pub struct LoadedSkin {
    pub skin: Option<Skin>,
    /// Intérprete del `mod.lua` activo. Puede existir sin piel (addon) o
    /// convivir con ella en los mods mixtos.
    pub runtime: Option<ModRuntime>,
    pub active_id: Option<String>,
    pub warning: Option<String>,
}

impl LoadedSkin {
    fn default_skin(warning: Option<String>) -> Self {
        Self {
            skin: None,
            runtime: None,
            active_id: None,
            warning,
        }
    }
}

impl SkinManifest {
    /// Convierte el manifiesto Lua al formato que ya consume el cargador de
    /// pieles. Los addons sin modelo no generan `SkinManifest`.
    fn from_lua(meta: &LuaModMeta) -> Self {
        Self {
            id: meta.id.clone(),
            name: meta.name.clone(),
            description: meta.description.clone(),
            version: meta.version.clone(),
            model: meta.model.clone().unwrap_or_default(),
            texture: meta.texture.clone().unwrap_or_default(),
            texture_size: meta.texture_size,
            face_textures: meta
                .face_textures
                .iter()
                .map(|(file, name)| (file.clone(), name.clone()))
                .collect(),
            author: meta.author.clone(),
            license: meta.license.clone(),
        }
    }
}

/// Carga el intérprete de un mod. El cliente solo concede permisos
/// cosméticos; el servidor crea su propio runtime autoritativo.
pub fn load_runtime(entry: &ModEntry, host: ModHost) -> Result<ModRuntime, String> {
    if let Some(error) = &entry.error {
        return Err(error.clone());
    }
    if !entry.has_scripts() {
        return Err("el mod no tiene mod.lua".to_string());
    }
    ModRuntime::load(&entry.dir, host)
}

/// Busca la carpeta `mods/` relativa al ejecutable actual o al directorio de
/// trabajo. Devuelve la primera ruta que exista.
fn find_mods_dir() -> Option<PathBuf> {
    let exe_mods = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("mods")));
    let cwd_mods = std::env::current_dir().ok().map(|p| p.join("mods"));
    exe_mods.into_iter().chain(cwd_mods).find(|p| p.is_dir())
}

/// Escanea la carpeta `mods/` del juego.
pub fn scan_mods() -> ModCatalog {
    match find_mods_dir() {
        Some(dir) => scan_mods_in(&dir),
        None => ModCatalog::default(),
    }
}

/// Escanea una carpeta concreta. Se usa también en los tests.
fn scan_mods_in(mods_dir: &Path) -> ModCatalog {
    let read_dir = match std::fs::read_dir(mods_dir) {
        Ok(read_dir) => read_dir,
        Err(e) => {
            return ModCatalog {
                mods: Vec::new(),
                error: Some(format!("no se pudo leer {}: {e}", mods_dir.display())),
            };
        }
    };

    let mut dirs: Vec<PathBuf> = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort_by(|a, b| {
        let key = |path: &PathBuf| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        key(a).cmp(&key(b)).then_with(|| a.cmp(b))
    });

    let mut mods = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let folder = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mod".to_string());
        let lua_path = dir.join(sf_common::lua::MOD_FILE);
        if lua_path.is_file() {
            match LuaModMeta::read(&dir) {
                Ok(meta) => {
                    let error = validate_lua_manifest(&dir, &meta).err();
                    let manifest = meta.is_skin().then(|| SkinManifest::from_lua(&meta));
                    mods.push(ModEntry {
                        folder,
                        dir,
                        manifest,
                        lua: Some(meta),
                        error,
                    });
                }
                Err(e) => mods.push(ModEntry {
                    folder,
                    dir,
                    manifest: None,
                    lua: None,
                    error: Some(format!("mod.lua inválido: {e}")),
                }),
            }
            continue;
        }

        let manifest_path = dir.join("skin.json");
        if !manifest_path.is_file() {
            mods.push(ModEntry {
                folder,
                dir,
                manifest: None,
                lua: None,
                error: Some("falta mod.lua (o skin.json en mods antiguos)".to_string()),
            });
            continue;
        }

        let manifest_data = match std::fs::read_to_string(&manifest_path) {
            Ok(data) => data,
            Err(e) => {
                mods.push(ModEntry {
                    folder,
                    dir,
                    manifest: None,
                    lua: None,
                    error: Some(format!("no se pudo leer skin.json: {e}")),
                });
                continue;
            }
        };

        let manifest: SkinManifest = match serde_json::from_str(&manifest_data) {
            Ok(manifest) => manifest,
            Err(e) => {
                mods.push(ModEntry {
                    folder,
                    dir,
                    manifest: None,
                    lua: None,
                    error: Some(format!("skin.json inválido: {e}")),
                });
                continue;
            }
        };

        let error = validate_manifest(&dir, &manifest).err();
        mods.push(ModEntry {
            folder,
            dir,
            manifest: Some(manifest),
            lua: None,
            error,
        });
    }

    // Dos mods con el mismo id harían ambigua la selección guardada. El
    // primero (por nombre de carpeta) conserva el id; los siguientes se
    // marcan como inválidos para que la UI lo explique.
    let mut seen_ids = HashSet::new();
    for entry in &mut mods {
        if entry.error.is_some() {
            continue;
        }
        let Some(id) = entry.id().map(str::to_string) else {
            continue;
        };
        if !seen_ids.insert(id.clone()) {
            entry.error = Some(format!("id duplicado: {id}"));
        }
    }

    ModCatalog { mods, error: None }
}

/// Valida un manifiesto `mod.lua`. Los addons no necesitan modelo; las
/// pieles y los mods mixtos sí, y sus archivos deben existir.
fn validate_lua_manifest(mod_dir: &Path, meta: &LuaModMeta) -> Result<(), String> {
    if meta.id.trim().is_empty() {
        return Err("id vacío".to_string());
    }
    if meta.name.trim().is_empty() {
        return Err("nombre vacío".to_string());
    }
    if !meta.client && !meta.server {
        return Err("el mod no se ejecuta ni en cliente ni en servidor".to_string());
    }
    if meta.kind != ModKind::Addon && !meta.is_skin() {
        return Err("faltan model/texture para una piel o mod mixto".to_string());
    }
    if meta.model.is_some() != meta.texture.is_some() {
        return Err("model y texture deben declararse juntos".to_string());
    }
    if let (Some(model), Some(texture)) = (&meta.model, &meta.texture) {
        let faces: std::collections::HashMap<String, String> = meta
            .face_textures
            .iter()
            .map(|(file, name)| (file.clone(), name.clone()))
            .collect();
        validate_skin_files(mod_dir, model, texture, &faces)?;
    } else {
        for file in meta.face_textures.keys() {
            if !mod_dir.join(file).is_file() {
                return Err(format!("textura de cara no encontrada: {file}"));
            }
        }
    }
    Ok(())
}

fn validate_skin_files(
    mod_dir: &Path,
    model: &str,
    texture: &str,
    face_textures: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    let model_path = mod_dir.join(model);
    if !model_path.is_file() {
        return Err(format!("modelo no encontrado: {model}"));
    }
    let model_data = std::fs::read_to_string(&model_path)
        .map_err(|e| format!("no se pudo leer {model}: {e}"))?;
    serde_json::from_str::<Mimodel>(&model_data)
        .map_err(|e| format!("modelo inválido ({model}): {e}"))?;
    if !mod_dir.join(texture).is_file() {
        return Err(format!("textura no encontrada: {texture}"));
    }
    for file in face_textures.keys() {
        if !mod_dir.join(file).is_file() {
            return Err(format!("textura de cara no encontrada: {file}"));
        }
    }
    Ok(())
}

/// Comprueba que el manifiesto apunta a archivos reales y que el modelo se
/// puede parsear. No sube texturas a OpenGL: eso se hace al aplicar el mod.
fn validate_manifest(mod_dir: &Path, manifest: &SkinManifest) -> Result<(), String> {
    if manifest.id.trim().is_empty() {
        return Err("id vacío".to_string());
    }
    if manifest.name.trim().is_empty() {
        return Err("nombre vacío".to_string());
    }

    let model_path = mod_dir.join(&manifest.model);
    if !model_path.is_file() {
        return Err(format!("modelo no encontrado: {}", manifest.model));
    }
    let model_data = std::fs::read_to_string(&model_path)
        .map_err(|e| format!("no se pudo leer {}: {e}", manifest.model))?;
    serde_json::from_str::<Mimodel>(&model_data)
        .map_err(|e| format!("modelo inválido ({}): {e}", manifest.model))?;

    let texture_path = mod_dir.join(&manifest.texture);
    if !texture_path.is_file() {
        return Err(format!("textura no encontrada: {}", manifest.texture));
    }

    for file in manifest.face_textures.keys() {
        if !mod_dir.join(file).is_file() {
            return Err(format!("textura de cara no encontrada: {file}"));
        }
    }

    Ok(())
}

/// Carga una entrada concreta del catálogo.
pub fn load_skin(gl: &glow::Context, entry: &ModEntry) -> Result<Skin, String> {
    if let Some(error) = &entry.error {
        return Err(error.clone());
    }
    let manifest = entry
        .manifest
        .as_ref()
        .ok_or_else(|| "el mod no incluye piel (es un addon)".to_string())?;
    Skin::load(gl, &entry.dir, manifest)
}

/// Carga la piel guardada en la configuración.
///
/// - Campo ausente (`None`): comportamiento histórico, primer mod válido que
///   se pueda cargar; si no hay ninguno, piel procedimental.
/// - `Some("")`: piel procedimental.
/// - `Some(id)`: ese mod; si ya no existe o falla, piel procedimental y aviso.
///
/// Carga una entrada concreta del catálogo: piel si la declara y runtime de
/// `mod.lua` si tiene scripts. Un addon sin piel devuelve `skin: None`.
pub fn load_entry(gl: &glow::Context, entry: &ModEntry) -> Result<LoadedSkin, String> {
    if let Some(error) = &entry.error {
        return Err(error.clone());
    }
    let skin = if entry.has_skin() {
        Some(load_skin(gl, entry)?)
    } else {
        None
    };
    let runtime = if entry.has_scripts() {
        Some(load_runtime(entry, ModHost::Client)?)
    } else {
        None
    };
    Ok(LoadedSkin {
        skin,
        runtime,
        active_id: entry.id().map(str::to_string),
        warning: None,
    })
}

/// Resuelve la selección guardada al arrancar. Si el `id` ya no existe o el
/// mod falla, se cae a la piel predeterminada con un aviso para la UI.
pub fn load_selected(gl: &glow::Context, catalog: &ModCatalog, saved: Option<&str>) -> LoadedSkin {
    match saved {
        None => {
            let mut errors = Vec::new();
            for entry in catalog
                .mods
                .iter()
                .filter(|entry| entry.is_valid() && entry.has_skin())
            {
                match load_entry(gl, entry) {
                    Ok(loaded) => return loaded,
                    Err(e) => errors.push(format!("{}: {e}", entry.name())),
                }
            }
            let warning = if errors.is_empty() {
                None
            } else {
                Some(format!("Ningún mod se pudo cargar: {}", errors.join("; ")))
            };
            LoadedSkin::default_skin(warning)
        }
        Some("") => LoadedSkin::default_skin(None),
        Some(id) => {
            if let Some(entry) = catalog.find(id) {
                match load_entry(gl, entry) {
                    Ok(mut loaded) => {
                        loaded.warning = None;
                        loaded
                    }
                    Err(e) => LoadedSkin::default_skin(Some(format!(
                        "No se pudo cargar '{}': {e}",
                        entry.name()
                    ))),
                }
            } else if let Some(entry) = catalog.find_any(id) {
                let reason = entry
                    .error
                    .clone()
                    .unwrap_or_else(|| "mod no válido".to_string());
                LoadedSkin::default_skin(Some(format!(
                    "El mod guardado '{}' no es válido: {reason}",
                    entry.name()
                )))
            } else {
                LoadedSkin::default_skin(Some(format!(
                    "El mod guardado '{id}' ya no está en mods/."
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("strike-fire-mods-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("crea carpeta temporal");
        dir
    }

    fn valid_model_json() -> &'static str {
        r#"{
            "name": "test",
            "texture": "texture.png",
            "texture_size": [64, 64],
            "parts": []
        }"#
    }

    fn write_manifest(dir: &Path, id: &str, model: &str) {
        let json = format!(
            r#"{{
                "id": "{id}",
                "name": "{id}",
                "description": "prueba",
                "version": "1.0.0",
                "model": "{model}",
                "texture": "texture.png"
            }}"#
        );
        fs::write(dir.join("skin.json"), json).expect("escribe manifiesto");
    }

    fn make_mod(root: &Path, folder: &str, id: &str, model_valid: bool) {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).expect("crea mod");
        write_manifest(&dir, id, "model.mimodel");
        if model_valid {
            fs::write(dir.join("model.mimodel"), valid_model_json()).expect("escribe modelo");
        }
        fs::write(dir.join("texture.png"), b"png").expect("escribe textura");
    }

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

    #[test]
    fn escanea_mods_validos_y_marca_los_rotos() {
        let root = temp_dir("scan");
        make_mod(&root, "bueno", "bueno", true);
        make_mod(&root, "roto", "roto", false);
        fs::create_dir_all(root.join("sin_manifest")).expect("crea carpeta");

        let catalog = scan_mods_in(&root);
        assert!(catalog.error.is_none());
        assert_eq!(catalog.mods.len(), 3);

        let bueno = catalog.find("bueno").expect("mod válido");
        assert_eq!(bueno.name(), "bueno");

        let roto = catalog.find_any("roto").expect("mod listado");
        assert!(roto.error.as_deref().unwrap_or("").contains("modelo"));

        let sin_manifest = catalog
            .mods
            .iter()
            .find(|entry| entry.folder == "sin_manifest")
            .expect("mod sin manifiesto");
        assert!(!sin_manifest.is_valid());
        assert!(sin_manifest.manifest.is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mod_lua_tiene_prioridad_sobre_skin_json() {
        let root = temp_dir("prioridad");
        make_mod(&root, "mixto", "viejo", true);
        fs::write(
            root.join("mixto/mod.lua"),
            r#"
mod = {
    id = "nuevo",
    name = "Nuevo",
    description = "Manifiesto Lua.",
    version = "2.0.0",
    kind = "both",
    model = "model.mimodel",
    texture = "texture.png",
    client = true,
    server = false,
}
"#,
        )
        .expect("escribe mod.lua");

        let catalog = scan_mods_in(&root);
        let entry = catalog.find("nuevo").expect("el id de mod.lua manda");
        assert!(entry.is_valid());
        assert_eq!(entry.name(), "Nuevo");
        assert_eq!(
            entry.lua.as_ref().map(|lua| lua.version.as_str()),
            Some("2.0.0")
        );
        assert_eq!(entry.kind(), ModKind::Both);
        assert_eq!(
            entry.manifest.as_ref().map(|m| m.id.as_str()),
            Some("nuevo")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn los_ids_duplicados_no_son_ambiguos() {
        let root = temp_dir("duplicados");
        make_mod(&root, "a", "mismo", true);
        make_mod(&root, "b", "mismo", true);

        let catalog = scan_mods_in(&root);
        let first = catalog.find("mismo").expect("el primero conserva el id");
        assert_eq!(first.folder, "a");

        let second = catalog
            .mods
            .iter()
            .find(|entry| entry.folder == "b")
            .expect("el segundo aparece");
        assert!(!second.is_valid());
        assert!(second.error.as_deref().unwrap_or("").contains("duplicado"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sin_carpeta_mods_el_catalogo_queda_vacio() {
        let catalog = ModCatalog::default();
        assert!(catalog.mods.is_empty());
        assert!(catalog.find("cualquiera").is_none());
    }

    #[test]
    fn apariencia_solo_lista_el_mod_activo() {
        let root = temp_dir("apariencia");
        make_mod(&root, "uno", "uno", true);
        make_mod(&root, "dos", "dos", true);
        let catalog = scan_mods_in(&root);

        let activo: Vec<&str> = catalog
            .appearance_entries(Some("dos"))
            .iter()
            .filter_map(|entry| entry.id())
            .collect();
        assert_eq!(activo, ["dos"]);

        // Sin mod aplicado solo queda la piel predeterminada, que pinta la UI.
        assert!(catalog.appearance_entries(None).is_empty());
        // Un id que ya no existe tampoco inventa una fila.
        assert!(catalog.appearance_entries(Some("fantasma")).is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
