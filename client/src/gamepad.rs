//! Mando de juego en escritorio.
//!
//! `gilrs` solo se compila fuera de Android: winit 0.30 no le entrega ejes ni
//! botones de mando en esa plataforma, así que allí el módulo existe como
//! estado vacío y el resto del código no necesita `#[cfg]` por todas partes.
//!
//! Mapeo (estándar Xbox/PlayStation):
//!
//! | Mando          | Acción                                        |
//! |----------------|-----------------------------------------------|
//! | Stick izquierdo / cruceta | movimiento                          |
//! | Stick derecho  | mirada (con la sensibilidad de ratón)         |
//! | A (Sur)        | salto (mantener)                              |
//! | B (Este)       | agacharse (mantener)                          |
//! | X (Oeste)      | golpe                                         |
//! | Y (Norte)      | granada                                       |
//! | LB              | esprint (mantener)                           |
//! | RB              | cambiar vista (F5)                            |
//! | Start           | pausa                                         |
//! | Select          | mapa                                          |
//! | Stick derecho (click) | panel de depuración (F3)                 |

use crate::touch::TouchButton;

/// Píxeles de ratón equivalentes por segundo con el stick derecho al tope
/// (unos 150°/s con la sensibilidad por defecto). La mirada con las flechas
/// del teclado usa la misma velocidad, para que cambiar de dispositivo no
/// cambie el ritmo. Sin `cfg`: en Android el módulo del mando es un stub,
/// pero la mirada por teclado externo también existe allí.
pub(crate) const LOOK_PIXELS_PER_SECOND: f32 = 900.0;

/// Zona muerta del stick, con reescalado para que el resto del recorrido
/// siga llegando a 1.0 (sin el reescalado el mando se quedaría corto).
#[cfg(any(not(target_os = "android"), test))]
const DEADZONE: f32 = 0.15;

#[cfg(any(not(target_os = "android"), test))]
fn deadzone(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < DEADZONE {
        0.0
    } else {
        (value.signum() * (value.abs() - DEADZONE) / (1.0 - DEADZONE)).clamp(-1.0, 1.0)
    }
}

/// Botón del mando → botón virtual del juego. La tabla es la única fuente
/// del mapeo: se recorre para saber qué está pulsado y para convertir los
/// bordes de pulsación en acciones.
#[cfg(not(target_os = "android"))]
const BINDINGS: [(gilrs::Button, TouchButton); 9] = [
    (gilrs::Button::South, TouchButton::Jump),
    (gilrs::Button::East, TouchButton::Sneak),
    (gilrs::Button::West, TouchButton::Melee),
    (gilrs::Button::North, TouchButton::Grenade),
    (gilrs::Button::LeftTrigger, TouchButton::Sprint),
    (gilrs::Button::RightTrigger, TouchButton::Camera),
    (gilrs::Button::Start, TouchButton::Pause),
    (gilrs::Button::Select, TouchButton::Map),
    (gilrs::Button::RightThumb, TouchButton::Debug),
];

/// Estado del mando muestreado una vez por frame.
#[derive(Debug)]
pub struct GamepadState {
    /// Nombre del mando conectado, para el pie de "Controles físicos".
    pub name: Option<String>,
    /// Ejes de movimiento normalizados: `(lateral, adelante)`.
    pub move_axis: (f32, f32),
    /// Botones mantendidos pulsados en este frame.
    held: Vec<TouchButton>,
    /// Bordes de pulsación detectados desde el último [`Self::poll`].
    pressed: Vec<TouchButton>,
    /// Delta de mirada acumulado en el último [`Self::poll`].
    look: (f32, f32),
    #[cfg(not(target_os = "android"))]
    gilrs: Option<gilrs::Gilrs>,
}

impl Default for GamepadState {
    fn default() -> Self {
        Self {
            name: None,
            move_axis: (0.0, 0.0),
            held: Vec::new(),
            pressed: Vec::new(),
            look: (0.0, 0.0),
            #[cfg(not(target_os = "android"))]
            gilrs: gilrs::Gilrs::new().ok(),
        }
    }
}

impl GamepadState {
    /// Muestrea el mando. Se llama una vez por frame, antes de construir la
    /// intención de movimiento y de aplicar la mirada.
    pub fn poll(&mut self, dt: f32) {
        self.move_axis = (0.0, 0.0);
        self.look = (0.0, 0.0);
        self.pressed.clear();
        #[cfg(not(target_os = "android"))]
        self.poll_gilrs(dt);
        #[cfg(target_os = "android")]
        let _ = dt;
    }

