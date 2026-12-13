//! Chat compartido entre cliente y servidor.
//!
//! Aquí vive todo lo que no depende de la UI: el formato de una línea, el
//! saneado de mensajes, el parser de comandos y el cálculo de candidatos para
//! el autocompletado con TAB. El cliente solo dibuja; el servidor solo valida
//! y difunde. Mantenerlo en `common` evita que ambos lados acepten comandos
//! distintos o límites diferentes.

use serde::{Deserialize, Serialize};

/// Longitud máxima de un mensaje de chat, en caracteres (no bytes).
pub const MAX_CHAT_CHARS: usize = 240;
/// Líneas que conserva el historial en el cliente.
pub const MAX_CHAT_HISTORY: usize = 200;

/// Origen/estilo de una línea. El color se decide en el renderer para que el
/// protocolo no transporte detalles visuales.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    /// Mensaje normal de un jugador.
    #[default]
    Player,
    /// Aviso del servidor: conexiones, desconexiones, reinicios...
    System,
    /// Error de comando o excepción de un script Lua.
    Error,
    /// Resultado/confirmación de un comando ejecutado.
    Command,
}

impl ChatKind {
    /// Color RGBA para el HUD.
    pub fn color(self) -> [f32; 4] {
        match self {
            ChatKind::Player => [0.96, 0.97, 1.0, 1.0],
            ChatKind::System => [0.55, 0.88, 1.0, 1.0],
            ChatKind::Error => [1.0, 0.36, 0.32, 1.0],
            ChatKind::Command => [0.55, 0.95, 0.58, 1.0],
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            ChatKind::Player | ChatKind::System | ChatKind::Command => "",
            ChatKind::Error => "[Error] ",
        }
    }
}

/// Una línea del historial. `from` puede estar vacío para avisos del sistema.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatLine {
    pub kind: ChatKind,
    pub from: String,
    pub text: String,
}

impl ChatLine {
    pub fn player(from: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: ChatKind::Player,
            from: from.into(),
            text: text.into(),
        }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self {
            kind: ChatKind::System,
            from: String::new(),
            text: text.into(),
        }
    }

    pub fn error(source: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: ChatKind::Error,
            from: source.into(),
            text: text.into(),
        }
    }

    pub fn command(text: impl Into<String>) -> Self {
        Self {
            kind: ChatKind::Command,
            from: String::new(),
            text: text.into(),
        }
    }

    /// Texto completo tal y como se dibuja en el historial.
    pub fn display(&self) -> String {
        match self.kind {
            ChatKind::Player if !self.from.is_empty() => {
                format!("<{}> {}", self.from, self.text)
            }
            ChatKind::Player => self.text.clone(),
            ChatKind::Error if !self.from.is_empty() => {
                format!("[Error {}] {}", self.from, self.text)
            }
            _ => format!("{}{}", self.kind.tag(), self.text),
        }
    }
}

/// Limpia un mensaje de chat: sin caracteres de control, sin saltos de línea y
/// con un máximo de caracteres. Devuelve `None` si queda vacío.
pub fn sanitize_chat(input: &str) -> Option<String> {
    let mut out = String::new();
    for ch in input.chars() {
        if ch.is_control() {
            if ch == '\n' || ch == '\t' {
                out.push(' ');
            }
            continue;
        }
        if out.chars().count() >= MAX_CHAT_CHARS {
            break;
        }
        out.push(ch);
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Acciones autoritativas que un cliente puede pedir al servidor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerAction {
    Restart,
    Shutdown,
}

impl ServerAction {
    pub fn label(self) -> &'static str {
        match self {
            ServerAction::Restart => "reiniciar",
            ServerAction::Shutdown => "apagar",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "restart" | "reiniciar" => Some(ServerAction::Restart),
            "shutdown" | "stop" | "apagar" => Some(ServerAction::Shutdown),
            _ => None,
        }
    }
}

/// Comando reconocido dentro de una línea que empieza por `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatCommand {
    Connect(String),
    Disconnect,
    Server(ServerAction),
    Help,
    Unknown(String),
}

