//! Estado de entrada del cliente.
//!
//! El mapeo teclas → `InputCommand` vive en `app.rs`, que es quien conoce la
//! orientación de la cámara. Aquí solo se acumula qué teclas están pulsadas y
//! el desplazamiento del ratón del frame.

#![allow(dead_code)] // `add_mouse_delta` se usará cuando el look pase por aquí.

use std::collections::HashSet;

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Debug, Default)]
pub struct InputState {
    keys: HashSet<KeyCode>,
    mouse_delta: (f32, f32),
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_key(&mut self, event: &KeyEvent) {
        let PhysicalKey::Code(code) = event.physical_key else {
            return;
        };
        match event.state {
            ElementState::Pressed => {
                self.keys.insert(code);
            }
            ElementState::Released => {
                self.keys.remove(&code);
            }
        }
    }

    pub fn is_down(&self, code: KeyCode) -> bool {
        self.keys.contains(&code)
    }

    /// Olvida todas las teclas pulsadas. Al perder el foco no llegan los
    /// eventos de release y el jugador seguiría andando solo al volver.
    pub fn clear(&mut self) {
        self.keys.clear();
    }

    pub fn add_mouse_delta(&mut self, dx: f32, dy: f32) {
        self.mouse_delta.0 += dx;
        self.mouse_delta.1 += dy;
    }

    /// Devuelve el desplazamiento del ratón acumulado y lo reinicia.
    pub fn take_mouse_delta(&mut self) -> (f32, f32) {
        std::mem::take(&mut self.mouse_delta)
    }
}
