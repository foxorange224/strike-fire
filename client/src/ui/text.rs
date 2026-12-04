//! Campo de texto reutilizable: cursor, selección, portapapeles y edición.
//!
//! La lógica vive aquí, sin OpenGL ni winit en la parte de dibujo. El renderer
//! solo necesita leer `text`, `cursor`, `anchor`, `scroll` y `layout` para
//! pintar el campo; toda la edición (flechas, Shift, Ctrl+A/C/V/X, Home/End,
//! arrastre de ratón) se resuelve en este módulo.

use winit::keyboard::KeyCode;

/// Avance horizontal de la fuente 5×7 (5 px de glifo + 1 de separación).
pub const CHAR_ADVANCE: f32 = 6.0;

/// Rectángulo donde se dibujó el campo en el último frame. El cursor se mueve
/// con el ratón usando estas coordenadas de pantalla.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextLayout {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub pixel: f32,
    /// Primer carácter visible cuando el texto no cabe.
    pub scroll: usize,
}

#[derive(Clone, Debug)]
pub struct TextInput {
    text: String,
    /// Posición del cursor en caracteres (no bytes), 0..=len.
    cursor: usize,
    /// Extremo fijo de la selección. Si coincide con `cursor`, no hay selección.
    anchor: usize,
    scroll: usize,
    max_chars: usize,
    /// Tiempo acumulado para el parpadeo.
    pub blink: f32,
    /// Última geometría de dibujo; la fija el renderer.
    pub layout: Option<TextLayout>,
}

