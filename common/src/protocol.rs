use crate::chat::{ChatLine, ServerAction};
use crate::combat::HitZone;
use crate::physics::MovementFlags;
use crate::physics::input::InputCommand;
use crate::script::ScriptLog;
use serde::{Deserialize, Serialize};

/// Información autoritativa de una muerte. El cliente la usa para arrancar el
/// ragdoll: la zona recibe el impulso y el resto del cuerpo sale arrastrado.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeathInfo {
    pub zone: HitZone,
    /// Velocidad inicial en bloques/s aplicada a la zona impactada.
    pub impulse: glam::Vec3,
}

/// Equipo de un jugador en los modos por equipos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Team {
    #[default]
    None,
    Red,
    Blue,
}

impl Team {
    pub fn label(self) -> &'static str {
        match self {
            Team::None => "FFA",
            Team::Red => "Rojo",
            Team::Blue => "Azul",
        }
    }

    /// Color de HUD: rojo, azul o gris neutro.
    pub fn color(self) -> [f32; 4] {
        match self {
            Team::None => [0.75, 0.8, 0.9, 1.0],
            Team::Red => [1.0, 0.42, 0.38, 1.0],
            Team::Blue => [0.42, 0.62, 1.0, 1.0],
        }
    }

    pub fn for_player(id: u32, teams: bool) -> Self {
        if !teams {
            Team::None
        } else if id.is_multiple_of(2) {
            Team::Red
        } else {
            Team::Blue
        }
    }

    /// Dos jugadores de un mismo equipo real no deben dañarse entre sí. En
    /// FFA (`None`) no hay equipos y todo el mundo es dañable.
    pub fn is_friendly(self, other: Team) -> bool {
        matches!(
            (self, other),
            (Team::Red, Team::Red) | (Team::Blue, Team::Blue)
        )
    }
}