/// Parsea un mensaje de chat. Devuelve `None` si no es un comando.
pub fn parse_command(input: &str) -> Option<ChatCommand> {
    let text = input.trim();
    let rest = text.strip_prefix('/')?;
    let mut parts = rest.split_whitespace();
    let name = parts.next().unwrap_or("").to_ascii_lowercase();
    match name.as_str() {
        "" => Some(ChatCommand::Unknown(String::new())),
        "connect" | "conectar" => {
            let addr = parts.next().unwrap_or("").to_string();
            Some(ChatCommand::Connect(addr))
        }
        "disconnect" | "desconectar" | "salir" => Some(ChatCommand::Disconnect),
        "help" | "ayuda" => Some(ChatCommand::Help),
        "server" | "servidor" => match parts.next().and_then(ServerAction::from_word) {
            Some(action) => Some(ChatCommand::Server(action)),
            None => Some(ChatCommand::Unknown("server".to_string())),
        },
        other => Some(ChatCommand::Unknown(other.to_string())),
    }
}

/// Descripción de un comando para la ayuda y el autocompletado.
#[derive(Clone, Copy, Debug)]
pub struct CommandSpec {
    pub name: &'static str,
    pub args: &'static str,
    pub description: &'static str,
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "/connect",
        args: "<ip:puerto>",
        description: "Conecta o cambia de servidor",
    },
    CommandSpec {
        name: "/disconnect",
        args: "",
        description: "Desconecta y vuelve al menú principal",
    },
    CommandSpec {
        name: "/server restart",
        args: "",
        description: "Reinicia el servidor (solo host)",
    },
    CommandSpec {
        name: "/server shutdown",
        args: "",
        description: "Apaga el servidor (solo host)",
    },
    CommandSpec {
        name: "/help",
        args: "",
        description: "Muestra esta ayuda",
    },
];

/// Rango de caracteres (no bytes) que se sustituye al autocompletar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub start: usize,
    pub end: usize,
    pub candidates: Vec<String>,
}

