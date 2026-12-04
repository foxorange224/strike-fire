//! Zonas de impacto y consultas de golpe.
//!
//! El servidor es la autoridad del daño: aquí viven las cajas locales del
//! jugador, el rayo de melee y la zona más cercana a una explosión. El cliente
//! solo usa `HitZone` para reproducir el ragdoll y para etiquetar el feedback.
//!
//! Las cajas están en el espacio local del jugador (pies en el origen, `+X` a
//! su derecha, `-Z` hacia delante). Para consultarlas se gira el rayo por la
//! guiñada del jugador, así que el cuerpo puede estar de lado sin que las zonas
//! dejen de coincidir con el modelo.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::consts::PLAYER_EYE_HEIGHT;

/// Parte del cuerpo alcanzada por un golpe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HitZone {
    Head,
    Torso,
    LeftArm,
    RightArm,
    LeftLeg,
    RightLeg,
}

impl HitZone {
    pub const ALL: [HitZone; 6] = [
        HitZone::Head,
        HitZone::Torso,
        HitZone::LeftArm,
        HitZone::RightArm,
        HitZone::LeftLeg,
        HitZone::RightLeg,
    ];

    /// Multiplicador de daño. La cabeza castiga, las extremidades perdonan.
    pub fn multiplier(self) -> f32 {
        match self {
            HitZone::Head => 2.0,
            HitZone::Torso => 1.0,
            HitZone::LeftArm | HitZone::RightArm => 0.5,
            HitZone::LeftLeg | HitZone::RightLeg => 0.6,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HitZone::Head => "cabeza",
            HitZone::Torso => "torso",
            HitZone::LeftArm => "brazo izquierdo",
            HitZone::RightArm => "brazo derecho",
            HitZone::LeftLeg => "pierna izquierda",
            HitZone::RightLeg => "pierna derecha",
        }
    }

    /// Índice de la parte correspondiente en el modelo del cliente
    /// (`player::PARTS`): cabeza, torso, brazo derecho, brazo izquierdo,
    /// pierna derecha, pierna izquierda.
    pub fn model_part(self) -> usize {
        match self {
            HitZone::Head => 0,
            HitZone::Torso => 1,
            HitZone::RightArm => 2,
            HitZone::LeftArm => 3,
            HitZone::RightLeg => 4,
            HitZone::LeftLeg => 5,
        }
    }
}

/// Caja de una zona, en espacio local del jugador.
#[derive(Clone, Copy, Debug)]
pub struct Hitbox {
    pub zone: HitZone,
    pub min: Vec3,
    pub max: Vec3,
}

/// Impacto de un rayo contra una zona.
#[derive(Clone, Copy, Debug)]
pub struct ZoneHit {
    pub zone: HitZone,
    /// Distancia a lo largo de la dirección (normalizada).
    pub distance: f32,
    /// Punto de impacto en coordenadas del mundo.
    pub point: Vec3,
}

/// Cajas de las seis zonas. La altura se comprime al agacharse usando la altura
/// de los ojos, que el servidor ya conoce por el estado del jugador.
pub fn hitboxes(eye_height: f32) -> [Hitbox; 6] {
    let scale = (eye_height / PLAYER_EYE_HEIGHT).clamp(0.70, 1.0);
    let y = |value: f32| value * scale;
    [
        // Cabeza: algo más ancha que el cubo de 8 px para que un roce lateral
        // cuente, pero sin invadir el torso.
        Hitbox {
            zone: HitZone::Head,
            min: Vec3::new(-0.30, y(1.38), -0.30),
            max: Vec3::new(0.30, y(1.80), 0.30),
        },
        Hitbox {
            zone: HitZone::Torso,
            min: Vec3::new(-0.34, y(0.68), -0.20),
            max: Vec3::new(0.34, y(1.42), 0.20),
        },
        Hitbox {
            zone: HitZone::LeftArm,
            min: Vec3::new(-0.72, y(0.56), -0.18),
            max: Vec3::new(-0.34, y(1.36), 0.18),
        },
        Hitbox {
            zone: HitZone::RightArm,
            min: Vec3::new(0.34, y(0.56), -0.18),
            max: Vec3::new(0.72, y(1.36), 0.18),
        },
        Hitbox {
            zone: HitZone::LeftLeg,
            min: Vec3::new(-0.32, 0.0, -0.18),
            max: Vec3::new(0.0, y(0.70), 0.18),
        },
        Hitbox {
            zone: HitZone::RightLeg,
            min: Vec3::new(0.0, 0.0, -0.18),
            max: Vec3::new(0.32, y(0.70), 0.18),
        },
    ]
}

