//! `sf-server` — servidor autoritativo.
//!
//! Simulación autoritativa y transporte UDP. Sin `--dedicated` funciona como
//! host & play: el servidor se apaga cuando se va el host. Con `--dedicated`
//! sigue activo aunque se desconecten todos los jugadores.

use std::env;

mod net;
mod session;
mod sim;

const DEFAULT_BIND: &str = "0.0.0.0:27015";
const DEFAULT_NAME: &str = "Strike Fire Server";
const DEFAULT_MAP: &str = "probe_map";
const DEFAULT_MODE: &str = "ffa";
const DEFAULT_MAX_PLAYERS: u32 = 10;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut bind = DEFAULT_BIND.to_string();
    let mut name = DEFAULT_NAME.to_string();
    let mut map = DEFAULT_MAP.to_string();
    let mut mode = DEFAULT_MODE.to_string();
    let mut max_players = DEFAULT_MAX_PLAYERS;
    let mut dedicated = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dedicated" => dedicated = true,
            "--bind" => {
                if let Some(addr) = args.next() {
                    bind = addr;
                }
            }
            "--name" => {
                if let Some(n) = args.next() {
                    name = n;
                }
            }
            "--map" => {
                if let Some(m) = args.next() {
                    map = m;
                }
            }
            "--mode" => {
                if let Some(m) = args.next() {
                    mode = m;
                }
            }
            "--max-players" => {
                if let Some(n) = args.next() {
                    if let Ok(value) = n.parse::<u32>() {
                        max_players = value.clamp(1, 64);
                    } else {
                        log::warn!("--max-players inválido: {n}");
                    }
                }
            }
            "--help" | "-h" => {
                println!(
                    "uso: sf-server [--bind {DEFAULT_BIND}] [--name \"{DEFAULT_NAME}\"] \
                     [--map {DEFAULT_MAP}] [--mode ffa|teams] [--max-players {DEFAULT_MAX_PLAYERS}] \
                     [--dedicated]"
                );
                return;
            }
            other => log::warn!("argumento desconocido: {other}"),
        }
    }

    let mode = match mode.to_ascii_lowercase().as_str() {
        "teams" | "equipos" | "tdm" => "teams",
        "ffa" | "dm" | "todos" => "ffa",
        other => {
            log::warn!("modo desconocido '{other}', se usa ffa");
            "ffa"
        }
    };

    let map = match map.as_str() {
        "probe_map" | "" => "probe_map".to_string(),
        other => {
            log::warn!("mapa '{other}' no disponible; se usa probe_map");
            "probe_map".to_string()
        }
    };

    log::info!("sf-server {}", env!("CARGO_PKG_VERSION"));
    log::info!("tick de simulación: {} Hz", sf_common::consts::TICK_HZ);
    log::info!("mapa: {map}  modo: {mode}  máximo: {max_players} jugadores");
    log::info!(
        "modalidad: {}",
        if dedicated { "dedicado" } else { "host & play" }
    );
    log::info!("listo para escuchar en {bind}");
    let addr: std::net::SocketAddr = bind.parse().expect("bind addr invalido");
    let outcome = sim::run(addr, name, map, mode.to_string(), max_players, dedicated);
    if outcome == sim::RunOutcome::Restart {
        restart_process();
    }
}

/// Vuelve a ejecutar el servidor con los mismos argumentos. En Unix se usa
/// `exec` para conservar el PID (el cliente que lo lanzó sigue pudiendo
/// cerrarlo) y liberar el puerto UDP al reemplazar la imagen del proceso.
fn restart_process() -> ! {
    let mut args = env::args();
    let exe = args.next().unwrap_or_else(|| "sf-server".to_string());
    let rest: Vec<String> = args.collect();
    log::info!("reiniciando {exe} con {} argumento(s)", rest.len());
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(&rest);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        log::error!("no se pudo reiniciar el servidor: {err}");
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(status) => std::process::exit(status.code().unwrap_or(0)),
            Err(err) => {
                log::error!("no se pudo reiniciar el servidor: {err}");
                std::process::exit(1);
            }
        }
    }
}
