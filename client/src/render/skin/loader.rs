//! Descubrimiento y carga de mods desde la carpeta `mods/`.
//!
//! Cada mod es una subcarpeta de `mods/` con un `mod.lua` como manifiesto
//! principal. El catálogo separa el escaneo (sin OpenGL) de la carga real de
//! texturas, para que el gestor del menú pueda listar también los mods
//! inválidos y explicar por qué no se pueden usar.

use crate::render::skin::Skin;
use crate::render::skin::model::Mimodel;
use sf_common::lua::{LuaModMeta, ModHost, ModKind, ModRuntime, validate_relative_path};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Datos de piel de un mod: modelo y texturas por clave lógica.
#[derive(Debug, Clone)]
pub struct SkinManifest {
    pub model: String,
    /// Clave lógica (`body`, `eyes`, `eyes_closed`, ...) → ruta relativa.
    pub textures: BTreeMap<String, String>,
}

/// Un mod encontrado en `mods/`, válido o no.
#[derive(Debug, Clone)]
pub struct ModEntry {
    /// Nombre de la carpeta dentro de `mods/`.
    pub folder: String,
    /// Ruta absoluta a la carpeta del mod.
    pub dir: PathBuf,
    /// Datos de piel si el `mod.lua` declara modelo y textura `body`.
    pub manifest: Option<SkinManifest>,
    /// Manifiesto y comportamiento leídos de `mod.lua`.
    pub lua: Option<LuaModMeta>,
    /// Motivo por el que el mod no se puede usar; `None` si es válido.
    pub error: Option<String>,
}

impl ModEntry {
    pub fn is_valid(&self) -> bool {
        self.error.is_none()
    }

    pub fn id(&self) -> Option<&str> {
        self.lua.as_ref().map(|lua| lua.id.as_str())
    }

