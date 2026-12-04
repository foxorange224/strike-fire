//! Dibujo de un campo de texto con cursor, selección y desplazamiento.
//!
//! Se usa en el chat, el apodo, la IP y los nombres de servidor/mapa. El
//! renderer fija la geometría (`set_layout`) para que el ratón pueda colocar
//! el cursor con las mismas coordenadas que se ven en pantalla.

use crate::render::hud::Hud;
use crate::ui::{CHAR_ADVANCE, TextInput, TextLayout};

/// Dibuja el contenido visible de `field` dentro de un rectángulo. El fondo y
/// el borde los pinta quien llama, porque cambian entre chat y menús.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_input(
    hud: &mut Hud,
    field: &mut TextInput,
    x: f32,
    y: f32,
    width: f32,
    pixel: f32,
    focused: bool,
    text_color: [f32; 4],
    placeholder: &str,
) {
    let pixel = pixel.round().max(1.0);
    let width = width.max((CHAR_ADVANCE * pixel).max(1.0));
    field.set_layout(TextLayout {
        x,
        y,
        width,
        pixel,
        scroll: field.scroll(),
    });

    let chars: Vec<char> = field.text().chars().collect();
    let visible = visible_chars(width, pixel);
    let start = field.scroll().min(chars.len());
    let end = (start + visible).min(chars.len());

    if let Some((from, to)) = field.selection() {
        let from = from.clamp(start, end);
        let to = to.clamp(start, end);
        if to > from {
            let sx = field.char_x(from).max(x);
            let ex = field.char_x(to).min(x + width);
            if ex > sx {
                hud.rect(
                    sx.round(),
                    (y - pixel).round(),
                    (ex - sx).max(1.0),
                    9.0 * pixel,
                    [0.28, 0.48, 0.82, 0.75],
                );
            }
        }
    }

    if chars.is_empty() {
        let px = hud.text_pixel_to_fit(width, placeholder).min(pixel);
        hud.text(
            x.round(),
            y.round(),
            px,
            [0.55, 0.6, 0.7, 0.85],
            placeholder,
        );
    } else {
        let shown: String = chars[start..end].iter().collect();
        hud.text(x.round(), y.round(), pixel, text_color, &shown);
    }

    if focused && field.cursor_visible() {
        let cursor_x = field.char_x(field.cursor()).clamp(x, x + width);
        hud.rect(
            cursor_x.round(),
            (y - pixel).round(),
            pixel.max(1.0),
            9.0 * pixel,
            [0.98, 0.99, 1.0, 0.92],
        );
    }
}

/// Ancho de un campo en caracteres visibles. Útil para decidir si hace falta
/// desplazamiento o para calcular el tamaño del panel.
pub fn visible_chars(width: f32, pixel: f32) -> usize {
    let advance = (CHAR_ADVANCE * pixel.round().max(1.0)).max(1.0);
    ((width / advance).floor() as usize).max(1)
}
