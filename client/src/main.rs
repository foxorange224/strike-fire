//! `sf-client` — ventana, entrada, render y (más adelante) red.
//!
//! Fase 1, Pasos 0-1: ventana con contexto OpenGL 2.1, cielo sólido,
//! crosshair y contador de FPS con fuente bitmap propia.

mod app;
mod input;
mod platform;
mod render;
mod view;
mod net;
mod settings;
mod voice;

use std::env;

use winit::event_loop::{ControlFlow, EventLoop};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // `--connect` se parsea ya para fijar la interfaz de línea de comandos,
    // aunque el transporte llegue en el Paso 5.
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

    if let Some(addr) = &connect {
        log::info!("objetivo de red: {addr} (el transporte llega en el Paso 5)");
    }

    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            eprintln!("no se pudo crear el bucle de eventos: {err}");
            std::process::exit(1);
        }
    };
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = app::App::new();
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("el bucle de eventos terminó con error: {err}");
        std::process::exit(1);
    }
}
