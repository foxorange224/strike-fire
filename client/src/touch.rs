//! Entrada táctil: joystick de movimiento, zona de mirada, botones virtuales
//! y toques sobre los menús.
//!
//! Este módulo no conoce winit ni OpenGL: recibe coordenadas en píxeles de
//! pantalla y devuelve ejes, botones pulsados y toques clasificados. `app.rs`
//! decide qué hace con cada uno y el renderer dibuja el overlay a partir del
//! mismo `TouchLayout`, de modo que el hit-test y lo que se ve en pantalla no
//! se pueden desincronizar.
//!
//! Solo un dedo actúa como puntero de menú; el resto (joystick, mirada y
//! botones) convive en partida para permitir moverse y mirar a la vez.

/// Distancia mínima, en píxeles, que un toque debe recorrer para dejar de
/// contar como toque limpio y convertirse en arrastre (scroll, mapa...).
pub const TAP_SLOP: f32 = 16.0;

/// La mirada táctil recorre más pantalla por pulso que la del ratón: el dedo
/// no tiene rueda y el recorrido útil es la mitad de la pantalla.
pub const LOOK_SENS_MUL: f32 = 1.8;

/// Botones virtuales. `label` es lo que se dibuja encima; `is_hold` separa
/// los que se mantienen pulsados (movimiento) de los que disparan al tocarlos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TouchButton {
    Jump,
    Sneak,
    Sprint,
    Melee,
    Grenade,
    Pause,
    Map,
}

impl TouchButton {
    /// Todos los botones, en el orden en que se dibujan.
    pub const ALL: [TouchButton; 7] = [
        TouchButton::Jump,
        TouchButton::Sneak,
        TouchButton::Sprint,
        TouchButton::Melee,
        TouchButton::Grenade,
        TouchButton::Pause,
        TouchButton::Map,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TouchButton::Jump => "SALTO",
            TouchButton::Sneak => "AGACHAR",
            TouchButton::Sprint => "ESPRINT",
            TouchButton::Melee => "GOLPE",
            TouchButton::Grenade => "GRANADA",
            TouchButton::Pause => "PAUSA",
            TouchButton::Map => "MAPA",
        }
    }

    /// `true` mientras el dedo sigue encima: movimiento. El resto son de un
    /// solo toque y ejecutan su acción al pulsarlos.
    pub fn is_hold(self) -> bool {
        matches!(
            self,
            TouchButton::Jump | TouchButton::Sneak | TouchButton::Sprint
        )
    }
}

/// Rectángulo en píxeles de pantalla, origen arriba-izquierda.
pub type Rect = (f32, f32, f32, f32);

fn inside(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.0 && x <= rect.0 + rect.2 && y >= rect.1 && y <= rect.1 + rect.3
}

/// Geometría de los controles táctiles para un tamaño y escala de pantalla.
/// La calculan por separado la app (hit-test) y el renderer (dibujo), siempre
/// con los mismos datos.
#[derive(Clone, Debug)]
pub struct TouchLayout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// Centro por defecto del joystick `(x, y)` y su radio.
    pub joy: (f32, f32, f32),
    /// `(botón, x, y, ancho, alto)` de cada botón virtual.
    pub buttons: Vec<(TouchButton, Rect)>,
}

impl TouchLayout {
    pub fn new(width: f32, height: f32, scale: f32) -> Self {
        let px = scale.max(1.0);
        let margin = 12.0 * px;
        let size = 72.0 * px;
        let gap = 10.0 * px;
        let top = 52.0 * px;
        let right = width - margin - size;

        let jump_y = height - margin - size;
        let joy_r = 62.0 * px;
        let joy_c = (margin + joy_r, height - margin - joy_r);
        let sprint_y = (joy_c.1 - joy_r - gap - size).max(margin + top + gap);

        let buttons = vec![
            // Fila superior: pausa y mapa, lejos de la zona de mirada.
            (TouchButton::Pause, (width - margin - top, margin, top, top)),
            (
                TouchButton::Map,
                (width - margin - top * 2.0 - gap, margin, top, top),
            ),
            // Columna derecha, de abajo arriba: salto, golpe y granada, con
            // agacharse a la izquierda del salto.
            (TouchButton::Jump, (right, jump_y, size, size)),
            (TouchButton::Sneak, (right - size - gap, jump_y, size, size)),
            (TouchButton::Melee, (right, jump_y - size - gap, size, size)),
            (
                TouchButton::Grenade,
                (right, jump_y - (size + gap) * 2.0, size, size),
            ),
            // Esprint por encima del joystick, en la esquina inferior izquierda.
            (TouchButton::Sprint, (margin, sprint_y, size, size)),
        ];

        Self {
            width,
            height,
            scale: px,
            joy: (joy_c.0, joy_c.1, joy_r),
            buttons,
        }
    }

