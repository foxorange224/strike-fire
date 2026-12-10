//! Intérprete Lua mínimo (vía `mlua`) para ejecutar scripts `.lua`.
//!
//! El runtime carga el subconjunto seguro de las std libs, define el puente
//! Lua (`print` y `sf.log`) y ejecuta cada archivo con `load` + `pcall`, de
//! modo que un error de sintaxis o una excepción en el script se convierte
//! en un [`ScriptLog`] de nivel `error` en lugar de tumbar el proceso.
//!
//! Los logs se acumulan en `sf_logs` y se pueden drenar con
//! [`ScriptRuntime::take_logs`]. Los scripts típicos son:
//!
//! ```lua
//! print("hola desde el script")
//! sf.log("warn", "atención")
//! sf.chat("mensaje que se ve en el chat")
//! ```

use std::path::{Path, PathBuf};

use mlua::Lua;

use crate::script::{ScriptLog, ScriptLogLevel};

/// Puente Lua: `print` y `sf.log` acumulan entradas en `sf_logs`.
const PRELUDE: &str = r##"
sf = {}
sf_logs = {}
function sf.log(level, message)
  message = tostring(message)
  table.insert(sf_logs, level .. "\t" .. message)
end
function sf.chat(message) sf.log("info", message) end
function print(...)
  local n = select("#", ...)
  local parts = {}
  for i = 1, n do parts[i] = tostring(select(i, ...)) end
  sf.log("info", table.concat(parts, " "))
end
function sf._drain()
  local out = {}
  for i, v in ipairs(sf_logs) do out[i] = v end
  sf_logs = {}
  return table.concat(out, "\n")
end
"##;

/// Ejecuta un script de archivo protegido por `pcall`. Un error de sintaxis
/// (`load` devuelve nil + mensaje) o una excepción en el chunk se registra
/// como un log de nivel `error` con el nombre del archivo.
const WRAPPER: &str = r##"
local f, err = load(script_source)
if not f then
  sf.log("error", script_name .. ": " .. tostring(err))
  return
end
local ok, err = pcall(f)
if not ok then
  local msg = tostring(err)
  if type(debug) == "table" and debug.traceback then
    msg = debug.traceback(msg, 2)
  end
  sf.log("error", script_name .. ": " .. msg)
end
"##;

/// Intérprete Lua con el puente `sf`/`print` ya instalado.
pub struct ScriptRuntime {
    lua: Lua,
}

impl Default for ScriptRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptRuntime {
    /// Crea un runtime con el puente Lua listo (`sf`, `print`, `sf_logs`).
    pub fn new() -> Self {
        let lua = Lua::new();
        if let Err(err) = lua.load(PRELUDE).exec() {
            eprintln!("no se pudo instalar el puente Lua: {err}");
        }
        Self { lua }
    }

    /// Lee un archivo `.lua`, lo ejecuta protegido y devuelve los logs que
    /// produjo (de este archivo solamente).
    pub fn load_path(&mut self, path: &Path) -> Result<Vec<ScriptLog>, String> {
        let source =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.display().to_string();
        self.lua
            .globals()
            .set("script_source", source)
            .map_err(|e| format!("script_source: {e}"))?;
        self.lua
            .globals()
            .set("script_name", name.clone())
            .map_err(|e| format!("script_name: {e}"))?;
        self.lua
            .load(WRAPPER)
            .exec()
            .map_err(|e| format!("{name}: {e}"))?;
        Ok(self.drain_logs_with(name))
    }

    /// Carga todos los `*.lua` de un directorio (orden alfabético) y devuelve
    /// los logs de todos ellos. Un directorio ausente no es error.
    pub fn load_dir(&mut self, dir: &Path) -> Result<Vec<ScriptLog>, String> {
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "lua"))
            .collect();
        paths.sort();
        let mut logs = Vec::new();
        for path in paths {
            logs.extend(self.load_path(&path)?);
        }
        Ok(logs)
    }

    /// Vacía la cola de logs acumulada y devuelve los [`ScriptLog`].
    pub fn take_logs(&mut self) -> Vec<ScriptLog> {
        let drained: String = match self.lua.load("return sf._drain()").eval() {
            Ok(value) => value,
            Err(_) => return Vec::new(),
        };
        parse_logs(&drained)
    }

    /// Drena los logs acumulados asignandoles el `source` dado.
    fn drain_logs_with(&mut self, source: String) -> Vec<ScriptLog> {
        let drained: String = match self.lua.load("return sf._drain()").eval() {
            Ok(value) => value,
            Err(_) => return Vec::new(),
        };
        let mut logs = parse_logs(&drained);
        for log in &mut logs {
            log.source = source.clone();
        }
        logs
    }
}

/// Convierte el texto drenado (`"level\tmensaje"`) en [`ScriptLog`].
fn parse_logs(drained: &str) -> Vec<ScriptLog> {
    let mut out = Vec::new();
    for line in drained.split('\n') {
        if line.is_empty() {
            continue;
        }
        let Some((level, message)) = line.split_once('\t') else {
            continue;
        };
        let level = match level {
            "warn" => ScriptLogLevel::Warn,
            "error" => ScriptLogLevel::Error,
            _ => ScriptLogLevel::Info,
        };
        out.push(ScriptLog::new(level, "lua", message.to_string()));
    }
    out
}

// ===========================================================================
// Mods (`mod.lua`): manifiesto + comportamiento
// ===========================================================================
//
// Un mod puede ser una piel, un addon o ambas cosas. `mod.lua` es el
// manifiesto principal y sustituye a `skin.json`; este último se sigue
// aceptando como compatibilidad. El manifiesto declara permisos y hooks:
//
// ```lua
// mod = {
//   id = "mi_mod", name = "Mi mod", version = "1.0.0",
//   kind = "both",             -- "skin" | "addon" | "both"
//   model = "modelo.mimodel", texture = "textura.png",
//   permissions = { "skin.animate", "camera", "player.read" },
//   client = true, server = false,
// }
// function mod.on_animate(state) ... end
// function mod.on_camera(state) ... end
// function mod.on_blink(state) ... end
// function mod.on_server_tick(state) ... end
// ```
//
// El cliente solo recibe permisos cosméticos y de lectura; el servidor es la
// única autoridad que puede solicitar cambios de mundo (`world.write`). Las
// funciones `sf.*` acumulan acciones que el anfitrión aplica tras el hook.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use glam::Vec3;
use mlua::{Table, Value};

