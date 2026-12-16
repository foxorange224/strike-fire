//! Teclado en pantalla para el táctil.
//!
//! winit 0.30 en Android no entrega el texto del IME del sistema: el backend
//! nativo no implementa `InputConnection`, así que las teclas suaves no
//! generan ni `Ime::Commit` ni eventos de teclado con carácter. En su lugar,
//! el chat y los campos de texto se escriben con este teclado QWERTY propio.
//!
//! Como con `TouchLayout`, la geometría es pura (sin GL ni winit): el
//! renderer la dibuja y la app hace el hit-test con el mismo cálculo, así el
//! toque y lo que se ve nunca se desincronizan.

use crate::touch::Rect;

/// Tecla del teclado en pantalla.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Letra o dígito; se escribe en minúscula y `MAYÚS` la sube.
    Char(char),
    /// Mayúsculas para la siguiente letra.
    Shift,
    /// Prefijo de acento: `´` + vocal (o `n`) produce á/é/í/ó/ú/ñ.
    Compose,
    Backspace,
    Space,
    /// Envía el chat; en un campo de menú, oculta el teclado.
    Enter,
    /// Cierra el chat; en un campo de menú, oculta el teclado.
    Close,
}

/// Qué debe hacer la app tras pulsar una tecla.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    Text(String),
    Backspace,
    Enter,
    Close,
    /// Cambió MAYÚS/acentos: solo hay que redibujar.
    State,
}

/// Estado transitorio del teclado. Vive en la app y se reinicia en cuanto el
/// teclado se oculta, para que MAYÚS no se quede pillado entre partidas.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardState {
    pub shift: bool,
    pub compose: bool,
}

impl KeyboardState {
    /// Aplica una pulsación y devuelve qué debe hacer la app. El desplazamiento
    /// de MAYÚS y del acento se consume al escribir, como en los teclados
    /// táctiles de sistema.
    pub fn press(&mut self, key: Key) -> Press {
        match key {
            Key::Char(c) => {
                let compose = std::mem::take(&mut self.compose);
                let c = if compose {
                    match c {
                        'a' => 'á',
                        'e' => 'é',
                        'i' => 'í',
                        'o' => 'ó',
                        'u' => 'ú',
                        'n' => 'ñ',
                        other => other,
                    }
                } else {
                    c
                };
                let text = if self.shift {
                    self.shift = false;
                    c.to_uppercase().collect()
                } else {
                    c.to_string()
                };
                Press::Text(text)
            }
            Key::Shift => {
                self.shift = !self.shift;
                Press::State
            }
            Key::Compose => {
                self.compose = !self.compose;
                Press::State
            }
            Key::Backspace => Press::Backspace,
            Key::Space => Press::Text(" ".to_string()),
            Key::Enter => Press::Enter,
            Key::Close => Press::Close,
        }
    }
}

/// Texto de una tecla para el renderer. `enter` es «ENVIAR» en el chat y
/// «LISTO» en los campos de menú.
pub fn key_label(key: Key, state: KeyboardState, enter: &str) -> String {
    match key {
        Key::Char(c) if state.shift => c.to_uppercase().collect(),
        Key::Char(c) => c.to_string(),
        Key::Shift => "MAYÚS".to_string(),
        Key::Compose => "ACENTO".to_string(),
        Key::Backspace => "BORRAR".to_string(),
        Key::Space => "ESPACIO".to_string(),
        Key::Enter => enter.to_string(),
        Key::Close => "CERRAR".to_string(),
    }
}

/// Geometría del teclado para un tamaño de pantalla: cinco filas ancladas al
/// borde inferior.
#[derive(Clone, Debug)]
pub struct KeyboardLayout {
    /// Todo el teclado; su borde superior es donde se apoya el chat.
    pub rect: Rect,
    keys: Vec<(Key, Rect)>,
}

fn inside(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.0 && x <= rect.0 + rect.2 && y >= rect.1 && y <= rect.1 + rect.3
}

/// Empuja una fila de teclas con pesos relativos (1.0 = tecla normal).
fn push_row(
    keys: &mut Vec<(Key, Rect)>,
    x0: f32,
    y: f32,
    height: f32,
    gap: f32,
    avail: f32,
    items: &[(Key, f32)],
) {
    let weight: f32 = items.iter().map(|(_, w)| *w).sum();
    let unit = (avail - gap * (items.len() as f32 - 1.0)) / weight;
    let mut x = x0;
    for (key, w) in items {
        let width = unit * w;
        keys.push((*key, (x, y, width, height)));
        x += width + gap;
    }
}

/// Una fila de dígitos o letras, todos del mismo ancho.
fn chars_row(items: &str) -> Vec<(Key, f32)> {
    items.chars().map(|c| (Key::Char(c), 1.0)).collect()
}

