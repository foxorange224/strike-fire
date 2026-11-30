//! Reloj de simulación de paso fijo.
//!
//! El bucle de render llega con un `dt` irregular (vsync, carga del sistema).
//! Este acumulador lo convierte en un número entero de pasos de duración
//! constante, y expone `alpha` (0..1) para interpolar lo que se dibuja entre
//! dos ticks. Así la física es determinista y el render no tiembla.

use std::fmt;

/// Resultado de un frame: cuántos ticks simular y cómo interpolar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepInfo {
    /// Pasos fijos que hay que ejecutar en este frame.
    pub steps: u32,
    /// Fracción del tick ya acumulada pero aún no simulada (`0.0..1.0`).
    pub alpha: f32,
    /// Índice del último tick simulado. Base del netcode (Paso 5).
    pub tick: u64,
}

/// Acumulador de tiempo con techo de pasos.
#[derive(Debug, Clone)]
pub struct FixedStepper {
    dt: f64,
    accumulator: f64,
    max_steps: u32,
    tick: u64,
}

impl FixedStepper {
    pub fn new(hz: u32, max_steps: u32) -> Self {
        assert!(hz > 0, "la frecuencia de tick debe ser > 0");
        assert!(max_steps > 0, "max_steps debe ser > 0");
        Self {
            dt: 1.0 / f64::from(hz),
            accumulator: 0.0,
            max_steps,
            tick: 0,
        }
    }

    /// Frecuencia configurada, en Hz.
    pub fn hz(&self) -> f64 {
        1.0 / self.dt
    }

    /// Duración de un paso, en segundos.
    pub fn dt(&self) -> f64 {
        self.dt
    }

    /// Último tick simulado.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Avanza `frame_dt` segundos y dice cuántos pasos toca simular.
    ///
    /// El tiempo que exceda `max_steps` ticks se **descarta** a propósito: es
    /// preferible que el juego vaya un poco lento un instante a que la física
    /// intente recuperarse para siempre.
    pub fn advance(&mut self, frame_dt: f64) -> StepInfo {
        if frame_dt.is_finite() && frame_dt > 0.0 {
            self.accumulator += frame_dt;
        }

        let max_time = self.dt * f64::from(self.max_steps);
        if self.accumulator > max_time {
            self.accumulator = max_time;
        }

        let mut steps = (self.accumulator / self.dt).floor() as u32;
        steps = steps.min(self.max_steps);
        self.accumulator -= f64::from(steps) * self.dt;
        // El acumulador puede quedar en -épsilon por redondeo.
        self.accumulator = self.accumulator.max(0.0);

        self.tick += u64::from(steps);

        StepInfo {
            steps,
            alpha: (self.accumulator / self.dt) as f32,
            tick: self.tick,
        }
    }
}

impl fmt::Display for FixedStepper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FixedStepper({} Hz, tick {})", self.hz(), self.tick)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_segundo_produce_el_numero_de_ticks_esperado() {
        let mut stepper = FixedStepper::new(60, 5);
        let mut total = 0;
        for _ in 0..60 {
            total += stepper.advance(1.0 / 60.0).steps;
        }
        // El redondeo en coma flotante permite ±1 tick.
        assert!((total as i64 - 60).abs() <= 1, "ticks: {total}");
    }

    #[test]
    fn alpha_interpola_entre_ticks() {
        let mut stepper = FixedStepper::new(60, 5);
        let half = 1.0 / 120.0;

        let first = stepper.advance(half);
        assert_eq!(first.steps, 0);
        assert!((first.alpha - 0.5).abs() < 1e-3, "alpha: {}", first.alpha);

        let second = stepper.advance(half);
        assert_eq!(second.steps, 1);
        assert!(second.alpha < 1e-3, "alpha: {}", second.alpha);
        assert_eq!(second.tick, 1);
    }

    #[test]
    fn un_frame_gigante_se_recorta_al_techo() {
        let mut stepper = FixedStepper::new(60, 5);
        let info = stepper.advance(10.0);
        assert_eq!(info.steps, 5);
        assert!((0.0..1.0).contains(&info.alpha));
        assert_eq!(info.tick, 5);
    }

    #[test]
    fn tiempo_nulo_o_negativo_no_avanza() {
        let mut stepper = FixedStepper::new(60, 5);
        assert_eq!(stepper.advance(0.0).steps, 0);
        assert_eq!(stepper.advance(-1.0).steps, 0);
        assert_eq!(stepper.advance(f64::NAN).steps, 0);
    }
}