/// Nombre del manifiesto Lua dentro de cada carpeta de mod.
pub const MOD_FILE: &str = "mod.lua";

/// Dónde se ejecuta el mod. El servidor tiene autoridad sobre el mundo; el
/// cliente solo puede producir efectos visuales.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModHost {
    Client,
    Server,
}

/// Tipo de mod. Si el manifiesto no lo declara se deduce de sus archivos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModKind {
    /// Addon sin piel: solo comportamiento.
    #[default]
    Addon,
    /// Solo piel, sin hooks propios.
    Skin,
    /// Piel y comportamiento.
    Both,
}

impl ModKind {
    pub fn label(self) -> &'static str {
        match self {
            ModKind::Addon => "Addon",
            ModKind::Skin => "Piel",
            ModKind::Both => "Piel + addon",
        }
    }
}

/// Manifiesto leído de `mod.lua`.
#[derive(Debug, Clone, Default)]
pub struct LuaModMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: Option<String>,
    pub license: Option<String>,
    pub kind: ModKind,
    pub model: Option<String>,
    pub texture: Option<String>,
    pub texture_size: [i32; 2],
    pub face_textures: BTreeMap<String, String>,
    pub permissions: Vec<String>,
    /// El mod puede ejecutarse en el cliente/servidor. El servidor decide si
    /// ejecuta addons de solo cliente.
    pub client: bool,
    pub server: bool,
    /// Hooks declarados. Se rellenan al leer el manifiesto.
    pub has_animate: bool,
    pub has_camera: bool,
    pub has_blink: bool,
    pub has_server_tick: bool,
    pub has_server_start: bool,
}

impl LuaModMeta {
    /// Un mod es piel si declara modelo y textura.
    pub fn is_skin(&self) -> bool {
        self.model.is_some() && self.texture.is_some()
    }

    pub fn is_addon(&self) -> bool {
        self.has_animate
            || self.has_camera
            || self.has_blink
            || self.has_server_tick
            || self.has_server_start
            || !self.is_skin()
    }

    /// Lee el manifiesto sin conservar el intérprete. Se usa al escanear
    /// `mods/`; la ejecución real crea un [`ModRuntime`].
    pub fn read(dir: &Path) -> Result<Self, String> {
        let (path, source) = read_mod_file(dir)?;
        let lua = Lua::new();
        sandbox(&lua)?;
        let permissions = Rc::new(RefCell::new(HashSet::new()));
        let logs = Rc::new(RefCell::new(Vec::new()));
        let actions = Rc::new(RefCell::new(Vec::new()));
        let pose = Rc::new(RefCell::new(ModPose::default()));
        install_api(&lua, permissions, logs, actions, pose, ModHost::Client)?;
        let table = eval_mod(&lua, &source, &path)?;
        Ok(parse_meta(&table))
    }
}

/// Bloque del mundo expuesto a los scripts (solo lectura).
#[derive(Debug, Clone, Copy)]
pub struct ModBlock {
    pub min: Vec3,
    pub max: Vec3,
    pub material: &'static str,
}

/// Estado que reciben los hooks. El anfitrión lo rellena por frame/tick.
#[derive(Debug, Clone, Default)]
pub struct ModState {
    pub time: f64,
    pub dt: f32,
    pub id: u32,
    pub name: String,
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub health: f32,
    pub on_ground: bool,
    pub walk: f32,
    pub crouch: f32,
    pub slide: f32,
    pub player_count: u32,
    pub blocks: Vec<ModBlock>,
}

/// Cámara solicitada por un mod. Los valores son desplazamientos respecto a
/// la cámara normal, salvo `dist`, que se suma a la distancia de tercera
/// persona, y `fov`, que se suma al campo de visión.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub dist: f32,
    pub fov: f32,
}

/// Desplazamientos/rotaciones que un mod aplica a la pose del jugador. Las
/// rotaciones van en grados y se suman a las del rig.
#[derive(Debug, Clone, Copy)]
pub struct ModPose {
    /// Cabeza, cuerpo, brazo derecho, brazo izquierdo, pierna derecha,
    /// pierna izquierda.
    pub bones: [Vec3; 6],
    /// Desplazamiento visual respecto a los pies, en bloques.
    pub offset: Vec3,
    /// Escala visual del modelo (1.0 = normal).
    pub scale: f32,
    /// 0 = ojos abiertos, 1 = cerrados. Se combina con el parpadeo natural.
    pub blink: f32,
    pub camera: ModCamera,
}

impl Default for ModPose {
    fn default() -> Self {
        Self {
            bones: [Vec3::ZERO; 6],
            offset: Vec3::ZERO,
            scale: 1.0,
            blink: 0.0,
            camera: ModCamera::default(),
        }
    }
}

/// Acción autoritativa solicitada por un mod. El cliente nunca puede generar
/// `SetBlock`; el servidor la valida antes de aplicarla (o la ignora si el
/// mapa compartido no admite cambios en caliente).
#[derive(Debug, Clone)]
pub enum ModAction {
    Chat(String),
    /// Cambia un bloque de la colisión autoritativa. El servidor valida las
    /// coordenadas y lo difunde a los clientes.
    SetBlock {
        min: Vec3,
        max: Vec3,
        material: String,
    },
    /// Reaparece/teleporta al jugador cuyo `on_server_tick` generó la acción.
    /// Solo el servidor puede emitirla y solo si el manifiesto tiene
    /// `player.write`.
    TeleportPlayer {
        pos: Vec3,
    },
}

/// Intérprete de un `mod.lua` activo.
pub struct ModRuntime {
    lua: Lua,
    pub meta: LuaModMeta,
    permissions: Rc<RefCell<HashSet<String>>>,
    logs: Rc<RefCell<Vec<ScriptLog>>>,
    actions: Rc<RefCell<Vec<ModAction>>>,
    pose: Rc<RefCell<ModPose>>,
    source: String,
    host: ModHost,
}

