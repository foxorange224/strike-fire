//! Nombres de jugador compartidos entre cliente y servidor.
//!
//! El servidor es la autoridad: sanea el nombre del handshake, evita vacíos y
//! resuelve duplicados. El cliente aplica la misma sanitización al editar el
//! campo para que lo que ve sea lo que se enviará.

/// Longitud máxima en caracteres (no bytes): la fuente pixel-art y la tabla de
/// TAB necesitan un límite estable.
pub const MAX_NICK_CHARS: usize = 16;

/// Limpia un nombre recibido del usuario:
/// - quita espacios al principio/final y colapsa los interiores,
/// - elimina caracteres de control (saltos de línea, tabuladores, NUL...),
/// - limita a [`MAX_NICK_CHARS`] caracteres,
/// - si queda vacío usa `fallback` (normalmente "Jugador").
pub fn sanitize_nickname(raw: &str, fallback: &str) -> String {
    fn clean(raw: &str) -> String {
        let mut out = String::new();
        let mut last_space = false;
        let mut count = 0;
        for ch in raw.trim().chars() {
            if count >= MAX_NICK_CHARS {
                break;
            }
            if ch.is_control() {
                continue;
            }
            if ch.is_whitespace() {
                if !out.is_empty() && !last_space {
                    out.push(' ');
                    last_space = true;
                    count += 1;
                }
            } else {
                out.push(ch);
                last_space = false;
                count += 1;
            }
        }
        out.trim().to_string()
    }

    let cleaned = clean(raw);
    if cleaned.is_empty() {
        let fallback = clean(fallback);
        if fallback.is_empty() {
            "Jugador".to_string()
        } else {
            fallback
        }
    } else {
        cleaned
    }
}

/// Devuelve un nombre que no choque con los ya usados. La comparación ignora
/// mayúsculas y acentos no se normalizan (el cliente sí los pinta sin acento),
/// así que "Ana" y "ana" cuentan como el mismo nombre.
pub fn unique_nickname<I>(base: &str, taken: I) -> String
where
    I: IntoIterator<Item = String>,
{
    let base = sanitize_nickname(base, "Jugador");
    let taken: Vec<String> = taken.into_iter().map(|n| n.to_lowercase()).collect();
    if !taken.iter().any(|n| n == &base.to_lowercase()) {
        return base;
    }

    for suffix in 2..10_000u32 {
        let suffix = suffix.to_string();
        let keep = MAX_NICK_CHARS.saturating_sub(suffix.chars().count()).max(1);
        let stem: String = base.chars().take(keep).collect();
        let candidate = format!("{stem}{suffix}");
        if !taken.iter().any(|n| n == &candidate.to_lowercase()) {
            return candidate;
        }
    }

    // Imposible en la práctica con el aforo máximo de 64, pero nunca devolver
    // un nombre vacío ni entrar en un bucle infinito.
    let digest = base
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32))
        % 10_000;
    format!("J{digest:04}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limpia_vacios_y_caracteres_de_control() {
        assert_eq!(sanitize_nickname("   ", "Jugador"), "Jugador");
        assert_eq!(sanitize_nickname("\t\n\0", "Jugador"), "Jugador");
        assert_eq!(sanitize_nickname("  Ana   María  ", "Jugador"), "Ana María");
    }

    #[test]
    fn limita_la_longitud_por_caracteres() {
        let name = sanitize_nickname("abcdefghijklmnopqrstuvwxyz", "Jugador");
        assert_eq!(name.chars().count(), MAX_NICK_CHARS);
        assert_eq!(name, "abcdefghijklmnop");
    }

    #[test]
    fn resuelve_duplicados_sin_pasar_del_limite() {
        let taken = vec!["Ana".to_string(), "ana".to_string()];
        assert_eq!(unique_nickname("Ana", taken), "Ana2");
        let long = "abcdefghijklmnop".to_string();
        let taken = vec![long.clone()];
        let next = unique_nickname(&long, taken);
        assert_eq!(next.chars().count(), MAX_NICK_CHARS);
        assert_eq!(next, "abcdefghijklmno2");
    }

    #[test]
    fn deja_pasar_un_nombre_libre() {
        assert_eq!(unique_nickname("Nueva", Vec::new()), "Nueva");
    }
}
