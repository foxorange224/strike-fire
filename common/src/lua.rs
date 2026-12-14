//! Intérprete Lua mínimo (vía `mlua`) para ejecutar scripts `.lua`.
//!
//! El runtime carga el subconjunto seguro de las std libs, define el puente
//! Lua (`print` y `sf.log`) y ejecuta cada archivo con un presupuesto de
//! instrucciones y un límite de memoria, de modo que un error de sintaxis,
//! una excepción o un bucle infinito se conviertan en un [`ScriptLog`] de
//! nivel `error` en lugar de tumbar o congelar el proceso.
//!
//! Los mods reciben además un `require` restringido a los `.lua` de su propia
//! carpeta (sin rutas absolutas ni `..`). Los logs se acumulan en `sf_logs` y
//! se pueden drenar con [`ScriptRuntime::take_logs`]. Los scripts típicos son:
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

/// Intérprete Lua con el puente `sf`/`print` ya instalado.
pub struct ScriptRuntime {
    lua: Lua,
    budget: InstructionBudget,
}

impl Default for ScriptRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptRuntime {
    /// Crea un runtime con el puente Lua listo (`sf`, `print`, `sf_logs`).
    /// Los scripts comparten los límites del mod: sin `io`/`os` y con un
    /// presupuesto acotado por archivo.
    pub fn new() -> Self {
        let (lua, budget) =
            new_limited_lua().unwrap_or_else(|e| panic!("no se pudo crear el intérprete Lua: {e}"));
        if let Err(err) = sandbox(&lua) {
            eprintln!("no se pudo aislar el intérprete Lua: {err}");
        }
        budget.reset(HOOK_INSTRUCTION_BUDGET);
        if let Err(err) = lua.load(PRELUDE).exec() {
            eprintln!("no se pudo instalar el puente Lua: {err}");
        }
        Self { lua, budget }
    }

    /// Lee un archivo `.lua`, lo ejecuta protegido y devuelve los logs que
    /// produjo (de este archivo solamente).
    pub fn load_path(&mut self, path: &Path) -> Result<Vec<ScriptLog>, String> {
        let source =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path.display().to_string();
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
        let failure = self.lua.load(&source).set_name(name.clone()).exec().err();
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
        let mut logs = self.drain_logs_with(name.clone());
        if let Some(error) = failure {
            logs.push(ScriptLog::new(
                ScriptLogLevel::Error,
                name,
                error.to_string(),
            ));
        }
        Ok(logs)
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
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
        let drained: String = match self.lua.load("return sf._drain()").eval() {
            Ok(value) => value,
            Err(_) => return Vec::new(),
        };
        parse_logs(&drained)
    }