impl ModRuntime {
    /// Carga y evalúa `mod.lua` para el anfitrión indicado. Los hooks no se
    /// ejecutan todavía; solo se registran.
    pub fn load(dir: &Path, host: ModHost) -> Result<Self, String> {
        let (path, source) = read_mod_file(dir)?;
        let lua = Lua::new();
        sandbox(&lua)?;
        let permissions = Rc::new(RefCell::new(HashSet::new()));
        let logs = Rc::new(RefCell::new(Vec::new()));
        let actions = Rc::new(RefCell::new(Vec::new()));
        let pose = Rc::new(RefCell::new(ModPose::default()));
        install_api(
            &lua,
            permissions.clone(),
            logs.clone(),
            actions.clone(),
            pose.clone(),
            host,
        )?;
        let table = eval_mod(&lua, &source, &path)?;
        let meta = parse_meta(&table);
        if host == ModHost::Server && !meta.server {
            return Err("el mod está marcado como solo cliente".to_string());
        }
        if host == ModHost::Client && !meta.client {
            return Err("el mod está marcado como solo servidor".to_string());
        }
        *permissions.borrow_mut() = meta.permissions.iter().cloned().collect();
        lua.set_named_registry_value("sf_mod", table)
            .map_err(|e| format!("no se pudo guardar el mod: {e}"))?;
        Ok(Self {
            lua,
            meta,
            permissions,
            logs,
            actions,
            pose,
            source: path.display().to_string(),
            host,
        })
    }

    /// Permiso declarado y concedido en este anfitrión.
    pub fn has_permission(&self, permission: &str) -> bool {
        self.permissions.borrow().contains(permission)
    }

    pub fn host(&self) -> ModHost {
        self.host
    }

    /// Llama a `on_animate` y `on_camera` y combina el resultado con las
    /// funciones `sf.skin.*` / `sf.camera.*` usadas dentro de los hooks.
    pub fn animate(&mut self, state: &ModState) -> Result<Option<ModPose>, String> {
        let animate = self.meta.has_animate && self.has_permission("skin.animate");
        let camera = self.meta.has_camera && self.has_permission("camera");
        if !animate && !camera {
            return Ok(None);
        }
        let table: Table = self
            .lua
            .named_registry_value("sf_mod")
            .map_err(|e| format!("no se pudo recuperar el mod: {e}"))?;
        *self.pose.borrow_mut() = ModPose::default();
        let state_table = self.state_table(state)?;

        if animate {
            let func: mlua::Function = table
                .get("on_animate")
                .map_err(|e| format!("on_animate: {e}"))?;
            let value: Value = func
                .call(state_table.clone())
                .map_err(|e| self.lua_error("on_animate", e))?;
            let mut pose = *self.pose.borrow();
            parse_pose(&value, &mut pose);
            *self.pose.borrow_mut() = pose;
        }
        if camera {
            let func: mlua::Function = table
                .get("on_camera")
                .map_err(|e| format!("on_camera: {e}"))?;
            let value: Value = func
                .call(state_table)
                .map_err(|e| self.lua_error("on_camera", e))?;
            let mut pose = *self.pose.borrow();
            parse_camera(&value, &mut pose.camera);
            *self.pose.borrow_mut() = pose;
        }
        Ok(Some(*self.pose.borrow()))
    }

    /// Consulta `on_blink`; devuelve 0..1 o `None` si no hay hook/permiso.
    pub fn blink(&mut self, state: &ModState) -> Result<Option<f32>, String> {
        if !self.meta.has_blink || !self.has_permission("skin.blink") {
            return Ok(None);
        }
        let table: Table = self
            .lua
            .named_registry_value("sf_mod")
            .map_err(|e| format!("no se pudo recuperar el mod: {e}"))?;
        let func: mlua::Function = table
            .get("on_blink")
            .map_err(|e| format!("on_blink: {e}"))?;
        let state_table = self.state_table(state)?;
        let value: Value = func
            .call(state_table)
            .map_err(|e| self.lua_error("on_blink", e))?;
        let returned = match value {
            Value::Number(n) => n as f32,
            Value::Table(t) => t.get::<Option<f32>>("amount").ok().flatten().unwrap_or(0.0),
            _ => 0.0,
        };
        let from_api = self.pose.borrow().blink;
        Ok(Some(returned.max(from_api).clamp(0.0, 1.0)))
    }

    /// Hook autoritativo de tick. Solo se ejecuta en el servidor. El estado
    /// corresponde al jugador actual; las acciones se aplican después.
    pub fn server_tick(&mut self, state: &ModState) -> Result<(), String> {
        if self.host != ModHost::Server || !self.meta.has_server_tick {
            return Ok(());
        }
        let table: Table = self
            .lua
            .named_registry_value("sf_mod")
            .map_err(|e| format!("no se pudo recuperar el mod: {e}"))?;
        let func: mlua::Function = table
            .get("on_server_tick")
            .map_err(|e| format!("on_server_tick: {e}"))?;
        let state_table = self.state_table(state)?;
        func.call::<()>(state_table)
            .map_err(|e| self.lua_error("on_server_tick", e))
    }

    /// Hook de arranque del servidor. Se llama una vez antes del bucle.
    pub fn server_start(&mut self, state: &ModState) -> Result<(), String> {
        if self.host != ModHost::Server || !self.meta.has_server_start {
            return Ok(());
        }
        let table: Table = self
            .lua
            .named_registry_value("sf_mod")
            .map_err(|e| format!("no se pudo recuperar el mod: {e}"))?;
        let func: mlua::Function = table
            .get("on_server_start")
            .map_err(|e| format!("on_server_start: {e}"))?;
        let state_table = self.state_table(state)?;
        func.call::<()>(state_table)
            .map_err(|e| self.lua_error("on_server_start", e))
    }

    pub fn take_logs(&mut self) -> Vec<ScriptLog> {
        std::mem::take(&mut *self.logs.borrow_mut())
    }

    pub fn take_actions(&mut self) -> Vec<ModAction> {
        std::mem::take(&mut *self.actions.borrow_mut())
    }

    fn lua_error(&self, hook: &str, error: mlua::Error) -> String {
        format!("{hook} en {}: {error}", self.source)
    }

