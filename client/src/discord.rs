//! Rich Presence de Discord.
//!
//! El cliente publica en el perfil de Discord lo que está haciendo el
//! jugador: la pantalla del menú, la etapa de carga, el mapa de la partida,
//! el servidor, los jugadores conectados y un cronómetro desde que se entró
//! en la partida.
//!
//! En escritorio se habla con la app de Discord por el IPC local
//! (`discord-rich-presence`) en un hilo propio: si Discord no está abierto se
//! reintenta cada quince segundos y, si se cierra mientras se juega, se
//! vuelve a conectar en cuanto haya algo nuevo que publicar. En Android la
//! app de Discord no expone IPC, así que `Presence` es un marcador de
//! posición sin efectos.
//!
//! Para que aparezcan las imágenes hay que subir `branding/banner.png` (1024×576)
//! y `branding/icon.png` (1024×1024) en el portal de desarrolladores de
//! Discord → Rich Presence → Art Assets, con las claves `banner` e `icon`.

/// Identidad de la aplicación en el portal de Discord.
#[cfg(not(target_os = "android"))]
pub const APP_ID: &str = "1582918963527163957";

/// Claves de los assets que hay que subir en el portal de Discord.
#[cfg(not(target_os = "android"))]
pub const ASSET_LARGE: &str = "banner";
#[cfg(not(target_os = "android"))]
pub const ASSET_SMALL: &str = "icon";

/// Segundos desde el epoch, para el cronómetro de la partida. `0` si el reloj
/// del sistema va hacia atrás.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// Grupo que Discord muestra junto a los jugadores (`3/10`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Party {
    /// Identificador estable del grupo: el servidor o la partida local.
    pub id: String,
    /// Jugadores visibles y aforo.
    pub size: (u32, u32),
}

/// Lo que Discord muestra en un momento concreto.
///
/// Es un valor plano para que `App` pueda compararlo con el anterior y no
/// reenviar nada cuando no cambia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceInfo {
    /// Primera línea: lo que el jugador está haciendo (pantalla o partida).
    pub details: String,
    /// Segunda línea: estado de la sesión (servidor, jugadores, pausa…).
    pub state: String,
    /// Texto al pasar el ratón sobre la imagen grande.
    pub image_text: String,
    /// Grupo visible, si se conoce el aforo.
    pub party: Option<Party>,
    /// Inicio de la partida (epoch en segundos) para el cronómetro.
    pub start: Option<i64>,
}

/// Datos de la partida en curso.
#[derive(Clone, Copy, Debug)]
pub struct Match<'a> {
    /// Mapa, si lo sabe el cliente (creación local o anuncio LAN).
    pub map: Option<&'a str>,
    /// Nombre o dirección del servidor al que se está unido.
    pub server: Option<&'a str>,
    /// Modo de juego ya traducido («Por dos equipos»…).
    pub mode: Option<&'a str>,
    /// Jugadores conectados, incluido el local.
    pub players: u32,
    /// Aforo del servidor; `0` si es desconocido.
    pub max_players: u32,
    /// `true` si el servidor lo lanzó este mismo cliente.
    pub hosting: bool,
    pub dead: bool,
    pub map_open: bool,
    pub chat_open: bool,
}