    /// Botón bajo un punto, si lo hay. Se consulta antes que las zonas.
    pub fn hit_button(&self, x: f32, y: f32) -> Option<TouchButton> {
        self.buttons
            .iter()
            .find(|(_, rect)| inside(*rect, x, y))
            .map(|(button, _)| *button)
    }

    /// Zona de movimiento: cuadrante inferior izquierdo. El resto de la
    /// pantalla (sin botón encima) gira la cámara.
    pub fn in_joystick_zone(&self, x: f32, y: f32) -> bool {
        x <= self.width * 0.45 && y >= self.height * 0.30
    }

    /// Centro por defecto del joystick, cuando ningún dedo lo sostiene.
    pub fn joy_home(&self) -> (f32, f32) {
        (self.joy.0, self.joy.1)
    }
}

/// Qué hacía el dedo puntero mientras estaba pulsado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    /// Toque normal: puede convertirse en scroll al arrastrar o en clic al
    /// soltar sin moverse.
    Free,
    /// Toque que ya pulsó algo al inicio (slider, mapa, vista previa): no
    /// debe disparar otra vez al soltar ni desplazar listas.
    Consumed,
    /// Dentro de un campo de texto: el arrastre mueve el cursor.
    Text,
}

/// Resultado de levantar el dedo puntero.
#[derive(Clone, Copy, Debug)]
pub struct PointerEnd {
    /// El toque no se movió lo suficiente para contar como arrastre.
    pub tap: bool,
}

/// Desplazamiento del dedo puntero en un evento `Moved`.
#[derive(Clone, Copy, Debug)]
pub struct PointerMove {
    pub dy: f32,
    pub moved: f32,
    pub kind: PointerKind,
}

#[derive(Clone, Debug)]
struct Pointer {
    id: u64,
    last: (f32, f32),
    moved: f32,
    kind: PointerKind,
}

/// Estado de los dedos activos. Los ejes y la mirada se acumulan aquí para
/// que `build_input` y el render los consuman una vez por frame.
#[derive(Debug, Default)]
pub struct TouchState {
    /// Algún toque ha llegado desde el arranque: controla si se dibuja el
    /// overlay en partida. Escritorio nunca lo activa, porque no hay toques.
    pub seen: bool,
    pointer: Option<Pointer>,
    /// `(id, origen)` del dedo del joystick.
    joy: Option<(u64, (f32, f32))>,
    /// `(id, última posición)` del dedo de mirada.
    look: Option<(u64, (f32, f32))>,
    /// Dedicados a botones de mantenimiento, `(id, botón)`.
    held: Vec<(u64, TouchButton)>,
    /// Ejes del joystick: `x` = strafe, `y` = adelante, ambos en -1..1.
    pub move_axis: (f32, f32),
    /// Desplazamiento de mirada acumulado; lo consume el frame de render.
    pub look_delta: (f32, f32),
}

