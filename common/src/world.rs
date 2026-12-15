//! Geometría del mundo del MVP.
//!
//! El mapa de prueba es intencionadamente simple y **autoritativo**: cliente y
//! servidor construyen este mismo `World`, así que las colisiones del Paso 3 se
//! calculan sobre datos compartidos, no sobre una copia del render.
//!
//! Unidades: bloques. El piso está en `y = 0` (plano superior), ver
//! [`FLOOR_TOP`].

use glam::{Vec2, Vec3};

use crate::combat::ray_aabb;

/// Plano superior del piso: los pies del jugador se apoyan aquí.
pub const FLOOR_TOP: f32 = 0.0;

/// Grosor con el que el piso participa en las colisiones. Es lo que forma las
/// paredes verticales de la fosa; por debajo no se puede atravesar el lateral
/// de una baldosa.
pub const FLOOR_THICKNESS: f32 = 4.0;

/// Material de un bloque. De momento solo define el color base con el que se
/// tinta la textura procedural; en fases futuras llevará su propia textura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    Grass,
    Stone,
    Metal,
}

impl Material {
    pub fn tint(self) -> [f32; 3] {
        match self {
            Material::Grass => [0.38, 0.62, 0.34],
            Material::Stone => [0.60, 0.61, 0.64],
            Material::Metal => [0.46, 0.56, 0.66],
        }
    }

    /// Nombre estable que usan los scripts y el protocolo de red.
    pub fn name(self) -> &'static str {
        match self {
            Material::Grass => "grass",
            Material::Stone => "stone",
            Material::Metal => "metal",
        }
    }

    /// Convierte el nombre de un script en material. Acepta el nombre inglés
    /// y el español para que los mods sean cómodos de escribir.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "grass" | "hierba" | "césped" | "cesped" => Some(Material::Grass),
            "stone" | "piedra" => Some(Material::Stone),
            "metal" => Some(Material::Metal),
            _ => None,
        }
    }
}

/// Caja alineada a los ejes. Es la unidad de colisión del mundo (Paso 3) y de
/// render (cada bloque se dibuja como un cubo de estas dimensiones).
#[derive(Debug, Clone, Copy)]
pub struct Block {
    pub min: Vec3,
    pub max: Vec3,
    pub material: Material,
}

impl Block {
    pub fn new(min: Vec3, max: Vec3, material: Material) -> Self {
        Self { min, max, material }
    }

    /// Bloque con la base apoyada en `y = 0`, centrado en `center_xz`.
    pub fn from_footprint(center_xz: Vec2, size_xz: Vec2, height: f32, material: Material) -> Self {
        let half = size_xz * 0.5;
        Self::new(
            Vec3::new(center_xz.x - half.x, 0.0, center_xz.y - half.y),
            Vec3::new(center_xz.x + half.x, height, center_xz.y + half.y),
            material,
        )
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
}

/// Hueco rectangular en el piso (la "fosa"), en coordenadas XZ.
#[derive(Debug, Clone, Copy)]
pub struct Hole {
    pub min: Vec2,
    pub max: Vec2,
}

impl Hole {
    pub fn contains(&self, point: Vec2) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }
}

/// Piso cuadriculado. Se dibuja como baldosas de 1×1 para que la rejilla quede
/// exactamente alineada con la escala del mundo, y admite huecos.
#[derive(Debug, Clone)]
pub struct Floor {
    pub min: Vec2,
    pub max: Vec2,
    pub holes: Vec<Hole>,
}

#[derive(Debug, Clone)]
pub struct World {
    pub floor: Floor,
    pub blocks: Vec<Block>,
}

impl World {
    /// Mundo vacío: un suelo continuo sin bloques ni huecos. Lo usa la
    /// pantalla de carga de arranque como marcador de posición mientras la
    /// etapa «Cargando mapa…» construye la malla del mapa real.
    pub fn empty() -> Self {
        Self {
            floor: Floor {
                min: Vec2::splat(-16.0),
                max: Vec2::splat(16.0),
                holes: Vec::new(),
            },
            blocks: Vec::new(),
        }
    }