    fn state_table(&self, state: &ModState) -> Result<Table, String> {
        let lua = &self.lua;
        let root = lua.create_table().map_err(|e| format!("state: {e}"))?;
        root.set("time", state.time).map_err(lua_err)?;
        root.set("dt", state.dt).map_err(lua_err)?;
        root.set("health", state.health).map_err(lua_err)?;
        root.set("on_ground", state.on_ground).map_err(lua_err)?;
        root.set("walk", state.walk).map_err(lua_err)?;
        root.set("crouch", state.crouch).map_err(lua_err)?;
        root.set("slide", state.slide).map_err(lua_err)?;

        let player = lua.create_table().map_err(lua_err)?;
        if self.has_permission("player.read") {
            player.set("id", state.id).map_err(lua_err)?;
            player.set("name", state.name.as_str()).map_err(lua_err)?;
            player
                .set("pos", vec3_table(lua, state.position)?)
                .map_err(lua_err)?;
            player
                .set("position", vec3_table(lua, state.position)?)
                .map_err(lua_err)?;
            player
                .set("vel", vec3_table(lua, state.velocity)?)
                .map_err(lua_err)?;
            player
                .set("velocity", vec3_table(lua, state.velocity)?)
                .map_err(lua_err)?;
            player.set("yaw", state.yaw).map_err(lua_err)?;
            player.set("pitch", state.pitch).map_err(lua_err)?;
            player.set("health", state.health).map_err(lua_err)?;
            player.set("on_ground", state.on_ground).map_err(lua_err)?;
        }
        root.set("player", player).map_err(lua_err)?;

        let world = lua.create_table().map_err(lua_err)?;
        world.set("time", state.time).map_err(lua_err)?;
        world
            .set("player_count", state.player_count)
            .map_err(lua_err)?;
        let blocks = lua.create_table().map_err(lua_err)?;
        if self.has_permission("world.read") {
            for (index, block) in state.blocks.iter().enumerate() {
                let entry = lua.create_table().map_err(lua_err)?;
                entry
                    .set("min", vec3_table(lua, block.min)?)
                    .map_err(lua_err)?;
                entry
                    .set("max", vec3_table(lua, block.max)?)
                    .map_err(lua_err)?;
                entry.set("material", block.material).map_err(lua_err)?;
                blocks.set(index + 1, entry).map_err(lua_err)?;
            }
        }
        world.set("blocks", blocks).map_err(lua_err)?;
        root.set("world", world).map_err(lua_err)?;
        Ok(root)
    }
}

fn lua_err(error: mlua::Error) -> String {
    error.to_string()
}

/// Crea el intérprete sin acceso al sistema de archivos, procesos ni red.
fn sandbox(lua: &Lua) -> Result<(), String> {
    let globals = lua.globals();
    for name in [
        "os",
        "io",
        "package",
        "debug",
        "dofile",
        "loadfile",
        "require",
        "load",
        "collectgarbage",
    ] {
        globals
            .set(name, Value::Nil)
            .map_err(|e| format!("sandbox {name}: {e}"))?;
    }
    Ok(())
}