/// Calcula las coincidencias para TAB en la posición del cursor.
///
/// - Tras `/` completa nombres de comando.
/// - Tras `/server` completa `restart`/`shutdown`.
/// - Tras `/connect` completa direcciones conocidas.
/// - En texto normal completa nombres de jugadores.
pub fn completions(
    input: &str,
    cursor: usize,
    players: &[String],
    servers: &[String],
) -> Option<Completion> {
    let chars: Vec<char> = input.chars().collect();
    let cursor = cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let token_start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let token_start_chars = input[..token_start].chars().count();
    let token: String = chars[token_start_chars..cursor].iter().collect();

    let first_token = before.split_whitespace().next().unwrap_or("");
    let mut candidates: Vec<String> = Vec::new();

    if first_token.starts_with('/') && !before.trim().contains(char::is_whitespace) {
        // Completando el nombre del comando (todavía sin espacio).
        let prefix = token.to_ascii_lowercase();
        for spec in COMMANDS {
            if spec.name.to_ascii_lowercase().starts_with(&prefix) {
                candidates.push(spec.name.to_string());
            }
        }
    } else if first_token.eq_ignore_ascii_case("/server")
        || first_token.eq_ignore_ascii_case("/servidor")
    {
        let prefix = token.to_ascii_lowercase();
        for option in ["restart", "shutdown"] {
            if option.starts_with(&prefix) {
                candidates.push(option.to_string());
            }
        }
    } else if first_token.eq_ignore_ascii_case("/connect")
        || first_token.eq_ignore_ascii_case("/conectar")
    {
        let prefix = token.to_ascii_lowercase();
        let mut addrs: Vec<String> =
            vec!["127.0.0.1:27015".to_string(), "localhost:27015".to_string()];
        addrs.extend(servers.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        for addr in addrs {
            if addr.to_ascii_lowercase().starts_with(&prefix) && seen.insert(addr.clone()) {
                candidates.push(addr);
            }
        }
    } else if !first_token.starts_with('/') {
        let needle = token.trim_start_matches('@').to_ascii_lowercase();
        for player in players {
            if player.to_ascii_lowercase().starts_with(&needle) {
                candidates.push(player.clone());
            }
        }
    }

    if candidates.is_empty() {
        None
    } else {
        Some(Completion {
            start: token_start_chars,
            end: cursor,
            candidates,
        })
    }
}

/// Aplica una coincidencia al texto y devuelve la nueva posición del cursor.
pub fn apply_completion(text: &str, completion: &Completion, candidate: &str) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let start = completion.start.min(chars.len());
    let end = completion.end.min(chars.len()).max(start);
    let mut out: String = chars[..start].iter().collect();
    out.push_str(candidate);
    out.extend(chars[end..].iter());
    let cursor = start + candidate.chars().count();
    (out, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanea_y_limita_mensajes() {
        assert_eq!(
            sanitize_chat("  hola\nmundo  ").as_deref(),
            Some("hola mundo")
        );
        assert_eq!(sanitize_chat(" \n\t "), None);
        let long = "x".repeat(MAX_CHAT_CHARS + 20);
        assert_eq!(
            sanitize_chat(&long).unwrap().chars().count(),
            MAX_CHAT_CHARS
        );
    }

    #[test]
    fn los_avisos_y_comandos_no_llevan_etiqueta() {
        assert_eq!(ChatLine::system("hola").display(), "hola");
        assert_eq!(ChatLine::command("hecho").display(), "hecho");
        assert_eq!(ChatLine::error("", "fallo").display(), "[Error] fallo");
        assert_eq!(
            ChatLine::error("Lua", "fallo").display(),
            "[Error Lua] fallo"
        );
    }

    #[test]
    fn parsea_comandos_y_argumentos() {
        assert_eq!(
            parse_command("/connect 127.0.0.1:27015"),
            Some(ChatCommand::Connect("127.0.0.1:27015".to_string()))
        );
        assert_eq!(parse_command("/disconnect"), Some(ChatCommand::Disconnect));
        assert_eq!(parse_command("/help"), Some(ChatCommand::Help));
        assert_eq!(parse_command("/ayuda"), Some(ChatCommand::Help));
        assert_eq!(
            parse_command("/HELP"),
            Some(ChatCommand::Help),
            "los comandos no deben depender de la caja"
        );
        assert_eq!(
            parse_command("/server restart"),
            Some(ChatCommand::Server(ServerAction::Restart))
        );
        assert_eq!(
            parse_command("/servidor apagar"),
            Some(ChatCommand::Server(ServerAction::Shutdown))
        );
        assert_eq!(parse_command("hola"), None);
        assert_eq!(
            parse_command("/server"),
            Some(ChatCommand::Unknown("server".to_string()))
        );
    }

    #[test]
    fn completa_comandos_y_cicla_argumentos() {
        let players = vec!["Ana".to_string(), "Andres".to_string()];
        let servers = vec!["192.168.1.5:27015".to_string()];

        let c = completions("/con", 4, &players, &servers).unwrap();
        assert_eq!(c.start, 0);
        assert_eq!(c.candidates, vec!["/connect".to_string()]);

        let c = completions("/server r", 9, &players, &servers).unwrap();
        assert_eq!(c.start, 8);
        assert_eq!(c.candidates, vec!["restart".to_string()]);

        let c = completions("/connect 192", 12, &players, &servers).unwrap();
        assert_eq!(c.candidates, vec!["192.168.1.5:27015".to_string()]);

        let c = completions("hola An", 7, &players, &servers).unwrap();
        assert_eq!(c.start, 5);
        assert_eq!(c.candidates, vec!["Ana".to_string(), "Andres".to_string()]);

        let (text, cursor) = apply_completion("hola An", &c, "Andres");
        assert_eq!(text, "hola Andres");
        assert_eq!(cursor, 11);
    }
}