    /// ¿Está este punto (XZ) sobre un hueco del piso?
    pub fn is_hole(&self, position: Vec2) -> bool {
        self.floor.holes.iter().any(|hole| hole.contains(position))
    }

    /// Posición de los pies en el punto de aparición.
    pub fn spawn(&self) -> Vec3 {
        Vec3::new(0.0, 0.0, 8.0)
    }

    /// Distancia hasta la primera superficie sólida que corta el rayo, o
    /// `None` si no toca nada dentro de `max_distance`. El piso se trata como
    /// una losa gruesa y se respetan sus huecos: un rayo que cae por la fosa
    /// sigue hasta las paredes o el fondo.
    ///
    /// `dir` no necesita venir normalizada; la distancia devuelta está en
    /// bloques y se compara con `max_distance`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_distance: f32) -> Option<f32> {
        let len = dir.length();
        if !len.is_finite() || len < 1e-6 || !max_distance.is_finite() || max_distance <= 0.0 {
            return None;
        }
        let dir = dir / len;
        let mut best = max_distance;
        let mut hit = false;

        let floor_min = Vec3::new(
            self.floor.min.x,
            FLOOR_TOP - FLOOR_THICKNESS,
            self.floor.min.y,
        );
        let floor_max = Vec3::new(self.floor.max.x, FLOOR_TOP, self.floor.max.y);
        if let Some(distance) = ray_aabb(origin, dir, floor_min, floor_max) {
            let point = origin + dir * distance;
            // La fosa es un hueco real: el rayo debe atravesar el plano del
            // piso y buscar el fondo o las paredes, no quedarse en el borde.
            if distance <= best && !self.is_hole(Vec2::new(point.x, point.z)) {
                best = distance;
                hit = true;
            }
        }

        for block in &self.blocks {
            if let Some(distance) = ray_aabb(origin, dir, block.min, block.max)
                && distance < best
            {
                best = distance;
                hit = true;
            }
        }