fn install_api(
    lua: &Lua,
    permissions: Rc<RefCell<HashSet<String>>>,
    logs: Rc<RefCell<Vec<ScriptLog>>>,
    actions: Rc<RefCell<Vec<ModAction>>>,
    pose: Rc<RefCell<ModPose>>,
    host: ModHost,
) -> Result<(), String> {
    let sf = lua.create_table().map_err(lua_err)?;

    // --- Log: `sf.log("warn", "texto")`, `sf.log.warn("texto")` y `print`. ---
    let log_table = lua.create_table().map_err(lua_err)?;
    {
        let logs_write = logs.clone();
        let write = lua
            .create_function(move |_, (level, message): (String, String)| {
                let level = match level.as_str() {
                    "warn" | "aviso" => ScriptLogLevel::Warn,
                    "error" => ScriptLogLevel::Error,
                    _ => ScriptLogLevel::Info,
                };
                logs_write
                    .borrow_mut()
                    .push(ScriptLog::new(level, "mod.lua", message));
                Ok(())
            })
            .map_err(lua_err)?;
        log_table.set("write", write.clone()).map_err(lua_err)?;

        let logs_call = logs.clone();
        let call = lua
            .create_function(
                move |_, (_table, level, message): (Table, String, Option<String>)| {
                    let (level, message) = match message {
                        Some(message) => (level, message),
                        None => ("info".to_string(), level),
                    };
                    let level = match level.as_str() {
                        "warn" | "aviso" => ScriptLogLevel::Warn,
                        "error" => ScriptLogLevel::Error,
                        _ => ScriptLogLevel::Info,
                    };
                    logs_call
                        .borrow_mut()
                        .push(ScriptLog::new(level, "mod.lua", message));
                    Ok(())
                },
            )
            .map_err(lua_err)?;
        let metatable = lua.create_table().map_err(lua_err)?;
        metatable.set("__call", call).map_err(lua_err)?;
        log_table.set_metatable(Some(metatable)).map_err(lua_err)?;

        let logs_info = logs.clone();
        let info = lua
            .create_function(move |_, message: String| {
                logs_info.borrow_mut().push(ScriptLog::new(
                    ScriptLogLevel::Info,
                    "mod.lua",
                    message,
                ));
                Ok(())
            })
            .map_err(lua_err)?;
        log_table.set("info", info).map_err(lua_err)?;

        let logs_warn = logs.clone();
        let warn = lua
            .create_function(move |_, message: String| {
                logs_warn.borrow_mut().push(ScriptLog::new(
                    ScriptLogLevel::Warn,
                    "mod.lua",
                    message,
                ));
                Ok(())
            })
            .map_err(lua_err)?;
        log_table.set("warn", warn).map_err(lua_err)?;

        let logs_error = logs.clone();
        let error = lua
            .create_function(move |_, message: String| {
                logs_error.borrow_mut().push(ScriptLog::new(
                    ScriptLogLevel::Error,
                    "mod.lua",
                    message,
                ));
                Ok(())
            })
            .map_err(lua_err)?;
        log_table.set("error", error).map_err(lua_err)?;

        // `print` también acaba en el log del servidor/cliente, no en stdout.
        let logs_print = logs;
        let print = lua
            .create_function(move |lua, values: mlua::MultiValue| {
                let mut parts = Vec::with_capacity(values.len());
                for value in values {
                    let text = lua
                        .coerce_string(value)?
                        .map(|s| s.to_string_lossy())
                        .unwrap_or_default();
                    parts.push(text);
                }
                logs_print.borrow_mut().push(ScriptLog::new(
                    ScriptLogLevel::Info,
                    "mod.lua",
                    parts.join(" "),
                ));
                Ok(())
            })
            .map_err(lua_err)?;
        lua.globals().set("print", print).map_err(lua_err)?;
    }
    sf.set("log", log_table).map_err(lua_err)?;

    // --- Chat: callable y con métodos. ---
    let chat_table = lua.create_table().map_err(lua_err)?;
    {
        let actions_send = actions.clone();
        let permissions_send = permissions.clone();
        let send = lua
            .create_function(move |_, message: String| {
                if !permissions_send.borrow().contains("chat") {
                    return Ok(false);
                }
                let clean = crate::chat::sanitize_chat(&message).unwrap_or_default();
                if clean.is_empty() {
                    return Ok(false);
                }
                actions_send.borrow_mut().push(ModAction::Chat(clean));
                Ok(true)
            })
            .map_err(lua_err)?;
        chat_table.set("send", send.clone()).map_err(lua_err)?;
        chat_table.set("say", send).map_err(lua_err)?;

        let actions_call = actions.clone();
        let permissions_call = permissions.clone();
        let call = lua
            .create_function(move |_, (_table, message): (Table, String)| {
                if !permissions_call.borrow().contains("chat") {
                    return Ok(false);
                }
                let clean = crate::chat::sanitize_chat(&message).unwrap_or_default();
                if clean.is_empty() {
                    return Ok(false);
                }
                actions_call.borrow_mut().push(ModAction::Chat(clean));
                Ok(true)
            })
            .map_err(lua_err)?;
        let metatable = lua.create_table().map_err(lua_err)?;
        metatable.set("__call", call).map_err(lua_err)?;
        chat_table.set_metatable(Some(metatable)).map_err(lua_err)?;
    }
    sf.set("chat", chat_table).map_err(lua_err)?;

    // --- Permisos. ---
    {
        let permissions = permissions.clone();
        let check = lua
            .create_function(move |_, name: String| Ok(permissions.borrow().contains(&name)))
            .map_err(lua_err)?;
        sf.set("permission", check.clone()).map_err(lua_err)?;
        sf.set("has_permission", check).map_err(lua_err)?;
    }

    // --- Utilidades y matemáticas. ---
    let vec = lua
        .create_function(|lua, (x, y, z): (f64, f64, f64)| {
            let table = lua.create_table()?;
            table.set("x", x)?;
            table.set("y", y)?;
            table.set("z", z)?;
            Ok(table)
        })
        .map_err(lua_err)?;
    sf.set("vec3", vec.clone()).map_err(lua_err)?;

    let clamp = lua
        .create_function(|_, (value, min, max): (f64, f64, f64)| Ok(value.clamp(min, max)))
        .map_err(lua_err)?;
    sf.set("clamp", clamp.clone()).map_err(lua_err)?;

    let lerp = lua
        .create_function(|_, (a, b, t): (f64, f64, f64)| Ok(a + (b - a) * t))
        .map_err(lua_err)?;
    sf.set("lerp", lerp.clone()).map_err(lua_err)?;

    let round = lua
        .create_function(|_, value: f64| Ok(value.round()))
        .map_err(lua_err)?;
    sf.set("round", round.clone()).map_err(lua_err)?;

    let math = lua.create_table().map_err(lua_err)?;
    math.set("vec3", vec).map_err(lua_err)?;
    math.set("clamp", clamp).map_err(lua_err)?;
    math.set("lerp", lerp).map_err(lua_err)?;
    math.set("round", round).map_err(lua_err)?;
    math.set(
        "sin",
        lua.create_function(|_, value: f64| Ok(value.sin()))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "cos",
        lua.create_function(|_, value: f64| Ok(value.cos()))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "sqrt",
        lua.create_function(|_, value: f64| Ok(value.max(0.0).sqrt()))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "abs",
        lua.create_function(|_, value: f64| Ok(value.abs()))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "min",
        lua.create_function(|_, (a, b): (f64, f64)| Ok(a.min(b)))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "max",
        lua.create_function(|_, (a, b): (f64, f64)| Ok(a.max(b)))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "rad",
        lua.create_function(|_, value: f64| Ok(value.to_radians()))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    math.set(
        "deg",
        lua.create_function(|_, value: f64| Ok(value.to_degrees()))
            .map_err(lua_err)?,
    )
    .map_err(lua_err)?;
    sf.set("math", math).map_err(lua_err)?;

    // --- Piel: huesos, desplazamiento, escala y parpadeo. ---
    let skin = lua.create_table().map_err(lua_err)?;
    {
        let pose_bone = pose.clone();
        let permissions_bone = permissions.clone();
        let bone = lua
            .create_function(move |_, (name, value): (String, Value)| {
                if !permissions_bone.borrow().contains("skin.animate") {
                    return Ok(false);
                }
                let Some(index) = bone_index(&name) else {
                    return Ok(false);
                };
                let Some(rotation) = parse_vec3(&value) else {
                    return Ok(false);
                };
                pose_bone.borrow_mut().bones[index] += rotation;
                Ok(true)
            })
            .map_err(lua_err)?;
        skin.set("bone", bone).map_err(lua_err)?;

        let pose_offset = pose.clone();
        let permissions_offset = permissions.clone();
        let offset = lua
            .create_function(move |_, value: Value| {
                if !permissions_offset.borrow().contains("skin.animate") {
                    return Ok(false);
                }
                let Some(offset) = parse_vec3(&value) else {
                    return Ok(false);
                };
                pose_offset.borrow_mut().offset = offset;
                Ok(true)
            })
            .map_err(lua_err)?;
        skin.set("offset", offset.clone()).map_err(lua_err)?;

        let pose_scale = pose.clone();
        let permissions_scale = permissions.clone();
        let scale = lua
            .create_function(move |_, value: f64| {
                if !permissions_scale.borrow().contains("skin.animate") {
                    return Ok(false);
                }
                pose_scale.borrow_mut().scale = (value as f32).clamp(0.2, 4.0);
                Ok(true)
            })
            .map_err(lua_err)?;
        skin.set("scale", scale).map_err(lua_err)?;

        let pose_blink = pose.clone();
        let permissions_blink = permissions.clone();
        let blink = lua
            .create_function(move |_, value: f64| {
                if !permissions_blink.borrow().contains("skin.blink") {
                    return Ok(false);
                }
                pose_blink.borrow_mut().blink = (value as f32).clamp(0.0, 1.0);
                Ok(true)
            })
            .map_err(lua_err)?;
        skin.set("blink", blink).map_err(lua_err)?;
    }
    sf.set("skin", skin).map_err(lua_err)?;

    // --- Jugador: offset cosmético y teleport autoritativo. ---
    let player = lua.create_table().map_err(lua_err)?;
    {
        let pose_player = pose.clone();
        let permissions_player = permissions.clone();
        let offset = lua
            .create_function(move |_, value: Value| {
                if !permissions_player.borrow().contains("skin.animate") {
                    return Ok(false);
                }
                let Some(offset) = parse_vec3(&value) else {
                    return Ok(false);
                };
                pose_player.borrow_mut().offset = offset;
                Ok(true)
            })
            .map_err(lua_err)?;
        player.set("offset", offset).map_err(lua_err)?;

        let actions_player = actions.clone();
        let permissions_teleport = permissions.clone();
        let teleport = lua
            .create_function(move |_, (x, y, z): (f64, f64, f64)| {
                if host != ModHost::Server
                    || !permissions_teleport.borrow().contains("player.write")
                {
                    return Ok(false);
                }
                let pos = Vec3::new(x as f32, y as f32, z as f32);
                if !pos.is_finite() {
                    return Ok(false);
                }
                actions_player
                    .borrow_mut()
                    .push(ModAction::TeleportPlayer { pos });
                Ok(true)
            })
            .map_err(lua_err)?;
        player.set("teleport", teleport.clone()).map_err(lua_err)?;
        player.set("set_position", teleport).map_err(lua_err)?;
    }
    sf.set("player", player).map_err(lua_err)?;

    // --- Cámara. ---
    let camera = lua.create_table().map_err(lua_err)?;
    {
        let pose_camera = pose.clone();
        let permissions_camera = permissions.clone();

        let pose_set = pose_camera.clone();
        let permissions_set = permissions_camera.clone();
        let set = lua
            .create_function(move |_, table: Table| {
                if !permissions_set.borrow().contains("camera") {
                    return Ok(false);
                }
                let mut pose = pose_set.borrow_mut();
                parse_camera_table(&table, &mut pose.camera);
                Ok(true)
            })
            .map_err(lua_err)?;
        camera.set("set", set).map_err(lua_err)?;

        let pose_yaw = pose_camera.clone();
        let permissions_yaw = permissions_camera.clone();
        let yaw = lua
            .create_function(move |_, value: f64| {
                if !permissions_yaw.borrow().contains("camera") {
                    return Ok(false);
                }
                pose_yaw.borrow_mut().camera.yaw = value as f32;
                Ok(true)
            })
            .map_err(lua_err)?;
        camera.set("yaw", yaw).map_err(lua_err)?;

        let pose_pitch = pose_camera.clone();
        let permissions_pitch = permissions_camera.clone();
        let pitch = lua
            .create_function(move |_, value: f64| {
                if !permissions_pitch.borrow().contains("camera") {
                    return Ok(false);
                }
                pose_pitch.borrow_mut().camera.pitch = value as f32;
                Ok(true)
            })
            .map_err(lua_err)?;
        camera.set("pitch", pitch).map_err(lua_err)?;

        let pose_roll = pose_camera.clone();
        let permissions_roll = permissions_camera.clone();
        let roll = lua
            .create_function(move |_, value: f64| {
                if !permissions_roll.borrow().contains("camera") {
                    return Ok(false);
                }
                pose_roll.borrow_mut().camera.roll = value as f32;
                Ok(true)
            })
            .map_err(lua_err)?;
        camera.set("roll", roll).map_err(lua_err)?;

        let pose_fov = pose_camera.clone();
        let permissions_fov = permissions_camera.clone();
        let fov = lua
            .create_function(move |_, value: f64| {
                if !permissions_fov.borrow().contains("camera") {
                    return Ok(false);
                }
                pose_fov.borrow_mut().camera.fov = value as f32;
                Ok(true)
            })
            .map_err(lua_err)?;
        camera.set("fov", fov).map_err(lua_err)?;

        let dist = lua
            .create_function(move |_, value: f64| {
                if !permissions_camera.borrow().contains("camera") {
                    return Ok(false);
                }
                pose_camera.borrow_mut().camera.dist = value as f32;
                Ok(true)
            })
            .map_err(lua_err)?;
        camera.set("dist", dist).map_err(lua_err)?;
    }
    sf.set("camera", camera).map_err(lua_err)?;

    // --- Mundo (solo lectura vía state; escritura solo servidor). ---
    {
        let world = lua.create_table().map_err(lua_err)?;
        let set_block = lua
            .create_function(move |_, (x, y, z, material): (f64, f64, f64, String)| {
                if host != ModHost::Server || !permissions.borrow().contains("world.write") {
                    return Ok(false);
                }
                let min = Vec3::new(x as f32, y as f32, z as f32);
                if !min.is_finite() {
                    return Ok(false);
                }
                actions.borrow_mut().push(ModAction::SetBlock {
                    min,
                    max: min + Vec3::ONE,
                    material,
                });
                Ok(true)
            })
            .map_err(lua_err)?;
        world.set("set_block", set_block).map_err(lua_err)?;
        sf.set("world", world).map_err(lua_err)?;
    }

    lua.globals().set("sf", sf).map_err(lua_err)?;
    Ok(())
}

/// Índice de hueso por nombre (español o inglés).
fn bone_index(name: &str) -> Option<usize> {
    match name.to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
        "body" | "cuerpo" | "torso" => Some(0),
        "head" | "cabeza" => Some(1),
        "right_arm" | "brazo_derecho" | "arm_right" => Some(2),
        "left_arm" | "brazo_izquierdo" | "arm_left" => Some(3),
        "right_leg" | "pierna_derecha" | "leg_right" => Some(4),
        "left_leg" | "pierna_izquierda" | "leg_left" => Some(5),
        _ => None,
    }
}