    /// Drena los logs acumulados asignandoles el `source` dado.
    fn drain_logs_with(&mut self, source: String) -> Vec<ScriptLog> {
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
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
// Un mod puede ser una piel, un addon o ambas cosas. `mod.lua` es el único
// manifiesto. El manifiesto declara permisos, texturas y hooks:
//
// ```lua
// mod = {
//   id = "mi_mod", name = "Mi mod", version = "1.0.0",
//   kind = "both",             -- "skin" | "addon" | "both"
//   model = "modelo.mimodel",
//   textures = { body = "textura.png", eyes = "ojos.png" },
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

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use glam::Vec3;
use mlua::{HookTriggers, Table, Value, VmState};

/// Nombre del manifiesto Lua dentro de cada carpeta de mod.
pub const MOD_FILE: &str = "mod.lua";

/// Memoria máxima de un intérprete de mod. Un mod normal usa unos pocos KiB;
/// 8 MiB dejan margen para tablas de datos sin permitir agotar la RAM.
const LUA_MEMORY_LIMIT: usize = 8 * 1024 * 1024;

/// Instrucciones máximas por llamada a un hook. Evita que un `while true`
/// congele el cliente o el servidor.
const HOOK_INSTRUCTION_BUDGET: u64 = 2_000_000;

/// Presupuesto mucho menor para escanear manifiestos: solo deben construir
/// una tabla pequeña. Así un `mod.lua` abusivo no bloquea el arranque.
const MANIFEST_INSTRUCTION_BUDGET: u64 = 200_000;

/// Cada cuántas instrucciones el intérprete consulta el presupuesto. Un valor
/// alto reduce el coste del hook; el exceso máximo es este mismo número.
const INSTRUCTION_CHECK_STEP: u32 = 10_000;

/// Tamaño máximo de un archivo cargado con `require`.
const MAX_LUA_FILE_BYTES: u64 = 1024 * 1024;

/// Profundidad máxima de `require` anidados (también corta cadenas cíclicas).
const MAX_REQUIRE_DEPTH: usize = 32;

/// Clave del registro Lua donde vive la caché de `require`.
const REQUIRE_CACHE: &str = "sf_require_cache";

/// Presupuesto de instrucciones compartido con el hook del intérprete. Se
/// reinicia antes de cada entrada de Lua (hook, script o manifiesto).
#[derive(Clone)]
struct InstructionBudget(Rc<Cell<u64>>);

impl Default for InstructionBudget {
    fn default() -> Self {
        Self(Rc::new(Cell::new(HOOK_INSTRUCTION_BUDGET)))
    }
}

impl InstructionBudget {
    fn reset(&self, budget: u64) {
        self.0.set(budget);
    }

    /// Descuenta un tramo del presupuesto. Devuelve `false` si ya no queda
    /// margen para otro tramo completo.
    fn spend(&self, instructions: u64) -> bool {
        let remaining = self.0.get();
        if remaining <= instructions {
            self.0.set(0);
            return false;
        }
        self.0.set(remaining - instructions);
        true
    }
}

/// Crea un intérprete con el límite de memoria y el hook de instrucciones ya
/// instalados. El hook comparte el presupuesto con el anfitrión para poder
/// reiniciarlo antes de cada hook público.
fn new_limited_lua() -> Result<(Lua, InstructionBudget), String> {
    let lua = Lua::new();
    lua.set_memory_limit(LUA_MEMORY_LIMIT)
        .map_err(|e| format!("límite de memoria Lua: {e}"))?;
    let budget = InstructionBudget::default();
    let hook_budget = budget.clone();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(INSTRUCTION_CHECK_STEP),
        move |_, _| {
            if !hook_budget.spend(u64::from(INSTRUCTION_CHECK_STEP)) {
                return Err(mlua::Error::RuntimeError(
                    "límite de instrucciones del script excedido".to_string(),
                ));
            }
            Ok(VmState::Continue)
        },
    )
    .map_err(|e| format!("hook de instrucciones Lua: {e}"))?;
    Ok((lua, budget))
}

/// Carga `require` restringida a los `.lua` de la carpeta del mod.
#[derive(Clone)]
struct ModLoader {
    root: PathBuf,
    depth: Rc<Cell<usize>>,
}

/// Restaura la profundidad de `require` aunque la carga falle.
struct RequireDepth(Rc<Cell<usize>>);

impl RequireDepth {
    fn enter(depth: Rc<Cell<usize>>) -> Result<Self, String> {
        let current = depth.get();
        if current >= MAX_REQUIRE_DEPTH {
            return Err(format!(
                "require: demasiados archivos anidados (máximo {MAX_REQUIRE_DEPTH})"
            ));
        }
        depth.set(current + 1);
        Ok(Self(depth))
    }
}

impl Drop for RequireDepth {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

impl ModLoader {
    /// Instala `require` en el intérprete. La raíz se canoniza al cargar el
    /// mod para que luego no pueda cambiar con un enlace simbólico.
    fn install(lua: &Lua, dir: &Path) -> Result<(), String> {
        let root = dir
            .canonicalize()
            .map_err(|e| format!("mod {}: {e}", dir.display()))?;
        let loader = Self {
            root,
            depth: Rc::new(Cell::new(0)),
        };
        let cache = lua.create_table().map_err(lua_err)?;
        lua.set_named_registry_value(REQUIRE_CACHE, cache)
            .map_err(lua_err)?;
        let require = lua
            .create_function(move |lua, name: String| {
                loader
                    .require(lua, &name)
                    .map_err(mlua::Error::RuntimeError)
            })
            .map_err(lua_err)?;
        lua.globals().set("require", require).map_err(lua_err)?;
        Ok(())
    }

