//! Estructuras de datos del modelo `.mimodel` (Modelbench).
//!
//! Solo se parsean los campos que el renderer necesita: nombre, posición,
//! rotación, escala, doblez y formas (bloques y planos). El resto de campos
//! del editor (colores, ocultación, viento...) se ignoran.

use serde::Deserialize;

/// Modelo completo cargado desde un archivo `*.mimodel`.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Mimodel {
    /// Nombre del modelo.
    pub name: String,
    /// Textura por defecto del modelo (atlas).
    pub texture: String,
    /// Tamaño de la textura por defecto [ancho, alto].
    pub texture_size: [i32; 2],
    /// Partes raíz del modelo.
    pub parts: Vec<Part>,
}

/// Parte del modelo (jerárquica, puede contener formas y subpartes).
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Part {
    pub name: String,
    /// Posición en unidades del modelo.
    #[serde(default)]
    pub position: [f32; 3],
    /// Rotación en grados (eje X, Y, Z).
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Escala por eje.
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
    /// Textura propia de la parte (si no, se hereda del padre).
    #[serde(default)]
    pub texture: Option<String>,
    /// Tamaño de la textura propia de la parte.
    #[serde(default)]
    pub texture_size: Option<[i32; 2]>,
    /// Doble de la parte (opcional).
    #[serde(default)]
    pub bend: Option<Bend>,
    /// Formas de esta parte.
    #[serde(default)]
    pub shapes: Vec<Shape>,
    /// Subpartes (jerarquía).
    #[serde(default)]
    pub parts: Vec<Part>,
}

/// Doble de una parte (opcional).
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Bend {
    /// Desplazamiento del eje de doblez.
    pub offset: f32,
    /// Parte a la que se aplica el doblez.
    pub part: String,
    /// Eje de doblez ("x", "y" o "z"; puede ser una lista).
    #[serde(default)]
    pub axis: Axis,
}

/// Eje de doblez.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
#[allow(dead_code)]
pub enum Axis {
    /// Un solo eje.
    Single(String),
    /// Varios ejes.
    Multiple(Vec<String>),
}

impl Default for Axis {
    fn default() -> Self {
        Axis::Single(String::new())
    }
}

/// Forma de una parte (bloque o plano).
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Shape {
    /// Tipo: "block" o "plane".
    pub r#type: String,
    /// Esquina inferior en unidades del modelo.
    pub from: [f32; 3],
    /// Esquina superior en unidades del modelo.
    pub to: [f32; 3],
    /// Coordenada UV inicial (texeles).
    pub uv: [i32; 2],
    /// Posición de la forma dentro de la parte.
    #[serde(default)]
    pub position: [f32; 3],
    /// Rotación de la forma en grados.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Escala de la forma.
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
    /// Textura específica de esta forma (si no, se hereda del modelo).
    #[serde(default)]
    pub texture: Option<String>,
    /// Tamaño de la textura específica.
    #[serde(default)]
    pub texture_size: Option<[i32; 2]>,
    /// Si la textura se refleja en X.
    #[serde(default)]
    pub texture_mirror: bool,
    /// Si la forma está extruida (plano con grosor).
    #[serde(default)]
    pub _3d: Option<bool>,
    /// Ocultar cara delantera.
    #[serde(default)]
    pub hide_front: Option<bool>,
    /// Ocultar cara trasera.
    #[serde(default)]
    pub hide_back: Option<bool>,
}

fn default_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_boykisser_model() {
        let json = r#"{
            "name": "test",
            "texture": "texture.png",
            "texture_size": [64, 64],
            "parts": [
                {
                    "name": "Head",
                    "position": [0, 23, 0],
                    "rotation": [0, 0, 0],
                    "scale": [1, 1, 1],
                    "shapes": [
                        {
                            "type": "block",
                            "from": [-4, 23, -4],
                            "to": [4, 31, 4],
                            "uv": [0, 8]
                        }
                    ],
                    "parts": []
                }
            ]
        }"#;

        let model: Mimodel = serde_json::from_str(json).unwrap();
        assert_eq!(model.name, "test");
        assert_eq!(model.texture, "texture.png");
        assert_eq!(model.texture_size, [64, 64]);
        assert_eq!(model.parts.len(), 1);

        let head = &model.parts[0];
        assert_eq!(head.name, "Head");
        assert_eq!(head.position, [0.0, 23.0, 0.0]);
        assert_eq!(head.rotation, [0.0, 0.0, 0.0]);
        assert_eq!(head.scale, [1.0, 1.0, 1.0]);
        assert_eq!(head.shapes.len(), 1);

        let shape = &head.shapes[0];
        assert_eq!(shape.r#type, "block");
        assert_eq!(shape.from, [-4.0, 23.0, -4.0]);
        assert_eq!(shape.to, [4.0, 31.0, 4.0]);
        assert_eq!(shape.uv, [0, 8]);
        assert_eq!(shape.position, [0.0, 0.0, 0.0]);
        assert_eq!(shape.rotation, [0.0, 0.0, 0.0]);
        assert_eq!(shape.scale, [1.0, 1.0, 1.0]);
        assert!(!shape.texture_mirror);
    }

    #[test]
    fn test_parse_missing_optional_fields() {
        let json = r#"{
            "name": "test",
            "texture": "texture.png",
            "texture_size": [64, 64],
            "parts": [
                {
                    "name": "Leg",
                    "shapes": [
                        {
                            "type": "plane",
                            "from": [0, 0, 0],
                            "to": [4, 0, 4],
                            "uv": [0, 0],
                            "texture_mirror": true,
                            "hide_front": true
                        }
                    ],
                    "parts": []
                }
            ]
        }"#;

        let model: Mimodel = serde_json::from_str(json).unwrap();
        let leg = &model.parts[0];
        assert_eq!(leg.position, [0.0, 0.0, 0.0]); // default
        assert_eq!(leg.rotation, [0.0, 0.0, 0.0]); // default
        assert_eq!(leg.scale, [1.0, 1.0, 1.0]); // default

        let shape = &leg.shapes[0];
        assert_eq!(shape.r#type, "plane");
        assert!(shape.texture_mirror);
        assert!(shape.hide_front.unwrap_or(false));
        assert_eq!(shape.hide_back, None);
    }

    #[test]
    fn test_parse_nested_parts() {
        let json = r#"{
            "name": "test",
            "texture": "texture.png",
            "texture_size": [64, 64],
            "parts": [
                {
                    "name": "Parent",
                    "position": [1, 2, 3],
                    "parts": [
                        {
                            "name": "Child",
                            "position": [4, 5, 6],
                            "shapes": [],
                            "parts": []
                        }
                    ],
                    "shapes": []
                }
            ]
        }"#;

        let model: Mimodel = serde_json::from_str(json).unwrap();
        let parent = &model.parts[0];
        assert_eq!(parent.position, [1.0, 2.0, 3.0]);
        assert_eq!(parent.parts.len(), 1);
        assert_eq!(parent.parts[0].name, "Child");
        assert_eq!(parent.parts[0].position, [4.0, 5.0, 6.0]);
    }

    #[test]
    fn test_parse_invalid_json() {
        let json = "no es json valido";
        let result: Result<Mimodel, _> = serde_json::from_str(json);
        assert!(result.is_err());
    }
}