fn read_mod_file(dir: &Path) -> Result<(PathBuf, String), String> {
    let path = dir.join(MOD_FILE);
    let source = std::fs::read_to_string(&path)
        .map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
    Ok((path, source))
}

fn eval_mod(lua: &Lua, source: &str, path: &Path) -> Result<Table, String> {
    let name = path.display().to_string();
    let returned: Value = lua
        .load(source)
        .set_name(name.clone())
        .eval()
        .map_err(|e| format!("{name}: {e}"))?;
    let globals = lua.globals();
    let table = match globals.get::<Table>("mod") {
        Ok(table) => table,
        Err(_) => match returned {
            Value::Table(table) => {
                globals
                    .set("mod", table.clone())
                    .map_err(|e| format!("mod: {e}"))?;
                table
            }
            _ => {
                return Err(format!(
                    "{name} no define la tabla global `mod` ni devuelve una tabla"
                ));
            }
        },
    };
    Ok(table)
}

fn parse_meta(table: &Table) -> LuaModMeta {
    let mut meta = LuaModMeta {
        id: table_string(table, "id").unwrap_or_default(),
        name: table_string(table, "name").unwrap_or_default(),
        description: table_string(table, "description").unwrap_or_default(),
        version: table_string(table, "version").unwrap_or_else(|| "1.0.0".to_string()),
        author: table_string(table, "author"),
        license: table_string(table, "license"),
        model: table_string(table, "model"),
        texture: table_string(table, "texture"),
        client: table_bool(table, "client").unwrap_or(true),
        server: table_bool(table, "server").unwrap_or(true),
        ..LuaModMeta::default()
    };
    if let Ok(Value::Table(size)) = table.get::<Value>("texture_size") {
        let values: Vec<i32> = size.sequence_values::<i32>().flatten().collect();
        if values.len() >= 2 {
            meta.texture_size = [values[0], values[1]];
        }
    }
    if let Ok(Value::Table(faces)) = table.get::<Value>("face_textures") {
        let _ = faces.for_each(|file: String, name: String| {
            meta.face_textures.insert(file, name);
            Ok(())
        });
    }
    if let Ok(Value::Table(permissions)) = table.get::<Value>("permissions") {
        meta.permissions = permissions.sequence_values::<String>().flatten().collect();
    }
    meta.has_animate = has_function(table, "on_animate");
    meta.has_camera = has_function(table, "on_camera");
    meta.has_blink = has_function(table, "on_blink");
    meta.has_server_tick = has_function(table, "on_server_tick");
    meta.has_server_start = has_function(table, "on_server_start");

    let has_skin = meta.model.is_some() && meta.texture.is_some();
    let has_hooks = meta.has_animate
        || meta.has_camera
        || meta.has_blink
        || meta.has_server_tick
        || meta.has_server_start;
    meta.kind = match table_string(table, "kind").as_deref() {
        Some("skin" | "piel") => ModKind::Skin,
        Some("addon") => ModKind::Addon,
        Some("both" | "piel+addon" | "skin+addon") => ModKind::Both,
        _ if has_skin && has_hooks => ModKind::Both,
        _ if has_skin => ModKind::Skin,
        _ => ModKind::Addon,
    };
    meta
}