        hit.then_some(best)
    }

    /// Mapa de prueba del MVP.
    ///
    /// Contiene lo necesario para validar la Fase 1 a simple vista: un cubo de
    /// 1, una plataforma de 2, una pared baja, tres escalones de 0,5, un pilar
    /// de 4 de alto, una caja ancha de 0,5 y una fosa de 4×4.
    pub fn test_map() -> Self {
        let mut blocks = Vec::new();

        // Cubo unitario (referencia de escala).
        blocks.push(Block::from_footprint(
            Vec2::new(2.5, -2.5),
            Vec2::splat(1.0),
            1.0,
            Material::Stone,
        ));

        // Plataforma de 2 de alto.
        blocks.push(Block::from_footprint(
            Vec2::new(-4.0, -6.0),
            Vec2::splat(2.0),
            2.0,
            Material::Stone,
        ));

        // Pared baja: 6 de largo, 1 de alto.
        blocks.push(Block::new(
            Vec3::new(-3.0, 0.0, -10.0),
            Vec3::new(3.0, 1.0, -9.0),
            Material::Metal,
        ));

        // Escalones de medio bloque.
        for (index, height) in [0.5_f32, 1.0, 1.5].into_iter().enumerate() {
            blocks.push(Block::from_footprint(
                Vec2::new(5.5 + index as f32, -4.0),
                Vec2::splat(1.0),
                height,
                Material::Grass,
            ));
        }

        // Pilar alto (4 bloques).
        blocks.push(Block::from_footprint(
            Vec2::new(9.5, -8.0),
            Vec2::splat(1.0),
            4.0,
            Material::Metal,
        ));

        // Caja ancha y baja.
        blocks.push(Block::from_footprint(
            Vec2::new(-7.5, 2.5),
            Vec2::new(1.5, 1.5),
            0.5,
            Material::Stone,
        ));

        // Fosa: hueco en el piso más paredes y fondo, para que se vea profunda.
        // Las paredes terminan un pelín por debajo del plano del piso: si su
        // cara superior quedara exactamente en y = 0, competiría con la
        // baldosa que tiene encima y el borde parpadearía (z-fighting).
        const PIT_WALL_TOP: f32 = -0.02;
        let (pit_min, pit_max) = (Vec2::new(6.0, 2.0), Vec2::new(10.0, 6.0));
        blocks.push(Block::new(
            Vec3::new(pit_min.x, -3.0, pit_min.y),
            Vec3::new(pit_max.x, -2.9, pit_max.y),
            Material::Stone,
        ));
        // Paredes justo por fuera del hueco (quedan bajo el piso).
        blocks.push(Block::new(
            Vec3::new(pit_min.x, -3.0, pit_min.y - 0.1),
            Vec3::new(pit_max.x, PIT_WALL_TOP, pit_min.y),
            Material::Stone,
        ));
        blocks.push(Block::new(
            Vec3::new(pit_min.x, -3.0, pit_max.y),
            Vec3::new(pit_max.x, PIT_WALL_TOP, pit_max.y + 0.1),
            Material::Stone,
        ));
        blocks.push(Block::new(
            Vec3::new(pit_min.x - 0.1, -3.0, pit_min.y),
            Vec3::new(pit_min.x, PIT_WALL_TOP, pit_max.y),
            Material::Stone,
        ));
        blocks.push(Block::new(
            Vec3::new(pit_max.x, -3.0, pit_min.y),
            Vec3::new(pit_max.x + 0.1, PIT_WALL_TOP, pit_max.y),
            Material::Stone,
        ));

        Self {
            floor: Floor {
                min: Vec2::splat(-16.0),
                max: Vec2::splat(16.0),
                holes: vec![Hole {
                    min: pit_min,
                    max: pit_max,
                }],
            },
            blocks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_fosa_solo_esta_donde_debe() {
        let world = World::test_map();
        assert!(world.is_hole(Vec2::new(8.0, 4.0)), "centro de la fosa");
        assert!(!world.is_hole(Vec2::new(0.0, 0.0)), "centro del mapa");
        assert!(
            !world.is_hole(Vec2::new(8.0, 7.0)),
            "justo al lado de la fosa"
        );
    }

    #[test]
    fn el_punto_de_aparicion_esta_sobre_suelo_firme() {
        let world = World::test_map();
        let spawn = world.spawn();
        assert!(!world.is_hole(Vec2::new(spawn.x, spawn.z)));
    }

    #[test]
    fn los_bloques_tienen_volumen_positivo() {
        for block in &World::test_map().blocks {
            assert!(block.max.x > block.min.x);
            assert!(block.max.y > block.min.y);
            assert!(block.max.z > block.min.z);
        }
    }

    #[test]
    fn el_rayo_del_piso_se_detiene_en_la_superficie() {
        let world = World::test_map();
        let hit = world
            .raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y, 10.0)
            .expect("el rayo vertical toca el piso");
        assert!((hit - 5.0).abs() < 1e-4, "distancia {hit}");
    }

    #[test]
    fn el_rayo_atraviesa_la_fosa_y_encuentra_el_fondo() {
        let world = World::test_map();
        let hit = world
            .raycast(Vec3::new(8.0, 5.0, 4.0), Vec3::NEG_Y, 10.0)
            .expect("la fosa tiene fondo");
        assert!((hit - 7.9).abs() < 1e-3, "distancia {hit}");
    }

    #[test]
    fn el_rayo_que_no_toca_nada_devuelve_none() {
        let world = World::test_map();
        assert!(
            world
                .raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::Y, 10.0)
                .is_none()
        );
    }
}
