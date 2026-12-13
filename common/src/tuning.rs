//! Constantes de movimiento "estilo Minecraft".
//!
//! # Por qué no se copia el bucle discreto de Minecraft
//!
//! Minecraft integra a 20 ticks/s con valores en bloques/tick (`0.08` de
//! gravedad, `*0.98` de rozamiento...). Ese bucle solo es correcto a 20 Hz: si
//! lo ejecutas 60 veces por segundo, el jugador cae tres veces más despacio.
//!
//! Aquí los mismos números se expresan en **unidades por segundo**, que es lo
//! que hace que se sientan igual a cualquier tick rate:
//!
//! * La gravedad de Minecraft (`0.08` bloques/tick²) en continuo es
//!   `0.08 * 20 * 20 = 32` bloques/s².
//! * El rozamiento de Minecraft no es lineal, es **multiplicativo**
//!   (`v *= 0.98` por tick), y una multiplicación por tick equivale a una
//!   exponencial en continuo: `v *= 0.98^(20·dt)` = `v *= e^(-k·dt)` con
//!   `k = -ln(0.98) * 20`. Por eso `damping()` existe.
//! * Con gravedad constante y rozamiento exponencial, la velocidad terminal es
//!   exactamente `g / k`, y la velocidad de crucero es `aceleración / k`. Los
//!   dos son independientes de `dt`: de ahí el "feel" de Minecraft a 60 Hz.
//!
//! Todos los valores son ajustables en un solo sitio y son los que la Fase 2
//! reutilizará tal cual en el servidor.

/// Frecuencia de referencia de Minecraft, usada solo para documentar y
/// convertir los factores "por tick".
pub const MC_TICK_HZ: f32 = 20.0;

/// Gravedad en bloques/s². Equivale a `0.08` bloques/tick² a 20 Hz.
pub const GRAVITY: f32 = 32.0;

/// Rozamiento vertical por tick de Minecraft (`*0.98`). Genera la caída
/// progresiva y la velocidad terminal.
pub const VERTICAL_DRAG_PER_TICK: f32 = 0.98;

/// Rozamiento horizontal en el aire por tick de Minecraft (`*0.91`).
pub const HORIZONTAL_DRAG_PER_TICK: f32 = 0.91;

/// Rozamiento en el suelo por tick: `0.6` (deslizamiento del bloque) `* 0.91`
/// = `0.546`. Es lo que produce la frenada casi instantánea al soltar WASD.
pub const GROUND_FRICTION_PER_TICK: f32 = 0.546;

/// Velocidad de crucero caminando (bloques/s). Minecraft: 4.317.
pub const WALK_SPEED: f32 = 4.317;

/// Velocidad de crucero agachado. Minecraft: ~1.3.
pub const SNEAK_SPEED: f32 = 1.295;

/// Velocidad de crucero esprintando. Minecraft: 5.612. Se sube algo para que
/// el esprint se note frente a caminar (el usuario lo notaba casi imperceptible).
pub const SPRINT_SPEED: f32 = 6.6;

/// Alcance del golpe cuerpo a cuerpo, en bloques. Compartido por cliente y
/// servidor para que la animación y el daño coincidan.
pub const MELEE_RANGE: f32 = 4.0;

/// Daño de un golpe de melee con los pies en el suelo.
pub const MELEE_DAMAGE: f32 = 10.0;

/// Daño de un golpe de melee mientras el atacante está en el aire.
pub const MELEE_JUMP_DAMAGE: f32 = 20.0;

/// Velocidad horizontal inicial del retroceso de melee, en bloques/s. Con
/// `KNOCKBACK_DAMPING` el desplazamiento total es `v/k = 1` bloque, pero
/// repartido en ~0.35 s para que no sea un teletransporte.
pub const MELEE_KNOCKBACK_SPEED: f32 = 9.0;

/// Componente vertical inicial del retroceso de melee, en bloques/s. Con la
/// gravedad del jugador produce un salto de ~0.20 bloques.
pub const MELEE_KNOCKBACK_LIFT: f32 = 3.6;

/// Amortiguación del retroceso de melee (1/s). Un valor menor haría que el
/// jugador siguiera deslizando demasiado tiempo.
pub const KNOCKBACK_DAMPING: f32 = 9.0;

/// Amortiguación del empuje entre jugadores (1/s). Es más alta que la del
/// melee para que sea un codazo corto y no un deslizamiento largo.
pub const PLAYER_PUSH_DAMPING: f32 = 25.0;

/// Velocidad máxima que puede imprimir un jugador a otro al empujarlo.
pub const PLAYER_PUSH_MAX_SPEED: f32 = 12.0;

/// Holgura del contacto entre jugadores, en bloques. Evita que dos jugadores
/// pegados se empujen mutuamente en cada tick por error de coma flotante.
pub const PLAYER_CONTACT_SLOP: f32 = 0.01;

/// Cadencia mínima entre golpes, compartida por cliente y servidor. El cliente
/// la usa para no encadenar animaciones ni paquetes; el servidor la vuelve a
/// validar para que un cliente modificado no pueda golpear a 400 Hz.
pub const MELEE_COOLDOWN_SECS: f32 = 0.35;

