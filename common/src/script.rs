//! Puente de logs de scripts Lua.
//!
//! El juego todavía no incluye un intérprete Lua propio, pero todo script que
//! se ejecute (en el cliente o en el servidor) puede reportar aquí sus errores.
//! El servidor los difunde con `ServerMsg::ScriptLog` y el cliente los pinta en
//! el chat como líneas rojas. Así, cuando se añada el runtime, no hay que
//! cambiar el protocolo ni la UI.

use serde::{Deserialize, Serialize};

use crate::chat::ChatLine;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptLogLevel {
    #[default]
    Info,
    Warn,
    Error,
}

impl ScriptLogLevel {
    pub fn label(self) -> &'static str {
        match self {
            ScriptLogLevel::Info => "INFO",
            ScriptLogLevel::Warn => "AVISO",
            ScriptLogLevel::Error => "ERROR",
        }
    }
}

/// Entrada de log de un script. `source` suele ser el nombre del archivo
/// (`server/scripts/rounds.lua`) y `message` la excepción formateada.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptLog {
    pub level: ScriptLogLevel,
    pub source: String,
    pub message: String,
}

impl ScriptLog {
    pub fn new(
        level: ScriptLogLevel,
        source: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            level,
            source: source.into(),
            message: message.into(),
        }
    }

    pub fn error(source: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ScriptLogLevel::Error, source, message)
    }

    pub fn warn(source: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ScriptLogLevel::Warn, source, message)
    }

    pub fn info(source: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ScriptLogLevel::Info, source, message)
    }

    /// Convierte el log en una línea de chat. Los errores van en rojo; los
    /// avisos/información se muestran como sistema para no ensuciar el canal
    /// de errores.
    pub fn to_chat(&self) -> ChatLine {
        let text = format!("{}: {}", self.source, self.message);
        match self.level {
            ScriptLogLevel::Error => ChatLine::error("LUA", text),
            ScriptLogLevel::Warn | ScriptLogLevel::Info => {
                ChatLine::system(format!("LUA {} — {}", self.level.label(), text))
            }
        }
    }
}

/// Formatea una excepción Lua con su ubicación. Centralizarlo evita que cada
/// script invente su propio formato y facilita buscar errores en el chat.
pub fn format_lua_error(source: &str, line: Option<u32>, message: &str) -> String {
    match line {
        Some(line) => format!("{source}:{line}: {message}"),
        None => format!("{source}: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatKind;

    #[test]
    fn los_errores_llegan_al_chat_en_rojo() {
        let log = ScriptLog::error("rounds.lua", "attempt to index a nil value");
        let line = log.to_chat();
        assert_eq!(line.kind, ChatKind::Error);
        assert!(line.text.contains("rounds.lua"));
        assert!(line.text.contains("nil value"));
    }

    #[test]
    fn formatea_con_y_sin_linea() {
        assert_eq!(
            format_lua_error("a.lua", Some(12), "boom"),
            "a.lua:12: boom"
        );
        assert_eq!(format_lua_error("a.lua", None, "boom"), "a.lua: boom");
    }
}