    fn require(&self, lua: &Lua, name: &str) -> Result<Value, String> {
        let path = resolve_module(&self.root, name)?;
        let key = path.display().to_string();
        let cache: Table = lua
            .named_registry_value(REQUIRE_CACHE)
            .map_err(|e| format!("require: {e}"))?;
        let cached: Value = cache.get(key.as_str()).map_err(lua_err)?;
        if !matches!(cached, Value::Nil) {
            return Ok(cached);
        }
        // El guardia libera la profundidad también si el archivo falla.
        let _depth = RequireDepth::enter(self.depth.clone())?;
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("require '{name}': {e}"))?
            .len();
        if size > MAX_LUA_FILE_BYTES {
            return Err(format!(
                "require '{name}': el archivo ocupa {size} bytes (máximo {MAX_LUA_FILE_BYTES})"
            ));
        }
        let source =
            std::fs::read_to_string(&path).map_err(|e| format!("require '{name}': {e}"))?;
        // Un módulo en carga devuelve `true` a los ciclos; al terminar se
        // sustituye por su valor real.
        cache.set(key.as_str(), true).map_err(lua_err)?;
        let returned: Value = match lua.load(&source).set_name(key.clone()).eval() {
            Ok(value) => value,
            Err(error) => {
                let _ = cache.set(key.as_str(), Value::Nil);
                return Err(format!("require '{name}': {error}"));
            }
        };
        let value = match returned {
            Value::Nil => Value::Boolean(true),
            value => value,
        };
        cache.set(key.as_str(), value.clone()).map_err(lua_err)?;
        Ok(value)
    }
}

/// Valida una ruta relativa simple (texturas, modelos y `require`). Rechaza
/// rutas absolutas, `..`, separadores de Windows y componentes vacíos.
pub fn validate_relative_path(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.starts_with('/')
        || value.contains('\\')
        || value.contains(':')
        || value.contains('\0')
    {
        return Err(format!("ruta no permitida '{value}'"));
    }
    for part in value.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("ruta no permitida '{value}'"));
        }
    }
    Ok(())
}

/// Resuelve un nombre de `require` dentro de la carpeta del mod. Rechaza
/// rutas absolutas, `..`, separadores de Windows y cualquier resultado que,
/// tras canonizar, caiga fuera de la raíz (enlaces simbólicos incluidos).
fn resolve_module(root: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    validate_relative_path(name)?;
    let mut relative = PathBuf::new();
    for part in name.split('/') {
        relative.push(part);
    }
    if !name.ends_with(".lua") {
        let mut file = relative.into_os_string();
        file.push(".lua");
        relative = PathBuf::from(file);
    }
    let canonical = root
        .join(relative)
        .canonicalize()
        .map_err(|e| format!("require '{name}': {e}"))?;
    if !canonical.starts_with(root) {
        return Err(format!("require: '{name}' sale de la carpeta del mod"));
    }
    Ok(canonical)
}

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
    /// Ruta de la textura principal (clave lógica `body`), por compatibilidad.
    pub texture: Option<String>,
    /// Texturas del mod por clave lógica (`body`, `eyes`, `eyes_closed`, ...)
    /// y ruta relativa a la carpeta del mod.
    pub textures: BTreeMap<String, String>,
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
    /// Un mod es piel si declara modelo y la textura lógica `body`.
    pub fn is_skin(&self) -> bool {
        self.model.is_some() && self.textures.contains_key("body")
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
        let (lua, budget) = new_limited_lua()?;
        sandbox(&lua)?;
        let permissions = Rc::new(RefCell::new(HashSet::new()));
        let logs = Rc::new(RefCell::new(Vec::new()));
        let actions = Rc::new(RefCell::new(Vec::new()));
        let pose = Rc::new(RefCell::new(ModPose::default()));
        install_api(&lua, permissions, logs, actions, pose, ModHost::Client)?;
        ModLoader::install(&lua, dir)?;
        budget.reset(MANIFEST_INSTRUCTION_BUDGET);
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
    budget: InstructionBudget,
    source: String,
    host: ModHost,
}

