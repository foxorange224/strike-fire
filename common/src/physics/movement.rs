//! Estado de movimiento explícito que viaja en los snapshots.
//!
//! Antes el cliente deducía el deslizamiento o el salto a partir de la
//! velocidad y de `on_ground`. Eso dejaba combinaciones ambiguas (por ejemplo,
//! agachado + en el aire) y hacía que el modelo remoto perdiera el slide. ahora
//! el servidor manda un byte de flags construido en el mismo tick que simula.

use serde::{Deserialize, Serialize};

use super::input::InputCommand;

/// Flags de movimiento. Se serializan como un único byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovementFlags(pub u8);

impl MovementFlags {
    pub const ON_GROUND: u8 = 1 << 0;
    pub const MOVING: u8 = 1 << 1;
    pub const SPRINTING: u8 = 1 << 2;
    pub const SNEAKING: u8 = 1 << 3;
    pub const SLIDING: u8 = 1 << 4;
    pub const AIRBORNE: u8 = 1 << 5;
    pub const JUMPING: u8 = 1 << 6;
    pub const FALLING: u8 = 1 << 7;

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }

    pub const fn with(mut self, flag: u8) -> Self {
        self.0 |= flag;
        self
    }

    pub const fn without(mut self, flag: u8) -> Self {
        self.0 &= !flag;
        self
    }

    pub fn from_input(
        input: &InputCommand,
        sneaking: bool,
        sliding: bool,
        on_ground: bool,
        velocity_y: f32,
    ) -> Self {
        let mut flags = Self::empty();
        if on_ground {
            flags = flags.with(Self::ON_GROUND);
        } else {
            flags = flags.with(Self::AIRBORNE);
            if velocity_y > 0.1 {
                flags = flags.with(Self::JUMPING);
            } else {
                flags = flags.with(Self::FALLING);
            }
        }
        let moving = input.forward.abs() > 0.01 || input.strafe.abs() > 0.01;
        if moving {
            flags = flags.with(Self::MOVING);
        }
        if moving && input.sprint && !sneaking {
            flags = flags.with(Self::SPRINTING);
        }
        if sneaking {
            flags = flags.with(Self::SNEAKING);
        }
        if sliding {
            flags = flags.with(Self::SLIDING);
        }
        flags
    }

    pub fn on_ground(self) -> bool {
        self.has(Self::ON_GROUND)
    }

    pub fn moving(self) -> bool {
        self.has(Self::MOVING)
    }

    pub fn sprinting(self) -> bool {
        self.has(Self::SPRINTING)
    }

    pub fn sneaking(self) -> bool {
        self.has(Self::SNEAKING)
    }

    pub fn sliding(self) -> bool {
        self.has(Self::SLIDING)
    }

    pub fn airborne(self) -> bool {
        self.has(Self::AIRBORNE)
    }

    pub fn jumping(self) -> bool {
        self.has(Self::JUMPING)
    }

    pub fn falling(self) -> bool {
        self.has(Self::FALLING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quieto_en_el_suelo_solo_marca_on_ground() {
        let flags = MovementFlags::from_input(&InputCommand::default(), false, false, true, 0.0);
        assert_eq!(flags.bits(), MovementFlags::ON_GROUND);
    }

    #[test]
    fn esprintar_y_agacharse_son_compatibles_con_los_flags() {
        let sprint = InputCommand {
            forward: 1.0,
            sprint: true,
            ..Default::default()
        };
        let flags = MovementFlags::from_input(&sprint, false, false, true, 0.0);
        assert!(flags.moving());
        assert!(flags.sprinting());
        assert!(!flags.sneaking());

        let crouch = InputCommand {
            forward: 1.0,
            sprint: true,
            sneak: true,
            ..Default::default()
        };
        let flags = MovementFlags::from_input(&crouch, true, true, false, 2.0);
        assert!(flags.sneaking());
        assert!(flags.sliding());
        assert!(flags.airborne());
        assert!(flags.jumping());
        assert!(!flags.sprinting(), "agachado no debe marcar sprint");
    }

    #[test]
    fn subir_y_caer_se_distinguen() {
        let idle = InputCommand::default();
        let up = MovementFlags::from_input(&idle, false, false, false, 3.0);
        let down = MovementFlags::from_input(&idle, false, false, false, -3.0);
        assert!(up.jumping() && !up.falling());
        assert!(down.falling() && !down.jumping());
        assert!(up.airborne() && down.airborne());
    }
}
