//! Cajas alineadas a los ejes (AABB).
//!
//! Todo en el juego —jugador, bloques, baldosas del piso— es una AABB. Las
//! colisiones se resuelven barriendo un eje cada vez contra estas cajas.

use glam::Vec3;

use crate::world::Block;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// Caja del jugador a partir de la posición de sus **pies** (centro en XZ).
    pub fn from_feet(feet: Vec3, width: f32, height: f32) -> Self {
        let half = width * 0.5;
        Self::new(
            Vec3::new(feet.x - half, feet.y, feet.z - half),
            Vec3::new(feet.x + half, feet.y + height, feet.z + half),
        )
    }

    pub fn from_block(block: &Block) -> Self {
        Self::new(block.min, block.max)
    }

    pub fn translated(self, delta: Vec3) -> Self {
        Self::new(self.min + delta, self.max + delta)
    }

    /// Caja mínima que contiene a ambas (región barrida por un desplazamiento).
    pub fn union(self, other: Self) -> Self {
        Self::new(self.min.min(other.min), self.max.max(other.max))
    }

    pub fn expanded(self, amount: f32) -> Self {
        Self::new(
            self.min - Vec3::splat(amount),
            self.max + Vec3::splat(amount),
        )
    }

    pub fn size(self) -> Vec3 {
        self.max - self.min
    }

    /// Solapamiento estricto: tocar una cara no cuenta como penetrar.
    pub fn intersects(self, other: Self) -> bool {
        self.min.x < other.max.x
            && self.max.x > other.min.x
            && self.min.y < other.max.y
            && self.max.y > other.min.y
            && self.min.z < other.max.z
            && self.max.z > other.min.z
    }

    /// ¿Solapan las proyecciones en los dos ejes distintos de `axis`
    /// (0 = X, 1 = Y, 2 = Z)?
    pub fn overlaps_other_axes(self, other: Self, axis: usize) -> bool {
        let (a, b) = match axis {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        };
        component(self.min, a) < component(other.max, a)
            && component(self.max, a) > component(other.min, a)
            && component(self.min, b) < component(other.max, b)
            && component(self.max, b) > component(other.min, b)
    }
}

/// Acceso por índice a un componente de `Vec3` (0 = X, 1 = Y, 2 = Z).
pub fn component(v: Vec3, axis: usize) -> f32 {
    match axis {
        0 => v.x,
        1 => v.y,
        _ => v.z,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_caja_del_jugador_se_centra_en_xz() {
        let aabb = Aabb::from_feet(Vec3::new(1.0, 2.0, 3.0), 0.6, 1.8);
        assert!((aabb.min.x - 0.7).abs() < 1e-6);
        assert!((aabb.max.z - 3.3).abs() < 1e-6);
        assert!((aabb.min.y - 2.0).abs() < 1e-6);
        assert!((aabb.max.y - 3.8).abs() < 1e-6);
    }

    #[test]
    fn dos_cajas_que_solo_se_tocan_no_solapan() {
        let a = Aabb::new(Vec3::ZERO, Vec3::ONE);
        let b = Aabb::new(Vec3::new(1.0, 0.0, 0.0), Vec3::new(2.0, 1.0, 1.0));
        assert!(!a.intersects(b));
        assert!(a.translated(Vec3::new(0.5, 0.0, 0.0)).intersects(b));
    }

    #[test]
    fn el_union_cubre_los_dos_extremos() {
        let a = Aabb::new(Vec3::ZERO, Vec3::ONE);
        let b = a.translated(Vec3::new(4.0, -2.0, 0.0));
        let u = a.union(b);
        assert_eq!(u.min, Vec3::new(0.0, -2.0, 0.0));
        assert_eq!(u.max, Vec3::new(5.0, 1.0, 1.0));
    }
}