    #[cfg(not(target_os = "android"))]
    fn poll_gilrs(&mut self, dt: f32) {
        let Some(gilrs) = self.gilrs.as_mut() else {
            self.held.clear();
            return;
        };
        // `gilrs` solo actualiza sus estados al procesar eventos: hay que
        // vaciar la cola en cada frame aunque no llegue nada relevante.
        while let Some(event) = gilrs.next_event() {
            if let gilrs::EventType::ButtonPressed(button, _) = event.event
                && let Some(target) = BINDINGS
                    .iter()
                    .find(|(bound, _)| *bound == button)
                    .map(|(_, target)| *target)
                && !self.pressed.contains(&target)
            {
                self.pressed.push(target);
            }
        }

        let Some((_, pad)) = gilrs.gamepads().find(|(_, pad)| pad.is_connected()) else {
            self.name = None;
            self.held.clear();
            return;
        };
        self.name = Some(pad.name().to_string());

        let (stick_x, stick_y) = (
            deadzone(pad.value(gilrs::Axis::LeftStickX)),
            deadzone(pad.value(gilrs::Axis::LeftStickY)),
        );
        // Cruceta en paralelo con el stick izquierdo, para mandos cuyo stick
        // se haya gastado: los ejes se suman y se acotan a ±1 en build_input.
        let dpad_x = deadzone(pad.value(gilrs::Axis::DPadX));
        let dpad_y = deadzone(pad.value(gilrs::Axis::DPadY));
        self.move_axis = (
            (stick_x + dpad_x).clamp(-1.0, 1.0),
            (stick_y + dpad_y).clamp(-1.0, 1.0),
        );

        let (look_x, look_y) = (
            deadzone(pad.value(gilrs::Axis::RightStickX)),
            deadzone(pad.value(gilrs::Axis::RightStickY)),
        );
        // Arriba en el stick es mirar arriba: `look_delta` espera el signo
        // del ratón (abajo = positivo), de ahí la inversión en Y.
        self.look = (
            look_x * LOOK_PIXELS_PER_SECOND * dt,
            -look_y * LOOK_PIXELS_PER_SECOND * dt,
        );

        self.held.clear();
        for (button, target) in BINDINGS {
            if pad.is_pressed(button) && !self.held.contains(&target) {
                self.held.push(target);
            }
        }
    }

    /// Botón mantenido (movimiento: salto, agacharse, esprint).
    pub fn is_held(&self, button: TouchButton) -> bool {
        self.held.contains(&button)
    }

    /// Bordes de pulsación del último muestreo (acciones de un toque).
    pub fn take_pressed(&mut self) -> Vec<TouchButton> {
        std::mem::take(&mut self.pressed)
    }

    /// Delta de mirada del último muestreo, en píxeles.
    pub fn take_look_delta(&mut self) -> (f32, f32) {
        std::mem::take(&mut self.look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_zona_muerta_no_deja_residuos_y_llega_a_tope() {
        assert_eq!(deadzone(0.0), 0.0);
        assert_eq!(deadzone(0.10), 0.0);
        assert_eq!(deadzone(-0.14), 0.0);
        assert_eq!(deadzone(f32::NAN), 0.0, "un eje corrupto no mueve nada");
        // Dentro de la zona el valor se recorta a 0; fuera, el resto del
        // recorrido se reescala para alcanzar 1.0 en el tope.
        assert!(deadzone(0.5) > 0.0 && deadzone(0.5) < 0.5);
        assert!((deadzone(1.0) - 1.0).abs() < f32::EPSILON);
        assert!((deadzone(-1.0) + 1.0).abs() < f32::EPSILON);
        assert!(deadzone(-0.6) < 0.0, "el signo se conserva");
    }

    #[test]
    fn sin_mando_no_hay_ejes_ni_pulsaciones() {
        let mut pad = GamepadState::default();
        pad.poll(1.0 / 60.0);
        assert_eq!(pad.move_axis, (0.0, 0.0));
        assert!(pad.take_pressed().is_empty());
        assert!(!pad.is_held(TouchButton::Jump));
        assert_eq!(pad.take_look_delta(), (0.0, 0.0));
    }

    #[test]
    fn los_bordes_se_consumen_una_vez() {
        let mut pad = GamepadState::default();
        pad.pressed.push(TouchButton::Melee);
        assert_eq!(pad.take_pressed(), vec![TouchButton::Melee]);
        assert!(pad.take_pressed().is_empty(), "no debe repetirse");
    }
}