fn table_string(table: &Table, key: &str) -> Option<String> {
    table
        .get::<Option<String>>(key)
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
}

fn table_bool(table: &Table, key: &str) -> Option<bool> {
    table.get::<Option<bool>>(key).ok().flatten()
}

fn table_f32(table: &Table, key: &str) -> Option<f32> {
    table
        .get::<Option<f64>>(key)
        .ok()
        .flatten()
        .map(|value| value as f32)
}

fn has_function(table: &Table, key: &str) -> bool {
    matches!(table.get::<Value>(key), Ok(Value::Function(_)))
}

fn vec3_table(lua: &Lua, value: Vec3) -> Result<Table, String> {
    let table = lua.create_table().map_err(lua_err)?;
    table.set("x", value.x).map_err(lua_err)?;
    table.set("y", value.y).map_err(lua_err)?;
    table.set("z", value.z).map_err(lua_err)?;
    Ok(table)
}

fn parse_vec3(value: &Value) -> Option<Vec3> {
    let Value::Table(table) = value else {
        return None;
    };
    if let (Some(x), Some(y), Some(z)) = (
        table_f32(table, "x"),
        table_f32(table, "y"),
        table_f32(table, "z"),
    ) {
        return Some(Vec3::new(x, y, z));
    }
    let values: Vec<f32> = table.sequence_values::<f32>().flatten().collect();
    (values.len() >= 3).then(|| Vec3::new(values[0], values[1], values[2]))
}

fn parse_pose(value: &Value, pose: &mut ModPose) {
    let Value::Table(table) = value else {
        return;
    };
    if let Ok(Value::Table(bones)) = table.get::<Value>("bones") {
        for (name, index) in [
            ("body", 0),
            ("cuerpo", 0),
            ("head", 1),
            ("cabeza", 1),
            ("right_arm", 2),
            ("brazo_derecho", 2),
            ("left_arm", 3),
            ("brazo_izquierdo", 3),
            ("right_leg", 4),
            ("pierna_derecha", 4),
            ("left_leg", 5),
            ("pierna_izquierda", 5),
        ] {
            if let Ok(value) = bones.get::<Value>(name)
                && let Some(rotation) = parse_vec3(&value)
            {
                pose.bones[index] += rotation;
            }
        }
    }
    if let Ok(value) = table.get::<Value>("offset")
        && let Some(offset) = parse_vec3(&value)
    {
        pose.offset += offset;
    }
    if let Some(scale) = table_f32(table, "scale") {
        pose.scale = (pose.scale * scale).clamp(0.2, 4.0);
    }
    if let Some(blink) = table_f32(table, "blink") {
        pose.blink = pose.blink.max(blink).clamp(0.0, 1.0);
    }
    if let Ok(Value::Table(camera)) = table.get::<Value>("camera") {
        parse_camera_table(&camera, &mut pose.camera);
    }
}

