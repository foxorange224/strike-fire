//! `sf-client` — entrada de escritorio.
//!
//! La lógica compartida con Android vive en `lib.rs`; este binario solo
//! inicializa logs, interpreta `--connect` y lanza el bucle de eventos.

// En Windows el juego se distribuye sin ventana de consola. Los logs van a
// `sf-client.log` junto al ejecutable para poder diagnosticar fallos.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::env;

use winit::event_loop::EventLoop;

#[cfg(target_os = "windows")]
fn init_logging() {
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    match std::fs::File::create("sf-client.log") {
        Ok(file) => builder
            .target(env_logger::Target::Pipe(Box::new(file)))
            .init(),
        Err(_) => builder.init(),
    }
}

#[cfg(not(target_os = "windows"))]
fn init_logging() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
}

fn main() {
    init_logging();

    let mut connect: Option<String> = None;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--connect" => connect = args.next(),
            "--offline" => connect = None,
            "--help" | "-h" => {
                println!("uso: sf-client [--offline | --connect host:puerto]");
                return;
            }
            other => log::warn!("argumento desconocido: {other}"),
        }
    }

    let connect_addr = match connect {
        Some(raw) => match raw.parse::<std::net::SocketAddr>() {
            Ok(addr) => {
                log::info!("conectando a {addr} al arrancar");
                Some(addr)
            }
            Err(err) => {
                eprintln!("dirección inválida para --connect ({raw}): {err}");
                std::process::exit(2);
            }
        },
        None => None,
    };

    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            eprintln!("no se pudo crear el bucle de eventos: {err}");
            std::process::exit(1);
        }
    };

    if let Err(err) = sf_client::run(event_loop, connect_addr) {
        eprintln!("el bucle de eventos terminó con error: {err}");
        std::process::exit(1);
    }
}