impl ModRuntime {
    /// Carga y evalúa `mod.lua` para el anfitrión indicado. Los hooks no se
    /// ejecutan todavía; solo se registran.
    pub fn load(dir: &Path, host: ModHost) -> Result<Self, String> {
        let (path, source) = read_mod_file(dir)?;
        let (lua, budget) = new_limited_lua()?;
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
        ModLoader::install(&lua, dir)?;
        budget.reset(HOOK_INSTRUCTION_BUDGET);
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
            budget,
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
            self.budget.reset(HOOK_INSTRUCTION_BUDGET);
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
            self.budget.reset(HOOK_INSTRUCTION_BUDGET);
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
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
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
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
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
        self.budget.reset(HOOK_INSTRUCTION_BUDGET);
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
    if let Ok(Value::Table(textures)) = table.get::<Value>("textures") {
        let _ = textures.for_each(|key: String, path: String| {
            meta.textures.insert(key, path);
            Ok(())
        });
    }
    if let Ok(Value::Table(faces)) = table.get::<Value>("face_textures") {
        let _ = faces.for_each(|file: String, name: String| {
            meta.face_textures.insert(file, name);
            Ok(())
        });
    }
    // Compatibilidad: `texture = "..."` registra la clave `body`; los
    // `face_textures` antiguos (archivo -> clave) se traducen a la inversa.
    if !meta.textures.contains_key("body")
        && let Some(texture) = meta.texture.clone()
    {
        meta.textures.insert("body".to_string(), texture);
    }
    for (file, name) in &meta.face_textures {
        meta.textures
            .entry(name.clone())
            .or_insert_with(|| file.clone());
    }
    meta.texture = meta.textures.get("body").cloned();
    if let Ok(Value::Table(permissions)) = table.get::<Value>("permissions") {
        meta.permissions = permissions.sequence_values::<String>().flatten().collect();
    }
    meta.has_animate = has_function(table, "on_animate");
    meta.has_camera = has_function(table, "on_camera");
    meta.has_blink = has_function(table, "on_blink");
    meta.has_server_tick = has_function(table, "on_server_tick");
    meta.has_server_start = has_function(table, "on_server_start");

    let has_skin = meta.is_skin();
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
    fn un_mod_mixto_declara_piel_y_hooks() {
        let dir = temp_mod("mixto");
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = {
    id = "mixto",
    name = "Mixto",
    kind = "both",
    model = "modelo.mimodel",
    textures = { body = "cuerpo.png", eyes = "ojos.png" },
    permissions = { "skin.animate", "skin.blink" },
    client = true,
    server = false,
}
function mod.on_animate(state)
    return { bones = { head = { x = 10, y = 0, z = 0 } } }
end
function mod.on_blink(state)
    return 0.5
end
"#,
        )
        .unwrap();

        let meta = LuaModMeta::read(&dir).unwrap();
        assert_eq!(meta.kind, ModKind::Both);
        assert!(meta.is_skin());
        assert!(meta.client && !meta.server);
        assert_eq!(
            meta.textures.get("body").map(String::as_str),
            Some("cuerpo.png")
        );
        assert_eq!(
            meta.textures.get("eyes").map(String::as_str),
            Some("ojos.png")
        );
        assert!(meta.has_animate && meta.has_blink);

        let mut runtime = ModRuntime::load(&dir, ModHost::Client).unwrap();
        let state = ModState {
            time: 1.0,
            ..ModState::default()
        };
        let pose = runtime.animate(&state).unwrap().expect("pose del mod");
        assert_eq!(pose.bones[1].x, 10.0, "la cabeza debe rotar 10°");
        let blink = runtime.blink(&state).unwrap().unwrap();
        assert!((blink - 0.5).abs() < 1e-6);
        let _ = fs::remove_dir_all(&dir);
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
        let dir = temp_mod("solo_cliente");
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = {
    id = "solo_cliente",
    name = "Solo cliente",
    client = true,
    server = false,
}
"#,
        )
        .unwrap();
        assert!(ModRuntime::load(&dir, ModHost::Server).is_err());
        let _ = fs::remove_dir_all(&dir);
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