/// Hechos del momento que definen la presencia; los arma `App`.
#[derive(Clone, Copy, Debug)]
pub enum Scene<'a> {
    /// Navegando por el menú (principal, ajustes, mods…).
    Menu { screen: &'a str },
    /// Pantalla de carga: etapa y, si hay red, a qué servidor se entra.
    Loading {
        stage: &'a str,
        server: Option<&'a str>,
    },
    /// En partida.
    Playing(Match<'a>),
    /// En partida con el menú de pausa abierto.
    Paused(Match<'a>),
}

/// Traduce los hechos del juego en lo que Discord publica.
///
/// `start` es el instante en que empezó la partida (o `None` fuera de una),
/// que Discord muestra como cronómetro.
pub fn info(scene: &Scene<'_>, start: Option<i64>) -> PresenceInfo {
    let (details, state, party) = match scene {
        Scene::Menu { screen } => ((*screen).to_string(), "Listo para jugar".to_string(), None),
        Scene::Loading { stage, server } => {
            let state = match server {
                Some(server) => format!("Uniéndose a {server}"),
                None => "Preparando la partida local".to_string(),
            };
            ((*stage).to_string(), state, None)
        }
        Scene::Playing(m) => playing(m, false),
        Scene::Paused(m) => playing(m, true),
    };
    PresenceInfo {
        image_text: format!("Strike Fire · {details}"),
        details,
        state,
        party,
        start,
    }
}

/// Líneas de una partida en curso: el mapa como «lo que hace» y el
/// servidor, el modo y los jugadores como «estado», más el matiz del momento.
fn playing(m: &Match<'_>, paused: bool) -> (String, String, Option<Party>) {
    let details = match m.map {
        Some(map) => format!("Partida en {map}"),
        None if m.server.is_some() => "Partida en línea".to_string(),
        None => "Partida local".to_string(),
    };

    let where_ = m.server.map(str::to_string).unwrap_or_else(|| {
        if m.hosting {
            "Servidor local".to_string()
        } else {
            "Partida local".to_string()
        }
    });
    let players = m.players.max(1);
    let mut parts = vec![where_];
    if let Some(mode) = m.mode {
        parts.push((*mode).to_string());
    }
    parts.push(if m.max_players > 0 {
        format!("{players}/{} jugadores", m.max_players)
    } else if players == 1 {
        "1 jugador".to_string()
    } else {
        format!("{players} jugadores")
    });
    let mut state = parts.join(" · ");

    if paused {
        state.push_str(" · en pausa");
    } else if m.dead {
        state.push_str(" · esperando reaparición");
    } else if m.chat_open {
        state.push_str(" · escribiendo en el chat");
    } else if m.map_open {
        state.push_str(" · viendo el mapa");
    }

    let party = (m.max_players > 0).then(|| Party {
        id: m
            .server
            .map(str::to_string)
            .unwrap_or_else(|| "strike-fire-local".to_string()),
        size: (players, m.max_players),
    });
    (details, state, party)
}

/// Publica la presencia en Discord desde un hilo propio.
#[cfg(not(target_os = "android"))]
pub struct Presence {
    tx: std::sync::mpsc::Sender<Option<PresenceInfo>>,
    /// Último estado enviado: evita reenviar lo mismo en cada frame.
    last: Option<PresenceInfo>,
}

#[cfg(not(target_os = "android"))]
impl Default for Presence {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_os = "android"))]
impl Presence {
    /// Lanza el hilo de IPC. No falla: si Discord no está, se reintenta.
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("discord-ipc".to_string())
            .spawn(move || ipc::run(rx))
            .is_ok();
        if !spawned {
            log::warn!("no se pudo lanzar el hilo de rich presence");
        }
        Self { tx, last: None }
    }

    /// Publica `info` solo si cambia respecto a lo último enviado.
    pub fn update(&mut self, info: PresenceInfo) {
        if self.last.as_ref() == Some(&info) {
            return;
        }
        self.last = Some(info.clone());
        let _ = self.tx.send(Some(info));
    }

    /// Borra la presencia de Discord, por ejemplo al salir del juego.
    pub fn shutdown(&mut self) {
        self.last = None;
        let _ = self.tx.send(None);
    }
}

#[cfg(not(target_os = "android"))]
impl Drop for Presence {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// En Android no hay IPC de Discord: la presencia no existe.
#[cfg(target_os = "android")]
#[derive(Default)]
pub struct Presence;

#[cfg(target_os = "android")]
impl Presence {
    pub fn new() -> Self {
        Presence
    }

    pub fn update(&mut self, _info: PresenceInfo) {}

    pub fn shutdown(&mut self) {}
}

/// Conversión y envío por el IPC local de Discord (solo escritorio).
#[cfg(not(target_os = "android"))]
mod ipc {
    use super::{APP_ID, ASSET_LARGE, ASSET_SMALL, PresenceInfo};
    use discord_rich_presence::{DiscordIpc, DiscordIpcClient, activity};
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::Duration;