impl TouchState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Suelta todos los dedos sin olvidar que la pantalla es táctil. Se usa
    /// al perder el foco: si no, el joystick seguiría andando solo.
    pub fn clear_active(&mut self) {
        self.pointer = None;
        self.joy = None;
        self.look = None;
        self.held.clear();
        self.move_axis = (0.0, 0.0);
        self.look_delta = (0.0, 0.0);
    }

    pub fn take_look_delta(&mut self) -> (f32, f32) {
        std::mem::take(&mut self.look_delta)
    }

    pub fn is_held(&self, button: TouchButton) -> bool {
        self.held.iter().any(|(_, held)| *held == button)
    }

    // ---------------------------------------------------------------- puntero

    /// Empieza el dedo puntero. Devuelve `false` si ya había otro: los menús
    /// solo admiten un dedo, para no mezclar toques accidentales.
    pub fn pointer_start(&mut self, id: u64, pos: (f32, f32), kind: PointerKind) -> bool {
        if self.pointer.is_some() {
            return false;
        }
        self.pointer = Some(Pointer {
            id,
            last: pos,
            moved: 0.0,
            kind,
        });
        true
    }

    pub fn pointer_active(&self) -> bool {
        self.pointer.is_some()
    }

    /// Mueve el dedo puntero y devuelve su desplazamiento respecto al
    /// anterior. `moved` es el recorrido total desde el inicio.
    pub fn pointer_move(&mut self, id: u64, pos: (f32, f32)) -> Option<PointerMove> {
        let pointer = self.pointer.as_mut().filter(|pointer| pointer.id == id)?;
        let dx = pos.0 - pointer.last.0;
        let dy = pos.1 - pointer.last.1;
        pointer.moved += (dx * dx + dy * dy).sqrt();
        pointer.last = pos;
        Some(PointerMove {
            dy,
            moved: pointer.moved,
            kind: pointer.kind,
        })
    }

    /// Levanta el dedo puntero. `tap` solo es `true` si no se arrastró.
    pub fn pointer_end(&mut self, id: u64) -> Option<PointerEnd> {
        let pointer = self.pointer.take().filter(|pointer| pointer.id == id)?;
        Some(PointerEnd {
            tap: pointer.kind == PointerKind::Free && pointer.moved < TAP_SLOP,
        })
    }

    // --------------------------------------------------------------- joystick

    pub fn joy_start(&mut self, id: u64, pos: (f32, f32)) {
        if self.joy.is_some() {
            return;
        }
        self.joy = Some((id, pos));
        self.move_axis = (0.0, 0.0);
    }

    /// Arrastra el joystick: el eje sigue al dedo, acotado al radio de la
    /// base, para que un empujón largo no pida más velocidad que uno corto.
    pub fn joy_move(&mut self, id: u64, pos: (f32, f32), radius: f32) -> bool {
        let Some((owner, origin)) = self.joy.filter(|(owner, _)| *owner == id) else {
            return false;
        };
        let radius = radius.max(1.0);
        let dx = pos.0 - origin.0;
        let dy = pos.1 - origin.1;
        let len = (dx * dx + dy * dy).sqrt();
        let scale = if len > radius { radius / len } else { 1.0 };
        self.move_axis = ((dx * scale) / radius, -(dy * scale) / radius);
        self.joy = Some((owner, origin));
        true
    }

    pub fn joy_end(&mut self, id: u64) {
        if self.joy.is_some_and(|(owner, _)| owner == id) {
            self.joy = None;
            self.move_axis = (0.0, 0.0);
        }
    }

    pub fn joy_origin(&self) -> Option<(f32, f32)> {
        self.joy.map(|(_, origin)| origin)
    }

    // ----------------------------------------------------------------- mirada

    pub fn look_start(&mut self, id: u64, pos: (f32, f32)) {
        if self.look.is_some() {
            return;
        }
        self.look = Some((id, pos));
    }

    /// Acumula el desplazamiento de mirada. Devuelve `true` si el dedo era
    /// el encargado de mirar.
    pub fn look_move(&mut self, id: u64, pos: (f32, f32)) -> bool {
        let Some((owner, last)) = self.look.filter(|(owner, _)| *owner == id) else {
            return false;
        };
        self.look_delta.0 += pos.0 - last.0;
        self.look_delta.1 += pos.1 - last.1;
        self.look = Some((owner, pos));
        true
    }

    pub fn look_end(&mut self, id: u64) {
        if self.look.is_some_and(|(owner, _)| owner == id) {
            self.look = None;
        }
    }

    // --------------------------------------------------------------- botones

    pub fn button_down(&mut self, id: u64, button: TouchButton) {
        if !button.is_hold() || self.is_held(button) {
            return;
        }
        self.held.push((id, button));
    }

    pub fn button_up(&mut self, id: u64) {
        self.held.retain(|(owner, _)| *owner != id);
    }

    // ---------------------------------------------------------------- overlay

    /// Overlay listo para dibujar: layout del frame, centro real del mando
    /// (donde está el dedo o su sitio de reposo) y botones pulsados.
    pub fn overlay(&self, width: f32, height: f32, scale: f32) -> TouchOverlay {
        let layout = TouchLayout::new(width, height, scale);
        let home = layout.joy_home();
        let (base, knob) = match self.joy_origin() {
            Some(origin) => {
                let radius = layout.joy.2;
                let (ax, ay) = self.move_axis;
                (origin, (origin.0 + ax * radius, origin.1 - ay * radius))
            }
            None => (home, home),
        };
        let held = TouchButton::ALL
            .iter()
            .copied()
            .filter(|button| button.is_hold() && self.is_held(*button))
            .collect();
        TouchOverlay {
            layout,
            base,
            knob,
            held,
        }
    }
}

/// Controles táctiles ya maquetados para este frame.
#[derive(Clone, Debug)]
pub struct TouchOverlay {
    pub layout: TouchLayout,
    /// Centro del joystick: donde está el dedo o su sitio de reposo.
    pub base: (f32, f32),
    /// Centro del mando, desplazado según el eje.
    pub knob: (f32, f32),
    /// Botones de mantenimiento pulsados.
    pub held: Vec<TouchButton>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> TouchLayout {
        TouchLayout::new(1520.0, 720.0, 1.5)
    }

