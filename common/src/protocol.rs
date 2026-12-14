use crate::chat::{ChatLine, ServerAction};
use crate::combat::HitZone;
use crate::consts::WORLD_STATE_MAX_PARTS;
use crate::physics::MovementFlags;
use crate::physics::input::InputCommand;
use crate::script::ScriptLog;
use crate::world::{Block, Hole, Material};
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

/// Bloque serializable de un `WorldState` o `BlockChanged`. El material viaja
/// como nombre estable (`"stone"`, `"grass"`, `"metal"`) para no atar el
/// protocolo al enum interno.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetBlock {
    pub min: glam::Vec3,
    pub max: glam::Vec3,
    pub material: String,
}

impl NetBlock {
    /// Valida coordenadas, tamaño y material antes de tocar el mundo.
    pub fn is_valid(&self) -> bool {
        let size = self.max - self.min;
        self.min.is_finite()
            && self.max.is_finite()
            && size.x > 0.0
            && size.y > 0.0
            && size.z > 0.0
            && size.max_element() <= 32.0
            && self.min.length_squared() < 512.0 * 512.0
            && Material::from_name(&self.material).is_some()
    }

    /// Convierte a bloque de simulación; `None` si el paquete es inválido.
    pub fn to_block(&self) -> Option<Block> {
        if !self.is_valid() {
            return None;
        }
        Some(Block::new(
            self.min,
            self.max,
            Material::from_name(&self.material)?,
        ))
    }
}

impl From<&Block> for NetBlock {
    fn from(block: &Block) -> Self {
        Self {
            min: block.min,
            max: block.max,
            material: block.material.name().to_string(),
        }
    }
}

/// Rectángulo del piso en coordenadas XZ.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetFloor {
    pub min: glam::Vec2,
    pub max: glam::Vec2,
}

impl NetFloor {
    pub fn is_valid(&self) -> bool {
        self.min.is_finite()
            && self.max.is_finite()
            && self.max.x > self.min.x
            && self.max.y > self.min.y
            && self.min.length_squared() < 512.0 * 512.0
            && self.max.length_squared() < 512.0 * 512.0
    }
}

/// Hueco rectangular del piso en coordenadas XZ.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetHole {
    pub min: glam::Vec2,
    pub max: glam::Vec2,
}

impl NetHole {
    pub fn is_valid(&self) -> bool {
        self.min.is_finite()
            && self.max.is_finite()
            && self.max.x > self.min.x
            && self.max.y > self.min.y
            && self.min.length_squared() < 512.0 * 512.0
            && self.max.length_squared() < 512.0 * 512.0
    }

    pub fn to_hole(self) -> Option<Hole> {
        self.is_valid().then_some(Hole {
            min: self.min,
            max: self.max,
        })
    }
}

/// Fragmento de una resincronización completa del mundo.
///
/// El fragmento 0 lleva el suelo; los huecos y bloques se reparten en orden
/// sin partir una entrada. El cliente aplica el mundo cuando ha recibido todos
/// los fragmentos de la misma `revision`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldStateChunk {
    pub revision: u32,
    pub part: u16,
    pub parts: u16,
    pub floor: Option<NetFloor>,
    pub holes: Vec<NetHole>,
    pub blocks: Vec<NetBlock>,
}

impl WorldStateChunk {
    /// Forma del fragmento, independiente de que el contenido sea válido.
    pub fn has_valid_shape(&self) -> bool {
        self.parts > 0 && self.parts <= WORLD_STATE_MAX_PARTS && self.part < self.parts
    }
}

/// Estado de un jugador que viaja en cada snapshot (30 Hz).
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
        /// Instancia del cliente. Un puerto UDP reutilizado por otro proceso
        /// no debe heredar la secuencia de inputs de la sesión anterior.
        session: u64,
    },
    /// `seq` empieza en 1 y no se repite mientras viva la sesión. El servidor
    /// descarta duplicados y paquetes viejos con [`crate::seq::is_newer`].
    Input {
        seq: u32,
        command: InputCommand,
    },
    Ping {
        t: u64,
    },
    /// RTT medido por el cliente con el último Pong. El servidor lo replica en
    /// el snapshot para que la tabla de TAB pueda mostrar la latencia de todos.
    ReportPing {
        ping_ms: u16,
    },
    /// El cliente detectó un hueco en la revisión del mundo y pide una
    /// resincronización completa. `known_revision` permite al servidor saber
    /// qué fragmentos necesita.
    RequestWorld {
        known_revision: u32,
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
        /// Revisión autoritativa del mundo en el momento de entrar. Si es
        /// mayor que 0, al Welcome le siguen los fragmentos de `WorldState`.
        world_revision: u32,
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
    /// Un mod autoritativo del servidor cambió un bloque. La revisión es
    /// contigua a la última aplicada; un paquete adelantado se guarda en cola.
    BlockChanged {
        revision: u32,
        min: glam::Vec3,
        max: glam::Vec3,
        material: String,
    },
    /// Resincronización completa del mundo, troceada para no superar el MTU.
    WorldState(WorldStateChunk),
    /// Teletransporte autoritativo pedido por un mod del servidor.
    Teleport {
        id: u32,
        pos: glam::Vec3,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// Secuencia global del servidor, una por ronda de snapshots. Permite
    /// rechazar duplicados y paquetes viejos sin mirar el tick.
    pub seq: u32,
    pub tick: u64,
    pub server_time: f64,
    /// Último `Input.seq` aplicado para este destinatario.
    pub acked_input: u32,
    /// Revisión autoritativa del mundo en este tick.
    pub world_revision: u32,
    pub players: Vec<PlayerState>,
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

    #[test]
    fn valida_bloques_y_materiales_del_mundo() {
        let good = NetBlock {
            min: glam::Vec3::new(-1.0, 0.0, -1.0),
            max: glam::Vec3::new(1.0, 1.0, 1.0),
            material: "stone".into(),
        };
        assert!(good.is_valid());
        assert_eq!(good.to_block().unwrap().material, Material::Stone);

        let mut bad = good.clone();
        bad.material = "desconocido".into();
        assert!(!bad.is_valid());
        assert!(bad.to_block().is_none());

        let mut bad = good.clone();
        bad.max.x = bad.min.x;
        assert!(!bad.is_valid());

        let mut bad = good;
        bad.max.y = 64.0;
        assert!(!bad.is_valid(), "un lado mayor de 32 se rechaza");
    }

    #[test]
    fn valida_la_forma_de_un_fragmento_de_mundo() {
        let chunk = WorldStateChunk {
            revision: 3,
            part: 0,
            parts: 2,
            floor: None,
            holes: Vec::new(),
            blocks: Vec::new(),
        };
        assert!(chunk.has_valid_shape());
        assert!(
            !WorldStateChunk {
                part: 2,
                ..chunk.clone()
            }
            .has_valid_shape()
        );
        assert!(!WorldStateChunk { parts: 0, ..chunk }.has_valid_shape());
    }
}