    pub fn name(&self) -> &str {
        self.lua
            .as_ref()
            .map(|lua| lua.name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(self.folder.as_str())
    }

    /// Tipo declarado en `mod.lua`.
    pub fn kind(&self) -> ModKind {
        self.lua.as_ref().map(|lua| lua.kind).unwrap_or_default()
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
        self.mods.iter().find(|entry| entry.id() == Some(id))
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

/// Resultado de cargar una entrada concreta del catálogo: su piel y sus
/// scripts. La selección guardada al arrancar se resuelve con
/// [`load_selected_textures`] y [`load_selected_scripts`].
pub struct LoadedSkin {
    pub skin: Option<Skin>,
    /// Intérprete del `mod.lua` activo. Puede existir sin piel (addon) o
    /// convivir con ella en los mods mixtos.
    pub runtime: Option<ModRuntime>,
    pub active_id: Option<String>,
}

impl SkinManifest {
    /// Proyecta el manifiesto Lua al cargador de pieles. Los addons sin
    /// modelo o sin textura `body` no generan `SkinManifest`.
    fn from_lua(meta: &LuaModMeta) -> Option<Self> {
        if !meta.is_skin() {
            return None;
        }
        Some(Self {
            model: meta.model.clone()?,
            textures: meta.textures.clone(),
        })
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
/// trabajo. `SF_MODS_DIR` permite apuntar a otra carpeta (útil en pruebas y
/// servidores instalados). Devuelve la primera ruta que exista.
fn find_mods_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SF_MODS_DIR") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
        log::warn!(
            "SF_MODS_DIR={} no es una carpeta; se busca mods/ junto al ejecutable",
            path.display()
        );
    }
    let exe_mods = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("mods")));
    let cwd_mods = std::env::current_dir().ok().map(|p| p.join("mods"));
    exe_mods.into_iter().chain(cwd_mods).find(|p| p.is_dir())
}

/// Escanea la carpeta `mods/` del juego. En Android añade la carpeta
/// compartida `Strike Fire/mods` del almacenamiento externo (si está
/// disponible), para que los mods se puedan copiar desde un PC.
pub fn scan_mods() -> ModCatalog {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = find_mods_dir() {
        dirs.push(dir);
    }
    #[cfg(target_os = "android")]
    if let Some(dir) = crate::platform::android::shared_mods_dir() {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    scan_dirs(&dirs)
}

/// Escanea una carpeta concreta. Se usa también en los tests.
#[cfg(test)]
fn scan_mods_in(mods_dir: &Path) -> ModCatalog {
    scan_dirs(&[mods_dir.to_path_buf()])
}

/// Escanea varias carpetas de mods y combina el resultado. El dedup de ids
/// es global: si la misma carpeta aparece en dos orígenes, gana la primera.
fn scan_dirs(mods_dirs: &[PathBuf]) -> ModCatalog {
    let mut mods = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for mods_dir in mods_dirs {
        let read_dir = match std::fs::read_dir(mods_dir) {
            Ok(read_dir) => read_dir,
            Err(e) => {
                errors.push(format!("no se pudo leer {}: {e}", mods_dir.display()));
                continue;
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

        for dir in dirs {
            let folder = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "mod".to_string());
            let lua_path = dir.join(sf_common::lua::MOD_FILE);
            if !lua_path.is_file() {
                mods.push(ModEntry {
                    folder,
                    dir,
                    manifest: None,
                    lua: None,
                    error: Some("falta mod.lua".to_string()),
                });
                continue;
            }
            match LuaModMeta::read(&dir) {
                Ok(meta) => {
                    let error = validate_lua_manifest(&dir, &meta).err();
                    let manifest = SkinManifest::from_lua(&meta);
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
        }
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

    ModCatalog {
        mods,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    }
}

/// Valida un manifiesto `mod.lua`. Los addons no necesitan modelo; las
/// pieles y los mods mixtos sí, y la textura `body` debe existir. El resto de
/// texturas son opcionales: si faltan, el render usa `body` y avisa.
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
    if meta.model.is_some() && !meta.textures.contains_key("body") {
        return Err("falta la textura lógica 'body'".to_string());
    }
    if meta.model.is_none() && meta.textures.contains_key("body") {
        return Err("hay textura 'body' pero falta model".to_string());
    }
    if meta.kind != ModKind::Addon && !meta.is_skin() {
        return Err("faltan model y textura 'body' para una piel o mod mixto".to_string());
    }
    for (key, path) in &meta.textures {
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(format!("clave de textura inválida: '{key}'"));
        }
        validate_relative_path(path).map_err(|e| format!("textura '{key}': {e}"))?;
        if key == "body" {
            if !mod_dir.join(path).is_file() {
                return Err(format!("textura body no encontrada: {path}"));
            }
        } else if !mod_dir.join(path).is_file() {
            log::warn!(
                "mod {}: falta la textura '{}' ({}), se usará body",
                meta.id,
                key,
                path
            );
        }
    }
    if let Some(model) = &meta.model {
        validate_relative_path(model).map_err(|e| format!("modelo: {e}"))?;
        let model_path = mod_dir.join(model);
        if !model_path.is_file() {
            return Err(format!("modelo no encontrado: {model}"));
        }
        let model_data = std::fs::read_to_string(&model_path)
            .map_err(|e| format!("no se pudo leer {model}: {e}"))?;
        serde_json::from_str::<Mimodel>(&model_data)
            .map_err(|e| format!("modelo inválido ({model}): {e}"))?;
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
    })
}

/// Piel resuelta al arrancar, separada de los scripts para que la pantalla
/// de carga pueda mostrar las etapas «texturas» y «scripts Lua» por
/// separado. Si la selección guardada ya no existe o falla, se usa la piel
/// procedimental y se devuelve un aviso para la UI.
pub struct SelectedTextures {
    pub skin: Option<Skin>,
    pub active_id: Option<String>,
    pub warning: Option<String>,
    /// Mod del que faltan por cargar sus scripts (`mod.lua`); se pasa a
    /// [`load_selected_scripts`] en la etapa siguiente.
    pub scripts_id: Option<String>,
}

/// Carga solo la parte gráfica de la selección guardada (etapa «texturas»).
/// Los scripts se piden aparte con [`load_selected_scripts`].
///
/// - Campo ausente (`None`): comportamiento histórico, primer mod válido cuya
///   piel se pueda cargar; si no hay ninguno, piel procedimental.
/// - `Some("")`: piel procedimental.
/// - `Some(id)`: ese mod; si ya no existe o falla, piel procedimental y aviso.
pub fn load_selected_textures(
    gl: &glow::Context,
    catalog: &ModCatalog,
    saved: Option<&str>,
) -> SelectedTextures {
    match saved {
        None => {
            let mut errors = Vec::new();
            for entry in catalog
                .mods
                .iter()
                .filter(|entry| entry.is_valid() && entry.has_skin())
            {
                match load_entry_skin(gl, entry) {
                    Ok(skin) => {
                        return SelectedTextures {
                            skin,
                            active_id: entry.id().map(str::to_string),
                            warning: None,
                            scripts_id: scripts_id(entry),
                        };
                    }
                    Err(e) => errors.push(format!("{}: {e}", entry.name())),
                }
            }
            let warning = if errors.is_empty() {
                None
            } else {
                Some(format!("Ningún mod se pudo cargar: {}", errors.join("; ")))
            };
            SelectedTextures {
                skin: None,
                active_id: None,
                warning,
                scripts_id: None,
            }
        }
        Some("") => SelectedTextures {
            skin: None,
            active_id: None,
            warning: None,
            scripts_id: None,
        },
        Some(id) => {
            if let Some(entry) = catalog.find(id) {
                match load_entry_skin(gl, entry) {
                    Ok(skin) => SelectedTextures {
                        skin,
                        active_id: entry.id().map(str::to_string),
                        warning: None,
                        scripts_id: scripts_id(entry),
                    },
                    Err(e) => SelectedTextures {
                        skin: None,
                        active_id: None,
                        warning: Some(format!("No se pudo cargar '{}': {e}", entry.name())),
                        scripts_id: None,
                    },
                }
            } else if let Some(entry) = catalog.find_any(id) {
                let reason = entry
                    .error
                    .clone()
                    .unwrap_or_else(|| "mod no válido".to_string());
                SelectedTextures {
                    skin: None,
                    active_id: None,
                    warning: Some(format!(
                        "El mod guardado '{}' no es válido: {reason}",
                        entry.name()
                    )),
                    scripts_id: None,
                }
            } else {
                SelectedTextures {
                    skin: None,
                    active_id: None,
                    warning: Some(format!("El mod guardado '{id}' ya no está en mods/.")),
                    scripts_id: None,
                }
            }
        }
    }
}

/// Carga el intérprete del `mod.lua` del mod elegido en
/// [`load_selected_textures`] (etapa «scripts Lua»). Devuelve `None` si el
/// mod no tiene scripts o si el intérprete falla: la piel ya está cargada y
/// un `mod.lua` roto no debe tirar abajo el resto de la carga (el motivo se
/// deja en el log).
pub fn load_selected_scripts(catalog: &ModCatalog, id: Option<&str>) -> Option<ModRuntime> {
    let id = id?;
    let entry = catalog.find(id)?;
    if !entry.has_scripts() {
        return None;
    }
    match load_runtime(entry, ModHost::Client) {
        Ok(runtime) => Some(runtime),
        Err(err) => {
            log::error!(
                "no se pudieron cargar los scripts de '{}': {err}",
                entry.name()
            );
            None
        }
    }
}

/// Carga la piel de una entrada sin tocar sus scripts. Un addon sin piel
/// (`Ok(None)`) no es un error: puede llevar scripts y nada más.
fn load_entry_skin(gl: &glow::Context, entry: &ModEntry) -> Result<Option<Skin>, String> {
    if let Some(error) = &entry.error {
        return Err(error.clone());
    }
    if entry.has_skin() {
        load_skin(gl, entry).map(Some)
    } else {
        Ok(None)
    }
}

/// Id del mod si declara scripts que convenga cargar en la etapa siguiente.
fn scripts_id(entry: &ModEntry) -> Option<String> {
    if entry.has_scripts() {
        entry.id().map(str::to_string)
    } else {
        None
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
            "texture": "cuerpo.png",
            "texture_size": [64, 64],
            "parts": []
        }"#
    }

    fn write_lua_manifest(dir: &Path, id: &str, model: bool) {
        let skin = if model {
            r#"
    kind = "both",
    model = "model.mimodel",
    textures = { body = "cuerpo.png", eyes = "ojos.png", eyes_closed = "ojos_cerrados.png" },
"#
        } else {
            r#"
    kind = "addon",
"#
        };
        let lua = format!(
            r#"
mod = {{
    id = "{id}",
    name = "{id}",
    description = "prueba",
    version = "1.0.0",
{skin}
    client = true,
    server = false,
}}
"#
        );
        fs::write(dir.join("mod.lua"), lua).expect("escribe mod.lua");
    }

    fn make_mod(root: &Path, folder: &str, id: &str, model_valid: bool) {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).expect("crea mod");
        write_lua_manifest(&dir, id, true);
        if model_valid {
            fs::write(dir.join("model.mimodel"), valid_model_json()).expect("escribe modelo");
        }
        fs::write(dir.join("cuerpo.png"), b"png").expect("escribe textura");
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
        assert_eq!(
            bueno
                .manifest
                .as_ref()
                .and_then(|m| m.textures.get("body"))
                .map(String::as_str),
            Some("cuerpo.png")
        );

        let roto = catalog.find_any("roto").expect("mod listado");
        assert!(roto.error.as_deref().unwrap_or("").contains("modelo"));

        let sin_manifest = catalog
            .mods
            .iter()
            .find(|entry| entry.folder == "sin_manifest")
            .expect("mod sin manifiesto");
        assert!(!sin_manifest.is_valid());
        assert!(sin_manifest.manifest.is_none());
        assert!(
            sin_manifest
                .error
                .as_deref()
                .unwrap_or("")
                .contains("mod.lua")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn el_manifiesto_lua_define_metadatos_y_texturas() {
        let root = temp_dir("metadatos");
        make_mod(&root, "mod", "nuevo", true);

        let catalog = scan_mods_in(&root);
        let entry = catalog.find("nuevo").expect("mod válido");
        assert!(entry.is_valid());
        assert_eq!(entry.name(), "nuevo");
        assert_eq!(
            entry.lua.as_ref().map(|lua| lua.version.as_str()),
            Some("1.0.0")
        );
        assert_eq!(entry.kind(), ModKind::Both);
        let manifest = entry.manifest.as_ref().expect("piel");
        assert_eq!(manifest.model, "model.mimodel");
        assert_eq!(
            manifest.textures.get("eyes").map(String::as_str),
            Some("ojos.png")
        );
        assert_eq!(
            manifest.textures.get("eyes_closed").map(String::as_str),
            Some("ojos_cerrados.png")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn una_textura_opcional_ausente_no_invalida_el_mod() {
        let root = temp_dir("textura_opcional");
        make_mod(&root, "mod", "opcional", true);
        // `ojos.png` y `ojos_cerrados.png` no se crean: deben ser opcionales.
        let catalog = scan_mods_in(&root);
        let entry = catalog.find("opcional").expect("mod válido");
        assert!(entry.is_valid(), "{:?}", entry.error);
        assert!(entry.has_skin());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn el_formato_antiguo_de_texturas_se_traduce_al_mapa_nuevo() {
        let root = temp_dir("texturas_compat");
        let dir = root.join("mod");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("mod.lua"),
            r#"
mod = {
    id = "compat", name = "Compat", kind = "skin",
    model = "model.mimodel",
    texture = "cuerpo.png",
    face_textures = { ["ojos.png"] = "eyes" },
    client = true, server = false,
}
"#,
        )
        .unwrap();
        fs::write(dir.join("model.mimodel"), valid_model_json()).unwrap();
        fs::write(dir.join("cuerpo.png"), b"png").unwrap();

        let catalog = scan_mods_in(&root);
        let entry = catalog.find("compat").expect("mod válido");
        let manifest = entry.manifest.as_ref().expect("piel");
        assert_eq!(
            manifest.textures.get("body").map(String::as_str),
            Some("cuerpo.png")
        );
        assert_eq!(
            manifest.textures.get("eyes").map(String::as_str),
            Some("ojos.png")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sin_textura_body_el_mod_es_invalido() {
        let root = temp_dir("sin_body");
        let dir = root.join("mod");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("mod.lua"),
            r#"
mod = {
    id = "sin_body", name = "Sin body", kind = "skin",
    model = "model.mimodel",
    textures = { eyes = "ojos.png" },
    client = true, server = false,
}
"#,
        )
        .unwrap();
        fs::write(dir.join("model.mimodel"), valid_model_json()).unwrap();
        let catalog = scan_mods_in(&root);
        let entry = catalog.find_any("sin_body").expect("mod listado");
        assert!(
            entry.error.as_deref().unwrap_or("").contains("body"),
            "{:?}",
            entry.error
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn una_ruta_de_textura_que_escapa_invalida_el_mod() {
        let root = temp_dir("ruta_textura");
        let dir = root.join("mod");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("mod.lua"),
            r#"
mod = {
    id = "ruta", name = "Ruta", kind = "skin",
    model = "model.mimodel",
    textures = { body = "../fuera.png" },
    client = true, server = false,
}
"#,
        )
        .unwrap();
        fs::write(dir.join("model.mimodel"), valid_model_json()).unwrap();
        let catalog = scan_mods_in(&root);
        let entry = catalog.find_any("ruta").expect("mod listado");
        assert!(
            entry
                .error
                .as_deref()
                .unwrap_or("")
                .contains("no permitida"),
            "{:?}",
            entry.error
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn un_addon_sin_modelo_es_valido() {
        let root = temp_dir("addon");
        let dir = root.join("mod");
        fs::create_dir_all(&dir).unwrap();
        write_lua_manifest(&dir, "addon", false);
        let catalog = scan_mods_in(&root);
        let entry = catalog.find("addon").expect("addon válido");
        assert!(entry.is_valid(), "{:?}", entry.error);
        assert!(!entry.has_skin());
        assert_eq!(entry.kind(), ModKind::Addon);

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

    #[test]
    fn los_scripts_se_cargan_en_su_propia_etapa() {
        let root = temp_dir("scripts");
        make_mod(&root, "bueno", "bueno", true);
        make_mod(&root, "roto", "roto", false);
        let catalog = scan_mods_in(&root);

        // La etapa «scripts Lua» pide el intérprete del mod elegido en la
        // etapa de texturas.
        assert!(load_selected_scripts(&catalog, Some("bueno")).is_some());
        // Un mod roto no tira abajo el resto de la carga: no hay runtime y
        // el motivo se deja en el log.
        assert!(load_selected_scripts(&catalog, Some("roto")).is_none());
        // Ids inexistentes o selección desactivada no cargan nada.
        assert!(load_selected_scripts(&catalog, Some("fantasma")).is_none());
        assert!(load_selected_scripts(&catalog, None).is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