/// Lanza un rayo contra las zonas del jugador. `origin` y `dir` están en
/// coordenadas del mundo y `dir` debe venir normalizada. Devuelve la zona más
/// cercana dentro de `range`.
pub fn raycast_player(
    feet: Vec3,
    yaw_deg: f32,
    eye_height: f32,
    origin: Vec3,
    dir: Vec3,
    range: f32,
) -> Option<ZoneHit> {
    let len = dir.length();
    if !len.is_finite() || len < 1e-6 || !range.is_finite() || range <= 0.0 {
        return None;
    }
    let dir = dir / len;
    let yaw = yaw_deg.to_radians();
    let rotation = glam::Quat::from_rotation_y(yaw);
    let inv = rotation.inverse();
    let local_origin = inv * (origin - feet);
    let local_dir = inv * dir;

    let mut best: Option<ZoneHit> = None;
    for hitbox in hitboxes(eye_height) {
        if let Some(distance) = ray_aabb(local_origin, local_dir, hitbox.min, hitbox.max) {
            if distance <= range && best.map(|b| distance < b.distance).unwrap_or(true) {
                let point = feet + rotation * (local_origin + local_dir * distance);
                best = Some(ZoneHit {
                    zone: hitbox.zone,
                    distance,
                    point,
                });
            }
        }
    }
    best
}

/// Zona más cercana a un punto (por ejemplo, el centro de una explosión).
/// Devuelve también el punto de esa zona más próximo, en coordenadas del mundo.
pub fn closest_zone(feet: Vec3, yaw_deg: f32, eye_height: f32, point: Vec3) -> (HitZone, Vec3) {
    let rotation = glam::Quat::from_rotation_y(yaw_deg.to_radians());
    let inv = rotation.inverse();
    let local_point = inv * (point - feet);

    let mut best_zone = HitZone::Torso;
    let mut best_distance = f32::INFINITY;
    let mut best_local = Vec3::ZERO;
    for hitbox in hitboxes(eye_height) {
        let closest = local_point.max(hitbox.min).min(hitbox.max);
        let distance = (closest - local_point).length_squared();
        if distance < best_distance {
            best_distance = distance;
            best_zone = hitbox.zone;
            best_local = closest;
        }
    }
    (best_zone, feet + rotation * best_local)
}

