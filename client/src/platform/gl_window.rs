//! Ventana + contexto OpenGL.
//!
//! Es la **única** parte del cliente que conoce `winit` y `glutin`. Todo lo
//! demás recibe `&glow::Context`, de forma que portar a Android (Fase 4) o a
//! otro sistema de ventanas es sustituir este archivo.

use std::ffi::CString;
use std::num::NonZeroU32;
use std::sync::Arc;

use glutin::config::{Config, ConfigTemplateBuilder, GlConfig};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext, Version,
};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow as GlWindowExt};
use glow::HasContext;
use winit::dpi::LogicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::HasWindowHandle;
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowAttributes};

/// Puntúa las configuraciones que ofrece el driver: queremos depth de 24 bits
/// y **cero multisampling** (el MSAA emborrona el pixel-art).
fn config_score(config: &Config) -> (bool, i32) {
    (config.depth_size() >= 24, -(config.num_samples() as i32))
}

pub struct GlWindow {
    pub window: Arc<Window>,
    pub gl: glow::Context,
    pub context: PossiblyCurrentContext,
    pub surface: Surface<WindowSurface>,
}

impl GlWindow {
    pub fn new(
        event_loop: &ActiveEventLoop,
        title: &str,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let attributes: WindowAttributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(640u32, 360u32));

        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(0)
            .with_depth_size(24)
            .with_stencil_size(0)
            .with_transparency(false);

        let (window, gl_config) = DisplayBuilder::new()
            .with_window_attributes(Some(attributes))
            .build(event_loop, template, |configs| {
                configs
                    .reduce(|best, candidate| {
                        if config_score(&candidate) > config_score(&best) {
                            candidate
                        } else {
                            best
                        }
                    })
                    .expect("el driver no ofreció ninguna configuración OpenGL")
            })
            .map_err(|err| format!("no se pudo crear la ventana / plataforma GL: {err}"))?;

        let window = Arc::new(
            window.ok_or_else(|| "la plataforma GL no devolvió una ventana".to_string())?,
        );

        let raw_window_handle = window.window_handle().ok().map(|handle| handle.as_raw());
        let display = gl_config.display();

        // Pedimos un contexto compatible GL 2.1 (el mismo subconjunto que GLES
        // 2.0). Si el driver solo ofrece core profiles, caemos al default.
        let requested = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(Some(Version::new(2, 1))))
            .build(raw_window_handle);
        let fallback = ContextAttributesBuilder::new().build(raw_window_handle);

        let not_current = unsafe {
            display
                .create_context(&gl_config, &requested)
                .or_else(|_| display.create_context(&gl_config, &fallback))
        }
        .map_err(|err| format!("no se pudo crear el contexto OpenGL: {err}"))?;

        let surface_attributes = window
            .build_surface_attributes(Default::default())
            .map_err(|err| format!("no se pudo describir la superficie: {err}"))?;
        let surface = unsafe { display.create_window_surface(&gl_config, &surface_attributes) }
            .map_err(|err| format!("no se pudo crear la superficie: {err}"))?;

        let context = not_current
            .make_current(&surface)
            .map_err(|err| format!("no se pudo activar el contexto: {err}"))?;

        if let Err(err) = surface.set_swap_interval(
            &context,
            SwapInterval::Wait(NonZeroU32::new(1).expect("1 != 0")),
        ) {
            log::warn!("vsync no disponible, se renderiza sin límite: {err}");
        }

        // `glow` carga las funciones GL del driver a través de glutin.
        let gl = unsafe {
            glow::Context::from_loader_function(|symbol| {
                let name = CString::new(symbol).unwrap_or_default();
                display.get_proc_address(&name)
            })
        };

        window.set_visible(true);

        Ok(Self {
            window,
            gl,
            context,
            surface,
        })
    }

    /// Ajusta la superficie al nuevo tamaño de la ventana.
    pub fn resize(&self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let w = std::num::NonZeroU32::new(width).unwrap();
        let h = std::num::NonZeroU32::new(height).unwrap();
        self.surface.resize(&self.context, w, h);
    }

    pub fn swap_buffers(&self) -> Result<(), String> {
        self.surface
            .swap_buffers(&self.context)
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    /// Captura el ratón (movimiento relativo). Devuelve `false` si la
    /// plataforma lo impide (algunos compositores Wayland).
    pub fn grab_cursor(&self) -> bool {
        let grabbed = self
            .window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined))
            .is_ok();
        self.window.set_cursor_visible(false);
        grabbed
    }

    pub fn release_cursor(&self) {
        let _ = self.window.set_cursor_grab(CursorGrabMode::None);
        self.window.set_cursor_visible(true);
    }

    /// Alterna pantalla completa sin bordes (F11). Devuelve el modo nuevo.
    pub fn toggle_fullscreen(&self) -> Result<bool, String> {
        if self.window.fullscreen().is_some() {
            self.window.set_fullscreen(None);
            Ok(false)
        } else {
            let monitor = self
                .window
                .current_monitor()
                .ok_or_else(|| "no hay un monitor actual".to_string())?;
            self.window
                .set_fullscreen(Some(Fullscreen::Borderless(Some(monitor))));
            Ok(true)
        }
    }

    pub fn gl_version(&self) -> String {
        unsafe {
            let version = self.gl.get_parameter_string(glow::VERSION);
            let renderer = self.gl.get_parameter_string(glow::RENDERER);
            format!("{version} — {renderer}")
        }
    }
}
