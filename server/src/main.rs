//! `sf-server` — servidor autoritativo.
//!
//! **Estado actual (Fase 1, Paso 0):** esqueleto del binario. La simulación
//! autoritativa y el transporte UDP llegan en el Paso 5; la física y el
//! protocolo que usará ya están en `sf-common`.

use std::env;

mod net;
mod session;
mod sim;

const DEFAULT_BIND: &str = "0.0.0.0:27015";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut bind = DEFAULT_BIND.to_string();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(addr) = args.next() {
                    bind = addr;
                }
            }
            "--help" | "-h" => {
                println!("uso: sf-server [--bind {DEFAULT_BIND}]");
                return;
            }
            other => log::warn!("argumento desconocido: {other}"),
        }
    }

    log::info!("sf-server {} (Fase 1)", env!("CARGO_PKG_VERSION"));
    log::info!("tick de simulación: {} Hz", sf_common::consts::TICK_HZ);
    log::info!("listo para escuchar en {bind} — la red se implementa en el Paso 5");
}