fn parse_camera(value: &Value, camera: &mut ModCamera) {
    let Value::Table(table) = value else {
        return;
    };
    parse_camera_table(table, camera);
}

fn parse_camera_table(table: &Table, camera: &mut ModCamera) {
    if let Some(yaw) = table_f32(table, "yaw") {
        camera.yaw += yaw;
    }
    if let Some(pitch) = table_f32(table, "pitch") {
        camera.pitch += pitch;
    }
    if let Some(roll) = table_f32(table, "roll") {
        camera.roll += roll;
    }
    if let Some(dist) = table_f32(table, "dist") {
        camera.dist += dist;
    }
    if let Some(fov) = table_f32(table, "fov") {
        camera.fov += fov;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_temp(name: &str, content: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("sf_lua_{name}"));
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn el_puente_logea_y_drena() {
        let mut runtime = ScriptRuntime::new();
        let path = write_temp("ok.lua", "print('hola')\nsf.log('warn', 'atención')\n");
        let logs = runtime.load_path(&path).unwrap();
        assert_eq!(logs.len(), 2);
        assert!(matches!(logs[0].level, ScriptLogLevel::Info));
        assert_eq!(logs[0].message, "hola");
        assert!(matches!(logs[1].level, ScriptLogLevel::Warn));
        assert_eq!(logs[1].message, "atención");
        assert_eq!(logs[0].source, path.display().to_string());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn el_error_de_sintaxis_se_registra() {
        let mut runtime = ScriptRuntime::new();
        let path = write_temp("syntax.lua", "x = =");
        let logs = runtime.load_path(&path).unwrap();
        assert_eq!(logs.len(), 1);
        assert!(matches!(logs[0].level, ScriptLogLevel::Error));
        assert!(logs[0].message.contains("syntax.lua"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn el_error_de_ejecucion_se_registra() {
        let mut runtime = ScriptRuntime::new();
        let path = write_temp("runtime.lua", "local t = nil\nt.x");
        let logs = runtime.load_path(&path).unwrap();
        assert_eq!(logs.len(), 1);
        assert!(matches!(logs[0].level, ScriptLogLevel::Error));
        assert!(logs[0].message.contains("runtime.lua"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn el_mod_boykisser_carga_y_anima() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mods/boykisser");
        if !dir.join(MOD_FILE).is_file() {
            return;
        }
        let meta = LuaModMeta::read(&dir).unwrap();
        assert_eq!(meta.kind, ModKind::Both);
        assert!(meta.is_skin());
        assert!(meta.client && !meta.server);
        let mut runtime = ModRuntime::load(&dir, ModHost::Client).unwrap();
        let state = ModState {
            time: 1.0,
            walk: 0.0,
            ..ModState::default()
        };
        let pose = runtime.animate(&state).unwrap().expect("pose del addon");
        assert_ne!(pose.bones[1].x, 0.0, "la cabeza debe balancearse");
        let blink = runtime.blink(&state).unwrap().unwrap();
        assert!((0.0..=1.0).contains(&blink));
    }

    #[test]
    fn sin_permiso_no_hay_pose_ni_camara() {
        let dir = std::env::temp_dir().join(format!("sf_mod_perm_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = { id = "sin_permiso", name = "Sin permiso", client = true, server = false }
function mod.on_animate(state)
    sf.skin.bone("head", { x = 30 })
    return { bones = { head = { x = 30 } } }
end
"#,
        )
        .unwrap();
        let mut runtime = ModRuntime::load(&dir, ModHost::Client).unwrap();
        let state = ModState::default();
        assert!(runtime.animate(&state).unwrap().is_none());
        assert!(runtime.take_actions().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn el_servidor_ejecuta_hooks_y_emite_acciones() {
        let dir = std::env::temp_dir().join(format!("sf_mod_server_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = {
    id = "arena", name = "Arena", kind = "addon",
    permissions = { "world.write", "player.write", "chat", "player.read" },
    client = false, server = true,
}
function mod.on_server_tick(state)
    sf.world.set_block(1, 0, 1, "piedra")
    sf.player.teleport(3, 4, 5)
    sf.chat("tick " .. state.time)
end
"#,
        )
        .unwrap();
        let mut runtime = ModRuntime::load(&dir, ModHost::Server).unwrap();
        let state = ModState {
            id: 7,
            time: 0.5,
            ..ModState::default()
        };
        runtime.server_tick(&state).unwrap();
        let actions = runtime.take_actions();
        assert!(actions.iter().any(|a| matches!(
            a,
            ModAction::SetBlock { material, .. } if material == "piedra"
        )));
        assert!(actions.iter().any(|a| matches!(
            a,
            ModAction::TeleportPlayer { pos } if *pos == Vec3::new(3.0, 4.0, 5.0)
        )));
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, ModAction::Chat(text) if text == "tick 0.5"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn un_mod_de_cliente_no_arranca_en_servidor() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mods/boykisser");
        if !dir.join(MOD_FILE).is_file() {
            return;
        }
        assert!(ModRuntime::load(&dir, ModHost::Server).is_err());
    }

    #[test]
    fn load_dir_carga_los_lua_ordenados() {
        let dir = std::env::temp_dir().join("sf_lua_dir_test");
        fs::create_dir_all(&dir).unwrap();
        let a = dir.join("b.lua");
        let b = dir.join("a.lua");
        fs::write(&a, "print('b')").unwrap();
        fs::write(&b, "print('a')").unwrap();
        let mut runtime = ScriptRuntime::new();
        let logs = runtime.load_dir(&dir).unwrap();
        assert_eq!(logs.len(), 2);
        assert!(logs.iter().any(|l| l.message == "a"));
        assert!(logs.iter().any(|l| l.message == "b"));
        let _ = fs::remove_dir_all(&dir);
    }
}