    fn temp_mod(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sf_mod_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn require_carga_archivos_del_mod_y_cachea() {
        let dir = temp_mod("require_ok");
        fs::create_dir_all(dir.join("lib")).unwrap();
        fs::write(
            dir.join("lib/suma.lua"),
            "sf_require_count = (sf_require_count or 0) + 1\nreturn { value = 2.5 }\n",
        )
        .unwrap();
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = {
    id = "con_require", name = "Con require", kind = "addon",
    permissions = { "skin.animate" }, client = true, server = false,
}
local a = require("lib/suma")
local b = require("lib/suma")
assert(a == b, "require debe cachear el módulo")
mod.on_animate = function(_state)
    return { offset = { x = a.value, y = 0, z = 0 } }
end
"#,
        )
        .unwrap();
        let mut runtime = ModRuntime::load(&dir, ModHost::Client).unwrap();
        let pose = runtime
            .animate(&ModState::default())
            .unwrap()
            .expect("pose");
        assert_eq!(pose.offset.x, 2.5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn require_rechaza_rutas_fuera_del_mod() {
        for name in ["../secreto", "/etc/passwd", "lib/../../secreto"] {
            let dir = temp_mod("require_escape");
            fs::write(
                dir.join(MOD_FILE),
                format!(
                    "mod = {{ id = \"escape\", name = \"Escape\", client = true, server = false }}\nrequire(\"{name}\")\n"
                ),
            )
            .unwrap();
            let error = ModRuntime::load(&dir, ModHost::Client)
                .err()
                .expect("debe rechazar la ruta");
            assert!(
                error.contains("no permitida") || error.contains("sale de la carpeta"),
                "ruta {name}: {error}"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn require_rechaza_archivos_demasiado_grandes() {
        let dir = temp_mod("require_grande");
        let content = "x".repeat(MAX_LUA_FILE_BYTES as usize + 1);
        fs::write(dir.join("grande.lua"), content).unwrap();
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = { id = "grande", name = "Grande", client = true, server = false }
require("grande")
"#,
        )
        .unwrap();
        let error = ModRuntime::load(&dir, ModHost::Client)
            .err()
            .expect("la carga debe fallar");
        assert!(error.contains("máximo"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn require_no_sigue_enlaces_fuera_del_mod() {
        let dir = temp_mod("require_symlink");
        let outside = std::env::temp_dir().join(format!(
            "sf_mod_fuera_{}_{}.lua",
            std::process::id(),
            "symlink"
        ));
        fs::write(&outside, "return 42\n").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("escape.lua")).unwrap();
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = { id = "symlink", name = "Symlink", client = true, server = false }
require("escape")
"#,
        )
        .unwrap();
        let error = ModRuntime::load(&dir, ModHost::Client)
            .err()
            .expect("la carga debe fallar");
        assert!(error.contains("sale de la carpeta"), "{error}");
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn el_hook_infinito_agota_el_presupuesto() {
        let dir = temp_mod("hook_infinito");
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = {
    id = "infinito", name = "Infinito", kind = "addon",
    permissions = { "skin.animate" }, client = true, server = false,
}
function mod.on_animate(_state)
    while true do end
end
"#,
        )
        .unwrap();
        let mut runtime = ModRuntime::load(&dir, ModHost::Client).unwrap();
        let error = runtime.animate(&ModState::default()).unwrap_err();
        assert!(error.contains("límite de instrucciones"), "{error}");
        // El intérprete sigue siendo utilizable tras agotar un hook.
        assert!(runtime.animate(&ModState::default()).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn el_manifiesto_usa_menos_presupuesto_que_el_runtime() {
        let dir = temp_mod("manifiesto_presupuesto");
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = { id = "lento", name = "Lento", kind = "addon", client = true, server = false }
local x = 0
for i = 1, 300000 do x = x + i end
"#,
        )
        .unwrap();
        let error = LuaModMeta::read(&dir).unwrap_err();
        assert!(error.contains("límite de instrucciones"), "{error}");
        assert!(
            ModRuntime::load(&dir, ModHost::Client).is_ok(),
            "el runtime debe tener más margen que el escaneo del manifiesto"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn el_limite_de_memoria_frena_una_tabla_gigante() {
        let dir = temp_mod("memoria");
        fs::write(
            dir.join(MOD_FILE),
            r#"
mod = { id = "memoria", name = "Memoria", client = true, server = false }
local t = {}
for i = 1, 100000 do t[i] = string.rep("x", 1024) end
"#,
        )
        .unwrap();
        let error = ModRuntime::load(&dir, ModHost::Client)
            .err()
            .expect("la carga debe fallar");
        let lower = error.to_lowercase();
        assert!(
            lower.contains("memory") || lower.contains("memoria"),
            "{error}"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