impl KeyboardLayout {
    /// Geometría para `width × height` con la escala de UI dada. El alto es
    /// 36 % de la pantalla (acotado), suficiente para cinco filas de dedos.
    pub fn with_size(width: f32, height: f32, scale: f32) -> Self {
        let px = scale.max(1.0);
        let margin = 6.0 * px;
        let gap = 5.0 * px;
        let pad = 4.0 * px;
        let kb_h = (height * 0.36).clamp(170.0, 300.0 * px);
        let top = (height - kb_h).max(0.0);
        let row_h = ((kb_h - pad * 2.0 - gap * 4.0) / 5.0).max(24.0);
        let avail = (width - margin * 2.0).max(60.0);

        let mut keys = Vec::new();
        let mut y = top + pad;
        push_row(
            &mut keys,
            margin,
            y,
            row_h,
            gap,
            avail,
            &chars_row("1234567890"),
        );
        y += row_h + gap;
        push_row(
            &mut keys,
            margin,
            y,
            row_h,
            gap,
            avail,
            &chars_row("qwertyuiop"),
        );
        y += row_h + gap;
        push_row(
            &mut keys,
            margin,
            y,
            row_h,
            gap,
            avail,
            &chars_row("asdfghjklñ"),
        );
        y += row_h + gap;

        // Fila 4: MAYÚS, z..m y BORRAR, con los extremos más anchos.
        let mut home: Vec<(Key, f32)> = vec![(Key::Shift, 1.5)];
        home.extend(chars_row("zxcvbnm"));
        home.push((Key::Backspace, 1.5));
        push_row(&mut keys, margin, y, row_h, gap, avail, &home);
        y += row_h + gap;

        // Fila 5: acento, puntuación, espacio, envío y cierre.
        push_row(
            &mut keys,
            margin,
            y,
            row_h,
            gap,
            avail,
            &[
                (Key::Compose, 1.0),
                (Key::Char(','), 1.0),
                (Key::Char('.'), 1.0),
                (Key::Char('/'), 1.0),
                (Key::Space, 3.0),
                (Key::Enter, 2.0),
                (Key::Close, 1.0),
            ],
        );

        Self {
            rect: (0.0, top, width, kb_h),
            keys,
        }
    }

    /// Tecla bajo un punto, si lo hay.
    pub fn hit(&self, x: f32, y: f32) -> Option<Key> {
        self.keys
            .iter()
            .find(|(_, rect)| inside(*rect, x, y))
            .map(|(key, _)| *key)
    }

    /// Todas las teclas con su rectángulo, para que el renderer las dibuje.
    pub fn keys(&self) -> &[(Key, Rect)] {
        &self.keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> KeyboardLayout {
        KeyboardLayout::with_size(1520.0, 720.0, 1.5)
    }

    #[test]
    fn las_teclas_caben_dentro_del_teclado() {
        let kb = layout();
        let (kx, ky, kw, kh) = kb.rect;
        assert_eq!(ky + kh, 720.0, "el teclado toca el borde inferior");
        for (key, rect) in kb.keys() {
            assert!(
                rect.0 >= kx
                    && rect.1 >= ky
                    && rect.0 + rect.2 <= kx + kw + 0.5
                    && rect.1 + rect.3 <= ky + kh + 0.5,
                "{key:?} se sale del teclado"
            );
        }
    }

    #[test]
    fn todas_las_teclas_son_pulsables_sin_solapes() {
        let kb = layout();
        assert_eq!(kb.keys().len(), 46, "4 filas de 10 + 9 + 7 teclas");
        for (key, rect) in kb.keys() {
            let cx = rect.0 + rect.2 * 0.5;
            let cy = rect.1 + rect.3 * 0.5;
            assert_eq!(kb.hit(cx, cy), Some(*key), "fallo al pulsar {key:?}");
            // Ningún centro cae dentro de otra tecla.
            for (other, r2) in kb.keys() {
                if other != key && inside(*r2, cx, cy) {
                    panic!("{key:?} y {other:?} se solapan");
                }
            }
        }
    }

    #[test]
    fn fuera_del_teclado_no_hay_tecla() {
        let kb = layout();
        assert_eq!(kb.hit(10.0, 10.0), None, "arriba del todo no hay nada");
        assert_eq!(kb.hit(760.0, 300.0), None, "en medio de la pantalla");
    }

    #[test]
    fn mayusculas_se_consumen_al_escribir() {
        let mut state = KeyboardState::default();
        assert_eq!(state.press(Key::Shift), Press::State);
        assert!(state.shift);
        assert_eq!(state.press(Key::Char('h')), Press::Text("H".to_string()));
        assert!(!state.shift, "MAYÚS no debe quedarse activo");
        assert_eq!(
            state.press(Key::Char('h')),
            Press::Text("h".to_string()),
            "sin MAYÚS se escribe en minúscula"
        );
    }

    #[test]
    fn el_acento_compone_sobre_vocales_y_enye() {
        let mut state = KeyboardState::default();
        assert_eq!(state.press(Key::Compose), Press::State);
        assert!(state.compose);
        assert_eq!(state.press(Key::Char('e')), Press::Text("é".to_string()));
        assert!(!state.compose, "el acento se consume al escribir");

        state.press(Key::Compose);
        assert_eq!(state.press(Key::Char('n')), Press::Text("ñ".to_string()));

        state.press(Key::Compose);
        assert_eq!(
            state.press(Key::Char('x')),
            Press::Text("x".to_string()),
            "una consonante sin vocal se escribe tal cual"
        );
    }

    #[test]
    fn el_acento_con_mayuscula_produce_mayuscula_acentuada() {
        let mut state = KeyboardState::default();
        state.press(Key::Shift);
        state.press(Key::Compose);
        assert_eq!(state.press(Key::Char('a')), Press::Text("Á".to_string()));
        assert!(!state.shift, "MAYÚS también se consume con acento");
    }

    #[test]
    fn las_acciones_no_escriben_nada() {
        let mut state = KeyboardState::default();
        assert_eq!(state.press(Key::Backspace), Press::Backspace);
        assert_eq!(state.press(Key::Enter), Press::Enter);
        assert_eq!(state.press(Key::Close), Press::Close);
        assert_eq!(state.press(Key::Space), Press::Text(" ".to_string()));
        // Un segundo toque en ACENTO cancela el prefijo.
        state.press(Key::Compose);
        state.press(Key::Compose);
        assert!(!state.compose);
    }
}
