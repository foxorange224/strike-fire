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