/// Intersección rayo-AABB por el método de las losas. Devuelve la distancia de
/// entrada o `None` si el rayo no toca la caja.
fn ray_aabb(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let mut t_min = 0.0_f32;
    let mut t_max = f32::INFINITY;
    for axis in 0..3 {
        let (o, d, lo, hi) = match axis {
            0 => (origin.x, dir.x, min.x, max.x),
            1 => (origin.y, dir.y, min.y, max.y),
            _ => (origin.z, dir.z, min.z, max.z),
        };
        if d.abs() < 1e-8 {
            if o < lo || o > hi {
                return None;
            }
            continue;
        }
        let mut t1 = (lo - o) / d;
        let mut t2 = (hi - o) / d;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        t_min = t_min.max(t1);
        t_max = t_max.min(t2);
        if t_min > t_max {
            return None;
        }
    }
    (t_max >= 0.0).then_some(t_min)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYE: f32 = 1.62;

    #[test]
    fn los_multiplicadores_priorizan_cabeza_y_torso() {
        assert_eq!(HitZone::Head.multiplier(), 2.0);
        assert_eq!(HitZone::Torso.multiplier(), 1.0);
        assert!(HitZone::LeftArm.multiplier() < HitZone::Torso.multiplier());
        assert!(HitZone::RightLeg.multiplier() < HitZone::Torso.multiplier());
        assert!(HitZone::Head.multiplier() > HitZone::Torso.multiplier());
    }

    #[test]
    fn las_zonas_mapean_al_orden_de_piezas_del_modelo() {
        assert_eq!(HitZone::Head.model_part(), 0);
        assert_eq!(HitZone::Torso.model_part(), 1);
        assert_eq!(HitZone::RightArm.model_part(), 2);
        assert_eq!(HitZone::LeftArm.model_part(), 3);
        assert_eq!(HitZone::RightLeg.model_part(), 4);
        assert_eq!(HitZone::LeftLeg.model_part(), 5);
    }

    #[test]
    fn un_rayo_al_centro_acierta_en_la_cabeza() {
        let feet = Vec3::ZERO;
        // El jugador mira a -Z; el atacante está delante y dispara hacia +Z.
        let hit = raycast_player(feet, 0.0, EYE, Vec3::new(0.0, 1.60, -3.0), Vec3::Z, 4.0).unwrap();
        assert_eq!(hit.zone, HitZone::Head);
        assert!((hit.distance - 2.70).abs() < 1e-3, "{}", hit.distance);
    }

    #[test]
    fn el_torso_las_extremidades_y_las_piernas_tienen_sus_cajas() {
        let feet = Vec3::ZERO;
        let hit = |x: f32, y: f32| {
            raycast_player(feet, 0.0, EYE, Vec3::new(x, y, -3.0), Vec3::Z, 4.0).map(|h| h.zone)
        };
        assert_eq!(hit(0.0, 1.0), Some(HitZone::Torso));
        assert_eq!(hit(0.5, 1.0), Some(HitZone::RightArm));
        assert_eq!(hit(-0.5, 1.0), Some(HitZone::LeftArm));
        assert_eq!(hit(0.15, 0.35), Some(HitZone::RightLeg));
        assert_eq!(hit(-0.15, 0.35), Some(HitZone::LeftLeg));
    }

    #[test]
    fn agacharse_baja_la_cabeza_y_el_rayo_alto_pasa_por_encima() {
        let feet = Vec3::ZERO;
        // De pie, un rayo a 1,50 toca la cabeza.
        assert_eq!(
            raycast_player(feet, 0.0, EYE, Vec3::new(0.0, 1.50, -3.0), Vec3::Z, 4.0)
                .map(|h| h.zone),
            Some(HitZone::Head)
        );
        // Agachado (ojos a 1,27) la cabeza baja: el mismo rayo pasa por encima.
        assert!(
            raycast_player(feet, 0.0, 1.27, Vec3::new(0.0, 1.50, -3.0), Vec3::Z, 4.0).is_none()
        );
    }

    #[test]
    fn un_rayo_que_mira_hacia_otro_lado_no_acierta() {
        let feet = Vec3::ZERO;
        assert!(
            raycast_player(feet, 0.0, EYE, Vec3::new(0.0, 1.0, -3.0), Vec3::NEG_Z, 4.0).is_none()
        );
    }

    #[test]
    fn la_zona_mas_cercana_a_una_explosion_es_la_pierna() {
        let feet = Vec3::ZERO;
        let (zone, _) = closest_zone(feet, 0.0, EYE, Vec3::new(0.12, 0.05, 0.4));
        assert_eq!(zone, HitZone::RightLeg);
    }

    #[test]
    fn la_rotacion_por_guiñada_mueve_las_cajas() {
        let feet = Vec3::ZERO;
        // Con el jugador girado 90°, su brazo derecho (local +X) queda hacia
        // -Z. Un rayo que venga de -Z a la altura del brazo lo alcanza.
        let hit = raycast_player(feet, 90.0, EYE, Vec3::new(0.0, 1.0, -3.0), Vec3::Z, 4.0).unwrap();
        assert_eq!(hit.zone, HitZone::RightArm);
    }
}
