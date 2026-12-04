//! Historial y estado del chat del cliente.
//!
//! La UI dibuja lo que hay aquí; este módulo no conoce OpenGL. Guarda las
//! líneas con su edad para el desvanecimiento, el desplazamiento del historial,
//! las flechas de historial de comandos y el ciclo de autocompletado con TAB.

use std::collections::VecDeque;

use sf_common::chat::{ChatLine, Completion, MAX_CHAT_HISTORY, apply_completion, completions};

use crate::ui::TextInput;

/// Líneas que se muestran con el chat cerrado.
pub const CLOSED_LINES: usize = 8;
/// Tiempo que una línea permanece visible con el chat cerrado.
pub const LINGER_SECS: f32 = 10.0;
/// Tramo final en el que la línea se desvanece.
pub const FADE_SECS: f32 = 1.5;
/// Tope de antigüedad; evita crecer sin límite en partidas largas.
pub const MAX_AGE_SECS: f32 = 90.0;

#[derive(Clone, Debug)]
pub struct ChatEntry {
    pub line: ChatLine,
    pub age: f32,
}

#[derive(Clone, Debug)]
struct ActiveCompletion {
    /// Texto original antes de aplicar la primera coincidencia. Ciclar con TAB
    /// siempre parte de aquí, no del candidato ya escrito.
    base: String,
    completion: Completion,
    index: usize,
}

#[derive(Default)]
pub struct ChatState {
    pub open: bool,
    pub entries: VecDeque<ChatEntry>,
    /// Desplazamiento en líneas desde el final. 0 = última línea.
    pub scroll: usize,
    /// Mensajes enviados, para recuperarlos con flecha arriba.
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    completion: Option<ActiveCompletion>,
}

impl ChatState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, line: ChatLine) {
        if self.entries.len() >= MAX_CHAT_HISTORY {
            self.entries.pop_front();
        }
        self.entries.push_back(ChatEntry { line, age: 0.0 });
        if self.open {
            self.scroll = 0;
        }
    }

    pub fn system(&mut self, text: impl Into<String>) {
        self.push(ChatLine::system(text));
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.push(ChatLine::error("CHAT", text));
    }

    pub fn tick(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        for entry in &mut self.entries {
            entry.age += dt;
        }
        self.entries
            .retain(|entry| entry.age <= MAX_AGE_SECS || self.open);
        let max_scroll = self.entries.len().saturating_sub(1);
        self.scroll = self.scroll.min(max_scroll);
    }

    pub fn open(&mut self) {
        self.open = true;
        self.scroll = 0;
        self.history_index = None;
        self.cancel_completion();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.scroll = 0;
        self.history_index = None;
        self.cancel_completion();
    }

    pub fn remember(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if self.history.last().map(|s| s.as_str()) != Some(text) {
            self.history.push(text.to_string());
        }
        if self.history.len() > 64 {
            self.history.remove(0);
        }
        self.history_index = None;
    }

    pub fn cancel_completion(&mut self) {
        self.completion = None;
    }

    /// TAB: calcula candidatos o avanza al siguiente. Devuelve `true` si
    /// cambió el texto.
    pub fn complete(
        &mut self,
        input: &mut TextInput,
        players: &[String],
        servers: &[String],
    ) -> bool {
        if let Some(active) = &mut self.completion {
            if active.completion.candidates.is_empty() {
                self.cancel_completion();
                return false;
            }
            active.index = (active.index + 1) % active.completion.candidates.len();
            let candidate = active.completion.candidates[active.index].clone();
            let (text, cursor) = apply_completion(&active.base, &active.completion, &candidate);
            input.set_text(text);
            input.set_cursor(cursor, false);
            return true;
        }
        let Some(completion) = completions(input.text(), input.cursor(), players, servers) else {
            return false;
        };
        let base = input.text().to_string();
        let candidate = completion.candidates[0].clone();
        let (text, cursor) = apply_completion(&base, &completion, &candidate);
        input.set_text(text);
        input.set_cursor(cursor, false);
        if completion.candidates.len() > 1 {
            self.completion = Some(ActiveCompletion {
                base,
                completion,
                index: 0,
            });
        }
        true
    }

    pub fn history_prev(&mut self, input: &mut TextInput) -> bool {
        if self.history.is_empty() {
            return false;
        }
        let index = match self.history_index {
            Some(index) => index.saturating_sub(1),
            None => self.history.len() - 1,
        };
        self.history_index = Some(index);
        input.set_text(self.history[index].clone());
        true
    }

    pub fn history_next(&mut self, input: &mut TextInput) -> bool {
        let Some(index) = self.history_index else {
            return false;
        };
        if index + 1 < self.history.len() {
            self.history_index = Some(index + 1);
            input.set_text(self.history[index + 1].clone());
        } else {
            self.history_index = None;
            input.clear();
        }
        true
    }

    pub fn scroll_by(&mut self, delta: i32) {
        let max = self.entries.len().saturating_sub(1) as i32;
        self.scroll = (self.scroll as i32 + delta).clamp(0, max) as usize;
    }

    /// Líneas visibles de más antigua a más reciente, con su alfa. Con el chat
    /// cerrado solo se devuelven las últimas `max_lines` que aún no han
    /// desaparecido.
    pub fn visible(&self, max_lines: usize) -> Vec<(ChatLine, f32)> {
        let mut out = Vec::new();
        let mut skipped = 0usize;
        for entry in self.entries.iter().rev() {
            if skipped < self.scroll {
                skipped += 1;
                continue;
            }
            let alpha = if self.open {
                1.0
            } else {
                let fade_start = LINGER_SECS - FADE_SECS;
                if entry.age <= fade_start {
                    1.0
                } else if entry.age >= LINGER_SECS {
                    0.0
                } else {
                    (LINGER_SECS - entry.age) / FADE_SECS
                }
            };
            if alpha > 0.01 {
                out.push((entry.line.clone(), alpha));
            }
            if out.len() >= max_lines {
                break;
            }
        }
        out.reverse();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_historial_cicla_y_se_limpia_al_final() {
        let mut chat = ChatState::new();
        let mut input = TextInput::new(240);
        chat.remember("uno");
        chat.remember("dos");
        assert!(chat.history_prev(&mut input));
        assert_eq!(input.text(), "dos");
        assert!(chat.history_prev(&mut input));
        assert_eq!(input.text(), "uno");
        assert!(chat.history_next(&mut input));
        assert_eq!(input.text(), "dos");
        assert!(chat.history_next(&mut input));
        assert!(input.is_empty());
    }

    #[test]
    fn tab_cicla_candidatos_sin_acumular() {
        let mut chat = ChatState::new();
        let mut input = TextInput::with_text("An", 240);
        let players = vec!["Ana".to_string(), "Andres".to_string()];
        assert!(chat.complete(&mut input, &players, &[]));
        assert_eq!(input.text(), "Ana");
        assert!(chat.complete(&mut input, &players, &[]));
        assert_eq!(input.text(), "Andres");
        assert!(chat.complete(&mut input, &players, &[]));
        assert_eq!(input.text(), "Ana");
    }

    #[test]
    fn las_lineas_viejas_se_desvanecen() {
        let mut chat = ChatState::new();
        chat.push(ChatLine::system("hola"));
        chat.tick(LINGER_SECS + 0.1);
        assert!(chat.visible(CLOSED_LINES).is_empty());
        chat.open = true;
        assert_eq!(chat.visible(CLOSED_LINES).len(), 1);
    }
}
