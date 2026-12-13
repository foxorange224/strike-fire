//! Consultas de colisión compartidas por el jugador y las granadas.
//!
//! El mundo es estático y todo son AABB, así que no hace falta un motor de
//! física general: basta con recolectar los sólidos cercanos y barrer un eje
//! cada vez. Tener estas funciones en un solo sitio evita que la granada del
//! servidor y la del cliente acaben con reglas distintas.

use glam::Vec3;

use crate::consts::{BLOCK_SIZE, COLLISION_EPSILON};
use crate::physics::Aabb;
use crate::world::{FLOOR_THICKNESS, FLOOR_TOP, World};

/// Rellena `solids` con los sólidos que solapan `bounds`: bloques del mapa y
/// baldosas del piso (menos los huecos). Sin asignaciones por bloque.
pub fn collect_solids(world: &World, bounds: Aabb, solids: &mut Vec<Aabb>) {
    solids.clear();
    let bounds = bounds.expanded(COLLISION_EPSILON);

    for block in &world.blocks {
        let solid = Aabb::from_block(block);
        if solid.intersects(bounds) {
            solids.push(solid);
        }
    }

    let floor = &world.floor;
    let floor_bottom = FLOOR_TOP - FLOOR_THICKNESS;
    if bounds.min.y >= FLOOR_TOP || bounds.max.y <= floor_bottom {
        return;
    }

    let tiles_x = ((floor.max.x - floor.min.x) / BLOCK_SIZE).round() as i32;
    let tiles_z = ((floor.max.y - floor.min.y) / BLOCK_SIZE).round() as i32;
    if tiles_x <= 0 || tiles_z <= 0 {
        return;
    }

    let i0 = ((bounds.min.x - floor.min.x) / BLOCK_SIZE).floor() as i32;
    let i1 = ((bounds.max.x - floor.min.x) / BLOCK_SIZE).ceil() as i32 - 1;
    let j0 = ((bounds.min.z - floor.min.y) / BLOCK_SIZE).floor() as i32;
    let j1 = ((bounds.max.z - floor.min.y) / BLOCK_SIZE).ceil() as i32 - 1;

    for i in i0.clamp(0, tiles_x - 1)..=i1.clamp(0, tiles_x - 1) {
        for j in j0.clamp(0, tiles_z - 1)..=j1.clamp(0, tiles_z - 1) {
            let x = floor.min.x + i as f32 * BLOCK_SIZE;
            let z = floor.min.y + j as f32 * BLOCK_SIZE;
            let center = glam::Vec2::new(x + BLOCK_SIZE * 0.5, z + BLOCK_SIZE * 0.5);
            if world.is_hole(center) {
                continue;
            }
            let tile = Aabb::new(
                Vec3::new(x, floor_bottom, z),
                Vec3::new(x + BLOCK_SIZE, FLOOR_TOP, z + BLOCK_SIZE),
            );
            // Las coordenadas se recortan al rango de baldosas; una caja muy
            // lejos del mapa no debe “engancharse” con la baldosa del borde.
            if tile.intersects(bounds) {
                solids.push(tile);
            }
        }
    }
}

/// Recorta `delta` a lo largo de `axis` contra `solids`.
///
/// Devuelve `(desplazamiento_permitido, chocó)`. `shrink` deja
/// `COLLISION_EPSILON` de holgura contra la cara; hacia abajo no se usa, para
/// que el jugador quede apoyado exactamente en el suelo.
pub fn resolve_axis(
    aabb: Aabb,
    delta: f32,
    axis: usize,
    solids: &[Aabb],
    shrink: bool,
) -> (f32, bool) {
    if delta == 0.0 {
        return (0.0, false);
    }

    let mut allowed = delta;
    let mut hit = false;
    for solid in solids {
        if let Some(gap) = swept_gap(aabb, *solid, delta, axis) {
            allowed = if delta > 0.0 {
                allowed.min(gap)
            } else {
                allowed.max(gap)
            };
            hit = true;
        }
    }

    if hit && shrink {
        allowed -= COLLISION_EPSILON * delta.signum();
        allowed = if delta > 0.0 {
            allowed.max(0.0)
        } else {
            allowed.min(0.0)
        };
    }

    (allowed, hit)
}

/// Distancia libre hasta `other` al moverse `delta` por `axis`, si estorba.
///
/// Además del hueco estricto se acepta una penetración de hasta
/// `COLLISION_EPSILON`. Sin esa tolerancia, una caja que gira (la granada) y
/// queda unas micras dentro del piso veía un hueco positivo, ignoraba el
/// sólido y lo atravesaba en el siguiente tick. El límite es pequeño para no
/// confundir una pared lateral con un apoyo bajo los pies.
fn swept_gap(aabb: Aabb, other: Aabb, delta: f32, axis: usize) -> Option<f32> {
    use crate::physics::aabb::component;

    if !aabb.overlaps_other_axes(other, axis) {
        return None;
    }
    if delta > 0.0 {
        let gap = component(other.min, axis) - component(aabb.max, axis);
        (gap >= -COLLISION_EPSILON && gap < delta).then_some(gap)
    } else {
        let gap = component(other.max, axis) - component(aabb.min, axis);
        (gap <= COLLISION_EPSILON && gap > delta).then_some(gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Piso de -1 a 0 en Y, ancho en XZ.
    fn floor() -> Aabb {
        Aabb::new(Vec3::new(-2.0, -1.0, -2.0), Vec3::new(2.0, 0.0, 2.0))
    }

    #[test]
    fn una_penetracion_minima_no_deja_caer_a_traves_del_piso() {
        let solids = [floor()];
        // La caja se ha quedado 0.5 mm dentro del piso al girar.
        let aabb = Aabb::new(Vec3::new(-0.2, -0.0005, -0.2), Vec3::new(0.2, 0.9, 0.2));

        let (dy, hit) = resolve_axis(aabb, -0.1, 1, &solids, true);
        assert!(hit, "el piso debe detectarse con la caja ya penetrada");
        assert_eq!(dy, 0.0, "no debe permitirse seguir cayendo");
    }

    #[test]
    fn saltar_apoyado_en_el_piso_no_se_bloquea() {
        let solids = [floor()];
        let aabb = Aabb::new(Vec3::new(-0.2, 0.0, -0.2), Vec3::new(0.2, 0.9, 0.2));

        let (dy, hit) = resolve_axis(aabb, 0.1, 1, &solids, true);
        assert!(!hit, "el piso queda detrás al subir");
        assert_eq!(dy, 0.1);
    }
}