    /// Reintento de conexión mientras no haya app de Discord escuchando.
    const RETRY: Duration = Duration::from_secs(15);

    /// Motivo por el que el bucle despierta.
    enum Wake {
        /// Nueva información (o `None` al salir).
        Update(Option<PresenceInfo>),
        /// Sin conexión: toca reintentar.
        Retry,
        /// El hilo principal ya no quiere presencia.
        Gone,
    }

    /// Lo que hace el jugador convertido en la actividad de Discord.
    fn activity_of(info: &PresenceInfo) -> activity::Activity<'_> {
        let mut activity = activity::Activity::new()
            .details(info.details.as_str())
            .state(info.state.as_str())
            .assets(
                activity::Assets::new()
                    .large_image(ASSET_LARGE)
                    .large_text(info.image_text.as_str())
                    .small_image(ASSET_SMALL)
                    .small_text("Strike Fire"),
            );
        if let Some(start) = info.start {
            activity = activity.timestamps(activity::Timestamps::new().start(start));
        }
        if let Some(party) = &info.party {
            // El IPC de Discord espera los dos números como `i32`; el aforo
            // del juego está muy por debajo del desbordamiento.
            activity = activity.party(
                activity::Party::new()
                    .id(party.id.as_str())
                    .size([party.size.0 as i32, party.size.1 as i32]),
            );
        }
        activity
    }