    fn rect_of(layout: &TouchLayout, which: TouchButton) -> Rect {
        layout
            .buttons
            .iter()
            .find(|(button, _)| *button == which)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("{which:?} no está en el layout"))
    }

    #[test]
    fn los_botones_caben_en_pantalla() {
        let layout = layout();
        for (button, (x, y, w, h)) in &layout.buttons {
            assert!(*w > 0.0 && *h > 0.0, "{button:?} sin tamaño");
            assert!(
                *x >= 0.0 && *y >= 0.0 && *x + *w <= layout.width && *y + *h <= layout.height,
                "{button:?} sale de la pantalla"
            );
        }
        // Ningún botón se solapa con otro: un toque no puede ser dos cosas.
        for (i, (a, ra)) in layout.buttons.iter().enumerate() {
            for (b, rb) in layout.buttons.iter().skip(i + 1) {
                let overlap = ra.0 < rb.0 + rb.2
                    && rb.0 < ra.0 + ra.2
                    && ra.1 < rb.1 + rb.3
                    && rb.1 < ra.1 + ra.3;
                assert!(!overlap, "{a:?} y {b:?} se solapan");
            }
        }
    }

    #[test]
    fn el_hit_test_prefiere_botones_a_las_zonas() {
        let layout = layout();
        let jump = rect_of(&layout, TouchButton::Jump);
        assert_eq!(
            layout.hit_button(jump.0 + 4.0, jump.1 + 4.0),
            Some(TouchButton::Jump)
        );
        // El esprint vive dentro de la zona de joystick, pero manda el botón.
        let sprint = rect_of(&layout, TouchButton::Sprint);
        assert!(layout.in_joystick_zone(sprint.0 + 4.0, sprint.1 + 4.0));
        assert_eq!(
            layout.hit_button(sprint.0 + 4.0, sprint.1 + 4.0),
            Some(TouchButton::Sprint)
        );
        // La esquina inferior derecha no es de joystick: ahí se mira.
        assert!(!layout.in_joystick_zone(layout.width - 40.0, layout.height - 40.0));
    }

    #[test]
    fn el_joystick_se_limita_al_radio() {
        let mut touch = TouchState::new();
        touch.joy_start(1, (100.0, 600.0));
        // Más allá del radio: el eje no puede superar 1.
        assert!(touch.joy_move(1, (100.0 + 500.0, 600.0), 60.0));
        assert!((touch.move_axis.0 - 1.0).abs() < 1e-4);
        assert_eq!(touch.move_axis.1, 0.0);
        // Arriba en pantalla (y menor) es avanzar.
        touch.joy_move(1, (100.0, 600.0 - 30.0), 60.0);
        assert!((touch.move_axis.1 - 0.5).abs() < 1e-4);
        touch.joy_end(1);
        assert_eq!(touch.move_axis, (0.0, 0.0));
    }

    #[test]
    fn un_toque_limpio_no_es_arrastre() {
        let mut touch = TouchState::new();
        assert!(touch.pointer_start(7, (0.0, 0.0), PointerKind::Free));
        let mov = touch.pointer_move(7, (10.0, 10.0)).unwrap();
        assert_eq!(mov.kind, PointerKind::Free);
        let end = touch.pointer_end(7).unwrap();
        assert!(end.tap);

        assert!(touch.pointer_start(8, (0.0, 0.0), PointerKind::Free));
        touch.pointer_move(8, (40.0, 10.0));
        let mov = touch.pointer_move(8, (80.0, 10.0)).unwrap();
        let end = touch.pointer_end(8).unwrap();
        assert!(!end.tap);
        assert!(mov.moved >= 80.0, "el recorrido se acumula");
    }

    #[test]
    fn un_slider_consumido_no_vuelve_a_pulsar_al_soltar() {
        let mut touch = TouchState::new();
        assert!(touch.pointer_start(3, (0.0, 0.0), PointerKind::Consumed));
        let end = touch.pointer_end(3).unwrap();
        assert!(!end.tap, "el arrastre ya se resolvió al pulsar");
    }

    #[test]
    fn el_overlay_refleja_los_botones_pulsados() {
        let mut touch = TouchState::new();
        touch.button_down(4, TouchButton::Jump);
        touch.button_down(5, TouchButton::Melee);
        let overlay = touch.overlay(1520.0, 720.0, 1.5);
        assert_eq!(overlay.held, vec![TouchButton::Jump]);
        // Sin dedo en el joystick, el mando vuelve a su sitio de reposo.
        assert_eq!(overlay.base, overlay.knob);
        let home = overlay.layout.joy_home();
        assert_eq!(overlay.base, home);
    }

    #[test]
    fn la_mirada_se_acumula_y_se_consume() {
        let mut touch = TouchState::new();
        touch.look_start(2, (500.0, 300.0));
        assert!(touch.look_move(2, (512.0, 306.0)));
        assert!(touch.look_move(2, (520.0, 310.0)));
        assert!(!touch.look_move(9, (0.0, 0.0)), "otro dedo no mira");
        assert_eq!(touch.take_look_delta(), (20.0, 10.0));
        assert_eq!(touch.take_look_delta(), (0.0, 0.0));
        touch.look_end(2);
        assert!(!touch.look_move(2, (600.0, 300.0)));
    }
}
