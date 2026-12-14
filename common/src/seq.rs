//! Comparación de secuencias `u32` con *wrap*.
//!
//! Los números de input, los snapshots y las revisiones del mundo pueden dar
//! la vuelta en una sesión larga. Comparar con `>` deja de ser correcto justo
//! en ese punto, así que cliente y servidor usan siempre [`is_newer`].

/// `true` si `candidate` es posterior a `current` en aritmética de `u32`.
///
/// Se considera posterior todo lo que esté a menos de medio rango por delante.
/// La diferencia de exactamente medio rango es ambigua y se rechaza.
pub fn is_newer(candidate: u32, current: u32) -> bool {
    candidate != current && candidate.wrapping_sub(current) < u32::MAX / 2
}

/// `true` si `candidate` es anterior o igual a `current`.
pub fn is_older_or_equal(candidate: u32, current: u32) -> bool {
    !is_newer(candidate, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orden_normal() {
        assert!(is_newer(1, 0));
        assert!(is_newer(2, 1));
        assert!(is_newer(100, 99));
        assert!(!is_newer(1, 2));
        assert!(!is_newer(7, 7));
    }

    #[test]
    fn orden_al_dar_la_vuelta() {
        assert!(is_newer(0, u32::MAX));
        assert!(is_newer(1, u32::MAX));
        assert!(is_newer(2, u32::MAX - 1));
        assert!(!is_newer(u32::MAX, 0));
        assert!(!is_newer(u32::MAX - 1, 1));
    }

    #[test]
    fn medio_rango_es_ambiguo_y_se_rechaza() {
        let half = u32::MAX / 2;
        assert!(!is_newer(half, 0));
        assert!(!is_newer(0, half));
    }

    #[test]
    fn older_or_equal_es_el_complemento() {
        assert!(is_older_or_equal(5, 5));
        assert!(is_older_or_equal(4, 5));
        assert!(!is_older_or_equal(6, 5));
        assert!(is_older_or_equal(u32::MAX, 0));
    }
}