    /// Bucle del hilo: conecta cuando hay algo que publicar, envía solo los
    /// cambios y, si Discord no está o se cierra, vuelve a probar en
    /// `RETRY` mientras siga habiendo algo pendiente.
    pub fn run(rx: Receiver<Option<PresenceInfo>>) {
        let mut client: Option<DiscordIpcClient> = None;
        let mut desired: Option<PresenceInfo> = None;
        let mut sent: Option<PresenceInfo> = None;

        loop {
            if client.is_none() && desired.is_some() {
                let mut candidate = DiscordIpcClient::new(APP_ID);
                match candidate.connect() {
                    Ok(()) => {
                        log::info!("rich presence de Discord conectado");
                        client = Some(candidate);
                    }
                    Err(err) => log::debug!("rich presence de Discord no disponible: {err}"),
                }
            }

            // Publicar solo lo que cambió; si Discord se cierra entre medias,
            // se tira el cliente y la próxima vuelta reconecta.
            let mut broken = false;
            if let (Some(c), Some(info)) = (client.as_mut(), desired.as_ref())
                && sent.as_ref() != Some(info)
            {
                match c.set_activity(activity_of(info)) {
                    Ok(()) => sent = Some(info.clone()),
                    Err(err) => {
                        log::debug!("rich presence: sin publicar ({err}); se reconecta");
                        broken = true;
                    }
                }
            }
            if broken {
                if let Some(mut c) = client.take() {
                    let _ = c.close();
                }
                sent = None;
            }

            // Con conexión se duerme hasta el siguiente cambio; sin ella, se
            // espera poco para volver a probar sin ocupar el hilo.
            let wait = if desired.is_some() && client.is_none() {
                Some(RETRY)
            } else {
                None
            };
            let wake = match wait {
                Some(timeout) => match rx.recv_timeout(timeout) {
                    Ok(msg) => Wake::Update(msg),
                    Err(RecvTimeoutError::Timeout) => Wake::Retry,
                    Err(RecvTimeoutError::Disconnected) => Wake::Gone,
                },
                None => match rx.recv() {
                    Ok(msg) => Wake::Update(msg),
                    Err(_) => Wake::Gone,
                },
            };
            match wake {
                Wake::Retry => {}
                Wake::Gone => break,
                Wake::Update(None) => {
                    if let Some(mut c) = client.take() {
                        let _ = c.clear_activity();
                        let _ = c.close();
                    }
                    break;
                }
                Wake::Update(Some(info)) => desired = Some(info),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn match_in_line() -> Match<'static> {
        Match {
            map: Some("probe_map"),
            server: Some("LAN-Test"),
            mode: Some("Por dos equipos"),
            players: 3,
            max_players: 10,
            hosting: false,
            dead: false,
            map_open: false,
            chat_open: false,
        }
    }

    #[test]
    fn el_menu_publica_la_pantalla_actual() {
        let info = info(
            &Scene::Menu {
                screen: "Menú principal",
            },
            None,
        );
        assert_eq!(info.details, "Menú principal");
        assert_eq!(info.state, "Listo para jugar");
        assert!(info.party.is_none());
        assert!(info.start.is_none());
        assert_eq!(info.image_text, "Strike Fire · Menú principal");
    }

    #[test]
    fn la_union_muestra_la_etapa_y_el_servidor() {
        let info = info(
            &Scene::Loading {
                stage: "Conectando…",
                server: Some("192.168.0.102:27015"),
            },
            None,
        );
        assert_eq!(info.details, "Conectando…");
        assert_eq!(info.state, "Uniéndose a 192.168.0.102:27015");
    }

    #[test]
    fn la_carga_sin_red_es_partida_local() {
        let info = info(
            &Scene::Loading {
                stage: "Cargando mapa…",
                server: None,
            },
            None,
        );
        assert_eq!(info.state, "Preparando la partida local");
    }

    #[test]
    fn la_partida_en_linea_mapa_jugadores_y_grupo() {
        let info = info(&Scene::Playing(match_in_line()), Some(1_700_000_000));
        assert_eq!(info.details, "Partida en probe_map");
        assert_eq!(info.state, "LAN-Test · Por dos equipos · 3/10 jugadores");
        assert_eq!(
            info.party,
            Some(Party {
                id: "LAN-Test".to_string(),
                size: (3, 10)
            })
        );
        assert_eq!(info.start, Some(1_700_000_000));
    }

    #[test]
    fn sin_aforo_conocido_no_se_publica_el_grupo() {
        let mut m = match_in_line();
        m.max_players = 0;
        m.server = Some("192.168.1.50:27015");
        m.map = None;
        m.mode = None;
        let info = info(&Scene::Playing(m), None);
        assert_eq!(info.details, "Partida en línea");
        assert_eq!(info.state, "192.168.1.50:27015 · 3 jugadores");
        assert!(info.party.is_none());
    }

    #[test]
    fn sin_servidor_ni_mapa_se_publica_como_partida_local() {
        let mut m = match_in_line();
        m.server = None;
        m.map = None;
        let info = info(&Scene::Playing(m), None);
        assert_eq!(info.details, "Partida local");
        assert_eq!(
            info.state,
            "Partida local · Por dos equipos · 3/10 jugadores"
        );
    }

    #[test]
    fn el_servidor_lo_lanzado_yo_se_describe_como_local() {
        let mut m = match_in_line();
        m.hosting = true;
        m.server = None;
        m.players = 1;
        m.max_players = 10;
        let info = info(&Scene::Playing(m), None);
        assert_eq!(info.details, "Partida en probe_map");
        assert_eq!(
            info.state,
            "Servidor local · Por dos equipos · 1/10 jugadores"
        );
        assert_eq!(
            info.party.as_ref().map(|p| p.id.as_str()),
            Some("strike-fire-local")
        );
    }

    #[test]
    fn el_estado_refleja_pausa_muerte_mapa_y_chat() {
        let mut m = match_in_line();

        let paused = info(&Scene::Paused(m), None);
        assert!(paused.state.ends_with(" · en pausa"));

        m.dead = true;
        let dead = info(&Scene::Playing(m), None);
        assert!(dead.state.ends_with(" · esperando reaparición"));

        m.dead = false;
        m.chat_open = true;
        let chat = info(&Scene::Playing(m), None);
        assert!(chat.state.ends_with(" · escribiendo en el chat"));

        m.chat_open = false;
        m.map_open = true;
        let map = info(&Scene::Playing(m), None);
        assert!(map.state.ends_with(" · viendo el mapa"));
    }

    #[test]
    fn una_sola_partida_se_cuenta_en_singular() {
        let mut m = match_in_line();
        m.players = 1;
        m.max_players = 0;
        let info = info(&Scene::Playing(m), None);
        assert!(info.state.ends_with(" · 1 jugador"));
    }
}