/// Estado de un jugador que viaja en cada snapshot (60 Hz).
///
/// `movement` sustituye a los antiguos booleanos sueltos (`sneaking`,
/// `sprinting`, `on_ground`): es un byte de flags que describe todas las
/// combinaciones posibles sin ambigüedad. `name`, `ping_ms`, `kills`, `deaths`
/// y `team` alimentan la tabla de TAB sin mensajes adicionales.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerState {
    pub id: u32,
    pub name: String,
    pub pos: glam::Vec3,
    pub vel: glam::Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub movement: MovementFlags,
    /// Dirección horizontal deseada por el input, en espacio de mundo y
    /// normalizada. Cero si el jugador no se está moviendo. Permite animar
    /// adelante, atrás y strafe sin deducirlo de la velocidad (que incluye
    /// retrocesos y empujes).
    pub move_dir: glam::Vec2,
    /// Retroceso autoritativo de melee. El cliente lo predice al recibir el
    /// golpe y lo sincroniza con el snapshot.
    pub knockback: glam::Vec3,
    /// Empuje autoritativo entre jugadores. Se separa del knockback de melee
    /// porque decae mucho más rápido.
    pub push_vel: glam::Vec3,
    pub eye_height: f32,
    pub health: f32,
    /// Presente solo mientras el jugador está muerto. El cliente lo usa para
    /// iniciar el ragdoll en la zona correcta.
    pub death: Option<DeathInfo>,
    pub ping_ms: u32,
    pub kills: u32,
    pub deaths: u32,
    pub team: Team,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello {
        name: String,
        version: u8,
    },
    Input(InputCommand),
    Ping {
        t: u64,
    },
    /// RTT medido por el cliente con el último Pong. El servidor lo replica en
    /// el snapshot para que la tabla de TAB pueda mostrar la latencia de todos.
    ReportPing {
        ping_ms: u16,
    },
    /// El cliente quiere reaparecer ya (revivir manualmente). El servidor solo
    /// lo acepta si está muerto; así no sirve para teletransportarse.
    Respawn,
    /// Suicidio solicitado por el cliente (tecla K). El servidor es quien
    /// decide la muerte y la vida resultante; el cliente no la cambia en local.
    Kill,
    MeleeAttack {
        origin: glam::Vec3,
        dir: glam::Vec3,
    },
    ThrowGrenade {
        origin: glam::Vec3,
        dir: glam::Vec3,
    },
    GrenadeThrow {
        origin: glam::Vec3,
        dir: glam::Vec3,
    },
    /// Mensaje de chat ya saneado por el cliente. El servidor lo vuelve a
    /// sanear y decide si es un comando autoritativo o texto normal.
    Chat {
        text: String,
    },
    /// Petición explícita de reinicio/apagado. Solo se acepta al host.
    ServerCommand {
        action: ServerAction,
    },
    /// Cierre limpio: el servidor elimina la sesión al instante en vez de
    /// esperar el timeout de 10 s.
    Disconnect,
    /// Fragmento de voz PCM mono 16 kHz con signo, 16 bits little-endian.
    /// Cada paquete dura 20 ms (320 muestras, 640 bytes).
    Voice {
        seq: u32,
        data: Vec<u8>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
    Welcome {
        id: u32,
        tick: u64,
        /// Nombre definitivo asignado por el servidor tras sanear y resolver
        /// duplicados. Puede no coincidir con el que pidió el cliente.
        name: String,
    },
    Snapshot(Snapshot),
    Pong {
        t: u64,
    },
    /// Un jugador nuevo ha entrado. Se difunde aparte del snapshot para que el
    /// aviso de chat no dependa de comparar listas.
    PlayerJoined {
        id: u32,
        name: String,
        team: Team,
    },
    /// Un jugador se ha desconectado (timeout o cierre).
    PlayerLeft {
        id: u32,
        name: String,
    },
    /// Un ataque válido, aunque no alcance a nadie. Los demás clientes lo usan
    /// para reproducir la animación del brazo del atacante.
    MeleeSwing {
        attacker: u32,
    },
    MeleeHit {
        attacker: u32,
        target: u32,
        dmg: f32,
        zone: HitZone,
        /// Retroceso autoritativo: x/z es la velocidad horizontal inicial y
        /// `y` la velocidad vertical que levanta al objetivo.
        knockback: glam::Vec3,
    },
    GrenadeSpawn {
        id: u32,
        origin: glam::Vec3,
        dir: glam::Vec3,
    },
    GrenadeExplode {
        id: u32,
        pos: glam::Vec3,
    },
    GrenadeExplosion {
        id: u32,
        pos: glam::Vec3,
    },
    /// El servidor rechaza la conexión (por ejemplo, aforo completo). El
    /// cliente deja de reintentar y muestra el motivo.
    Reject {
        reason: String,
    },
    /// Línea de chat difundida por el servidor: mensajes, avisos y errores.
    Chat {
        line: ChatLine,
    },
    /// Log de un script Lua del servidor, para depuración en vivo.
    ScriptLog {
        log: ScriptLog,
    },
    /// El servidor se está apagando o reiniciando. El cliente lo muestra en
    /// el chat; si es apagado, vuelve al menú.
    ServerShutdown {
        restart: bool,
    },
    /// Fragmento de voz de otro jugador. El servidor añade `from`.
    Voice {
        from: u32,
        seq: u32,
        data: Vec<u8>,
    },
    /// Un mod autoritativo del servidor cambió un bloque. El cliente aplica
    /// el mismo cambio antes de reconstruir la malla del mundo.
    BlockChanged {
        min: glam::Vec3,
        max: glam::Vec3,
        material: String,
    },
    /// Teletransporte autoritativo pedido por un mod del servidor.
    Teleport {
        id: u32,
        pos: glam::Vec3,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub tick: u64,
    pub server_time: f64,
    pub players: Vec<PlayerState>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    Fire {
        from: u32,
        origin: glam::Vec3,
        dir: glam::Vec3,
    },
    Hit {
        target: u32,
        dmg: f32,
    },
    RoundState {
        round: u32,
        state: u8,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_fuego_amigo_solo_afecta_a_equipos_reales() {
        assert!(Team::Red.is_friendly(Team::Red));
        assert!(Team::Blue.is_friendly(Team::Blue));
        assert!(!Team::Red.is_friendly(Team::Blue));
        assert!(!Team::Blue.is_friendly(Team::Red));
        // En FFA nadie comparte equipo: `None` no es amigo de `None`.
        assert!(!Team::None.is_friendly(Team::None));
        assert!(!Team::None.is_friendly(Team::Red));
    }
}
