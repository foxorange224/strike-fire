//! Lógica del cliente de Strike Fire.
//!
//! El binario de escritorio (`main.rs`) y la biblioteca de Android comparten
//! este punto de entrada. El ciclo de vida de la ventana vive en `app`; aquí
//! solo se crea el bucle de eventos y se le pasa el estado inicial.

mod app;
mod chat;
mod discord;
mod gamepad;
mod input;
mod keyboard;
mod loading;
mod music;
mod net;
mod platform;
mod ragdoll;
mod render;
mod settings;
mod system;
mod touch;
mod ui;
mod view;
mod voice;

use std::net::SocketAddr;

use winit::event_loop::{ControlFlow, EventLoop};

/// Ejecuta el cliente hasta que se cierre la ventana o la actividad.
///
/// En Android la inicialización de rutas y assets debe hacerse antes de
/// llamar a esta función; `App::new` ya escanea `mods/` y carga ajustes desde
/// el directorio de trabajo.
pub fn run(
    event_loop: EventLoop<()>,
    connect: Option<SocketAddr>,
) -> Result<(), winit::error::EventLoopError> {
    // En Android no hay compositor que entregue redraws de forma fiable;
    // `Poll` mantiene el juego a 60 Hz aunque la actividad no reciba eventos.
    #[cfg(target_os = "android")]
    event_loop.set_control_flow(ControlFlow::Poll);
    #[cfg(not(target_os = "android"))]
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = app::App::new();
    if let Some(addr) = connect {
        app.connect_to(addr);
    }
    event_loop.run_app(&mut app)
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("sf-client"),
    );

    if let Err(err) = platform::android::init(&app) {
        log::error!("no se pudo preparar el almacenamiento interno: {err}");
        return;
    }
    // Se guarda una copia para que el resto de la app (permisos, almacenamiento
    // compartido, modo inmersivo) pueda hacer llamadas JNI con la actividad.
    platform::android::set_app(app.clone());

    let event_loop = match EventLoop::builder().with_android_app(app).build() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            log::error!("no se pudo crear el bucle de eventos: {err}");
            return;
        }
    };

    if let Err(err) = run(event_loop, None) {
        log::error!("el bucle de eventos terminó con error: {err}");
    }
}