impl TextInput {
    pub fn new(max_chars: usize) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: 0,
            scroll: 0,
            max_chars: max_chars.max(1),
            blink: 0.0,
            layout: None,
        }
    }

    #[cfg(test)]
    pub fn with_text(text: impl Into<String>, max_chars: usize) -> Self {
        let mut input = Self::new(max_chars);
        input.set_text(text);
        input
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into().chars().filter(|c| !c.is_control()).collect();
        if self.text.chars().count() > self.max_chars {
            self.text = self.text.chars().take(self.max_chars).collect();
        }
        self.cursor = self.text.chars().count();
        self.anchor = self.cursor;
        self.scroll = 0;
        self.blink = 0.0;
        self.fit();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = 0;
        self.scroll = 0;
        self.blink = 0.0;
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn selection(&self) -> Option<(usize, usize)> {
        if self.anchor == self.cursor {
            None
        } else if self.anchor < self.cursor {
            Some((self.anchor, self.cursor))
        } else {
            Some((self.cursor, self.anchor))
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.len();
        self.blink = 0.0;
        self.fit();
    }

    pub fn set_cursor(&mut self, index: usize, extend: bool) {
        self.cursor = index.min(self.len());
        if !extend {
            self.anchor = self.cursor;
        }
        self.blink = 0.0;
        self.fit();
    }

    /// Inserta texto sustituyendo la selección. Los caracteres de control se
    /// descartan: el chat y los nombres son de una sola línea.
    pub fn insert_text(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        self.delete_selection();
        let room = self.max_chars.saturating_sub(self.len());
        if room == 0 {
            return;
        }
        let clean: String = clean.chars().take(room).collect();
        let byte = self.byte_index(self.cursor);
        self.text.insert_str(byte, &clean);
        self.cursor += clean.chars().count();
        self.anchor = self.cursor;
        self.blink = 0.0;
        self.fit();
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let from = self.byte_index(self.cursor - 1);
        let to = self.byte_index(self.cursor);
        self.text.replace_range(from..to, "");
        self.cursor -= 1;
        self.anchor = self.cursor;
        self.blink = 0.0;
        self.fit();
    }

    pub fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor >= self.len() {
            return;
        }
        let from = self.byte_index(self.cursor);
        let to = self.byte_index(self.cursor + 1);
        self.text.replace_range(from..to, "");
        self.anchor = self.cursor;
        self.blink = 0.0;
        self.fit();
    }

    /// Devuelve `true` si había selección y se borró.
    fn delete_selection(&mut self) -> bool {
        let Some((from, to)) = self.selection() else {
            return false;
        };
        let from_byte = self.byte_index(from);
        let to_byte = self.byte_index(to);
        self.text.replace_range(from_byte..to_byte, "");
        self.cursor = from;
        self.anchor = from;
        self.blink = 0.0;
        self.fit();
        true
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend {
            if let Some((from, _)) = self.selection() {
                self.set_cursor(from, false);
                return;
            }
        }
        let next = self.cursor.saturating_sub(1);
        self.set_cursor(next, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some((_, to)) = self.selection() {
                self.set_cursor(to, false);
                return;
            }
        }
        let next = (self.cursor + 1).min(self.len());
        self.set_cursor(next, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        self.set_cursor(i, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        self.set_cursor(i, extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.set_cursor(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        let end = self.len();
        self.set_cursor(end, extend);
    }

    pub fn copy(&self) -> bool {
        let Some((from, to)) = self.selection() else {
            return false;
        };
        let text: String = self.text.chars().skip(from).take(to - from).collect();
        clipboard_set(&text);
        true
    }

    pub fn cut(&mut self) -> bool {
        if !self.copy() {
            return false;
        }
        self.delete_selection();
        true
    }

    pub fn paste(&mut self) {
        if let Some(text) = clipboard_get() {
            self.insert_text(&text);
        }
    }

    /// Procesa una tecla de edición. Devuelve `true` si la consumió; las
    /// teclas de juego (WASD, etc.) siguen su curso normal.
    pub fn handle_key(&mut self, code: KeyCode, ctrl: bool, shift: bool) -> bool {
        match code {
            KeyCode::KeyA if ctrl => {
                self.select_all();
                true
            }
            KeyCode::KeyC if ctrl => self.copy(),
            KeyCode::KeyX if ctrl => self.cut(),
            KeyCode::KeyV if ctrl => {
                self.paste();
                true
            }
            KeyCode::Backspace => {
                self.backspace();
                true
            }
            KeyCode::Delete => {
                self.delete();
                true
            }
            KeyCode::ArrowLeft if ctrl => {
                self.move_word_left(shift);
                true
            }
            KeyCode::ArrowRight if ctrl => {
                self.move_word_right(shift);
                true
            }
            KeyCode::ArrowLeft => {
                self.move_left(shift);
                true
            }
            KeyCode::ArrowRight => {
                self.move_right(shift);
                true
            }
            KeyCode::Home => {
                self.home(shift);
                true
            }
            KeyCode::End => {
                self.end(shift);
                true
            }
            _ => false,
        }
    }

    /// Coloca el cursor a partir de una coordenada de pantalla. Se usa al
    /// hacer clic o arrastrar dentro del campo.
    pub fn place_cursor(&mut self, x: f32, extend: bool) {
        let Some(layout) = self.layout else {
            return;
        };
        let advance = (CHAR_ADVANCE * layout.pixel.max(1.0)).max(1.0);
        let visible = ((layout.width / advance).floor() as usize).max(1);
        let relative = ((x - layout.x) / advance).round();
        let index = if relative <= 0.0 {
            layout.scroll
        } else {
            layout.scroll + relative as usize
        };
        let index = index.min(self.len());
        let index = if index > layout.scroll + visible {
            (layout.scroll + visible).min(self.len())
        } else {
            index
        };
        self.set_cursor(index, extend);
    }

    /// Ajusta el desplazamiento para que el cursor quede visible. Se llama
    /// cada vez que cambia el texto o el tamaño del campo.
    pub fn fit(&mut self) {
        let Some(layout) = self.layout else {
            return;
        };
        let advance = (CHAR_ADVANCE * layout.pixel.max(1.0)).max(1.0);
        let visible = ((layout.width / advance).floor() as usize).max(1);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor > self.scroll + visible {
            self.scroll = self.cursor.saturating_sub(visible);
        }
        let max_scroll = self.len().saturating_sub(visible);
        self.scroll = self.scroll.min(max_scroll);
    }

    pub fn set_layout(&mut self, layout: TextLayout) {
        self.layout = Some(layout);
        self.fit();
        // `fit` puede cambiar el scroll; la geometría que usan `char_x` y
        // `place_cursor` debe reflejar el valor definitivo, no el de entrada.
        if let Some(layout) = &mut self.layout {
            layout.scroll = self.scroll;
        }
    }

    /// Posición X del borde izquierdo de un carácter, en píxeles de pantalla.
    pub fn char_x(&self, index: usize) -> f32 {
        let Some(layout) = self.layout else {
            return 0.0;
        };
        layout.x
            + index.saturating_sub(layout.scroll) as f32
                * (CHAR_ADVANCE * layout.pixel.max(1.0)).max(1.0)
    }

    pub fn cursor_visible(&self) -> bool {
        self.blink.rem_euclid(1.0) < 0.55
    }

    pub fn tick(&mut self, dt: f32) {
        self.blink = (self.blink + dt.max(0.0)).rem_euclid(1.0);
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_index)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextFieldId {
    Nickname,
    Chat,
    FindDirect,
    ServerName,
    ServerMap,
}

impl TextFieldId {
    pub const ALL: [TextFieldId; 5] = [
        TextFieldId::Nickname,
        TextFieldId::Chat,
        TextFieldId::FindDirect,
        TextFieldId::ServerName,
        TextFieldId::ServerMap,
    ];

    fn index(self) -> usize {
        match self {
            TextFieldId::Nickname => 0,
            TextFieldId::Chat => 1,
            TextFieldId::FindDirect => 2,
            TextFieldId::ServerName => 3,
            TextFieldId::ServerMap => 4,
        }
    }
}

/// Todos los campos editables del cliente. El foco es único: mientras el chat
/// está abierto, las teclas van al chat aunque el jugador esté en partida.
pub struct TextFields {
    fields: [TextInput; 5],
    focused: Option<TextFieldId>,
    dragging: Option<TextFieldId>,
}

impl Default for TextFields {
    fn default() -> Self {
        Self::new()
    }
}

impl TextFields {
    pub fn new() -> Self {
        Self {
            fields: [
                TextInput::new(16),
                TextInput::new(sf_common::chat::MAX_CHAT_CHARS),
                TextInput::new(64),
                TextInput::new(40),
                TextInput::new(40),
            ],
            focused: None,
            dragging: None,
        }
    }

    pub fn get(&self, id: TextFieldId) -> &TextInput {
        &self.fields[id.index()]
    }

    pub fn get_mut(&mut self, id: TextFieldId) -> &mut TextInput {
        &mut self.fields[id.index()]
    }

    pub fn focused(&self) -> Option<TextFieldId> {
        self.focused
    }

    pub fn focus(&mut self, id: TextFieldId) {
        self.focused = Some(id);
        let field = self.get_mut(id);
        field.blink = 0.0;
    }

    pub fn blur(&mut self) {
        self.focused = None;
        self.dragging = None;
    }

    pub fn clear_layouts(&mut self) {
        for field in &mut self.fields {
            field.layout = None;
        }
    }

    pub fn tick(&mut self, dt: f32) {
        for field in &mut self.fields {
            field.tick(dt);
        }
    }

    /// Si el clic cae dentro de un campo ya dibujado, le da el foco y coloca
    /// el cursor. Devuelve el campo afectado.
    pub fn press_at(&mut self, pos: (f32, f32), shift: bool) -> Option<TextFieldId> {
        for id in TextFieldId::ALL {
            let layout = {
                let field = self.get_mut(id);
                let Some(layout) = field.layout else {
                    continue;
                };
                layout
            };
            let height = 9.0 * layout.pixel.max(1.0);
            if pos.0 >= layout.x
                && pos.0 <= layout.x + layout.width
                && pos.1 >= layout.y
                && pos.1 <= layout.y + height
            {
                self.focused = Some(id);
                self.dragging = Some(id);
                let field = self.get_mut(id);
                field.place_cursor(pos.0, shift);
                field.blink = 0.0;
                return Some(id);
            }
        }
        None
    }

    pub fn drag_to(&mut self, pos: (f32, f32)) {
        if let Some(id) = self.dragging {
            self.get_mut(id).place_cursor(pos.0, true);
        }
    }

    pub fn release_drag(&mut self) {
        self.dragging = None;
    }

    pub fn handle_key(&mut self, code: KeyCode, ctrl: bool, shift: bool) -> bool {
        let Some(id) = self.focused else {
            return false;
        };
        self.get_mut(id).handle_key(code, ctrl, shift)
    }

    pub fn insert_text(&mut self, text: &str) -> bool {
        let Some(id) = self.focused else {
            return false;
        };
        self.get_mut(id).insert_text(text);
        true
    }

    /// ¿El foco está en un campo que pertenece al menú (no al chat)?
    pub fn menu_focus(&self) -> Option<TextFieldId> {
        self.focused.filter(|id| *id != TextFieldId::Chat)
    }
}

fn clipboard_set(text: &str) {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        if clipboard.set_text(text.to_string()).is_ok() {
            return;
        }
    }
    clipboard_command_set(text);
}

fn clipboard_get() -> Option<String> {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        if let Ok(text) = clipboard.get_text() {
            return Some(text);
        }
    }
    clipboard_command_get()
}

#[cfg(target_os = "linux")]
fn clipboard_command_set(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    for (program, args) in [
        ("wl-copy", vec![]),
        ("xclip", vec!["-selection", "clipboard"]),
        ("xsel", vec!["--clipboard", "--input"]),
    ] {
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_ok() {
                let _ = child.wait();
                return;
            }
        }
        let _ = child.wait();
    }
}

#[cfg(target_os = "linux")]
fn clipboard_command_get() -> Option<String> {
    use std::process::Command;

    for (program, args) in [
        ("wl-paste", vec!["--no-newline"]),
        ("xclip", vec!["-selection", "clipboard", "-o"]),
        ("xsel", vec!["--clipboard", "--output"]),
    ] {
        if let Ok(output) = Command::new(program).args(args).output() {
            if output.status.success() {
                return Some(String::from_utf8_lossy(&output.stdout).to_string());
            }
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn clipboard_command_set(_text: &str) {}

#[cfg(not(target_os = "linux"))]
fn clipboard_command_get() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserta_y_borra_respetando_la_seleccion() {
        let mut input = TextInput::new(10);
        input.insert_text("hola");
        assert_eq!(input.text(), "hola");
        input.set_cursor(1, false);
        input.set_cursor(3, true);
        assert_eq!(input.selection(), Some((1, 3)));
        input.insert_text("X");
        assert_eq!(input.text(), "hXa");
        assert_eq!(input.cursor(), 2);
        input.backspace();
        assert_eq!(input.text(), "ha");
    }

    #[test]
    fn limite_de_caracteres_y_sin_controles() {
        let mut input = TextInput::new(4);
        input.insert_text("a\nbcdef");
        assert_eq!(input.text(), "abcd");
        input.select_all();
        input.insert_text("xy");
        assert_eq!(input.text(), "xy");
    }

    #[test]
    fn navegacion_por_palabras_y_extremos() {
        let mut input = TextInput::with_text("uno dos tres", 40);
        input.home(false);
        input.move_word_right(false);
        assert_eq!(input.cursor(), 4);
        input.end(false);
        input.move_word_left(false);
        assert_eq!(input.cursor(), 8);
        input.select_all();
        assert_eq!(input.selection(), Some((0, 12)));
    }

    #[test]
    fn coloca_el_cursor_con_la_geometria() {
        let mut input = TextInput::with_text("abcdef", 20);
        input.set_layout(TextLayout {
            x: 10.0,
            y: 10.0,
            width: 60.0,
            pixel: 1.0,
            scroll: 0,
        });
        input.place_cursor(10.0 + 3.0 * CHAR_ADVANCE, false);
        assert_eq!(input.cursor(), 3);
        input.place_cursor(10.0, false);
        assert_eq!(input.cursor(), 0);
    }
}