/// Impulso vertical del salto en bloques/s. Minecraft usa `0.42` bloques/tick,
/// pero su integración discreta aterriza en un ápice distinto que el modelo
/// continuo; este valor está calibrado (medido, no estimado) para que con la
/// **integración exacta** de `physics::PlayerState::step` el ápice quede en los
/// 1.2522 bloques de Minecraft. Test: `el_apice_del_salto_queda...`.
pub const JUMP_VELOCITY: f32 = 9.293;

/// Fracción de la aceleración de suelo disponible en el aire (control aéreo).
/// Minecraft es mucho más restrictivo en el aire que en el suelo.
pub const AIR_CONTROL: f32 = 0.2;

// --- Deslizamiento (agacharse en marcha) -----------------------------------

/// Duración del deslizamiento a la velocidad de esprint (segundos). La duración
/// real es proporcional a la velocidad de entrada: correr despacio se desliza
/// menos tiempo que esprintar.
pub const SLIDE_MAX_TIME: f32 = 1.0;

/// Duración mínima, para que un roce con el suelo nunca se sienta instantáneo.
pub const SLIDE_MIN_TIME: f32 = 0.25;

/// Amortiguación durante el deslizamiento (1/s). Muy por debajo de la fricción
/// de suelo: conserva el impulso y se apaga poco a poco. Con 1,4 un esprint
/// recorre unos 3 bloques deslizando antes de volver a andar agachado.
pub const SLIDE_DAMPING: f32 = 1.4;

/// Por debajo de esta velocidad el deslizamiento termina aunque quede tiempo.
pub const SLIDE_END_SPEED: f32 = 0.9;

/// Fracción de la velocidad de caminar a partir de la cual agacharse desliza.
/// Un paseo normal ya desliza; andar agachado (SNEAK_SPEED) no.
pub const SLIDE_MIN_SPEED_FACTOR: f32 = 0.9;

/// Velocidad terminal de caída publicada por Minecraft (bloques/s). El modelo
/// continuo da `GRAVITY / damping(0.98)` ≈ 79.2, un 1 % por encima.
pub const TERMINAL_VELOCITY: f32 = 78.4;

// --- Daño de caída ---------------------------------------------------------

/// Caída libre sin daño, en bloques. Un salto normal queda por debajo.
pub const FALL_SAFE_DISTANCE: f32 = 3.0;

/// Vida perdida por cada bloque caído por encima de `FALL_SAFE_DISTANCE`.
/// Con 100 de vida, una caída de 13 bloques es letal.
pub const FALL_DAMAGE_PER_BLOCK: f32 = 10.0;

/// Daño de caída para una distancia en bloques.
pub fn fall_damage(distance: f32) -> f32 {
    if !distance.is_finite() || distance <= FALL_SAFE_DISTANCE {
        return 0.0;
    }
    ((distance - FALL_SAFE_DISTANCE) * FALL_DAMAGE_PER_BLOCK).clamp(0.0, 100.0)
}

/// Convierte un factor multiplicativo por tick de 20 Hz en una tasa de
/// amortiguación continua (1/s), para usar como `v *= e^(-tasa * dt)`.
pub fn damping(per_tick_factor: f32) -> f32 {
    -per_tick_factor.ln() * MC_TICK_HZ
}

/// Amortiguación del rozamiento en el suelo (1/s).
pub fn ground_damping() -> f32 {
    damping(GROUND_FRICTION_PER_TICK)
}

/// Amortiguación del rozamiento en el aire (1/s).
pub fn air_damping() -> f32 {
    damping(HORIZONTAL_DRAG_PER_TICK)
}

/// Amortiguación de la caída (1/s).
pub fn vertical_damping() -> f32 {
    damping(VERTICAL_DRAG_PER_TICK)
}

/// Velocidad terminal que produce este modelo (bloques/s).
pub fn terminal_velocity() -> f32 {
    GRAVITY / vertical_damping()
}

/// Aceleración horizontal necesaria para alcanzar `target_speed` con la
/// fricción de suelo (`a = v·k`, porque en régimen estacionario `a = v·k`).
pub fn ground_acceleration(target_speed: f32) -> f32 {
    target_speed * ground_damping()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_velocidad_terminal_coincide_con_minecraft() {
        let diff = (terminal_velocity() - TERMINAL_VELOCITY).abs();
        assert!(
            diff < 1.5,
            "terminal: {} (MC {})",
            terminal_velocity(),
            TERMINAL_VELOCITY
        );
    }

    #[test]
    fn la_friccion_de_suelo_frena_casi_de_inmediato() {
        // Tras 1 tick a 20 Hz queda el 54,6 % de la velocidad.
        let after_tick = (-ground_damping() / MC_TICK_HZ).exp();
        assert!((after_tick - GROUND_FRICTION_PER_TICK).abs() < 1e-4);
    }

    #[test]
    fn el_apice_del_salto_queda_alrededor_de_125_bloques() {
        // Misma integración exacta que `physics::PlayerState::step`.
        let mut v = JUMP_VELOCITY;
        let mut y = 0.0;
        let dt = 1.0 / 60.0;
        let k = vertical_damping();
        let terminal = GRAVITY / k;
        let mut apex = 0.0_f32;
        for _ in 0..240 {
            let decay = (-k * dt).exp();
            y += (v + terminal) * (1.0 - decay) / k - terminal * dt;
            v = (v + terminal) * decay - terminal;
            apex = apex.max(y);
        }
        // Minecraft: 1.2522 bloques de ápice.
        assert!((apex - 1.2522).abs() < 0.02, "ápice: {apex:.4}");
    }
}
