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
use winit::dpi::LogicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::HasWindowHandle;
#[cfg(not(target_os = "android"))]
use winit::window::{CursorGrabMode, Fullscreen};
use winit::window::{Icon, Window, WindowAttributes};

/// Icono pixel-art de 16×16 escalado a 32×32. Se usa tanto en la ventana como,
/// en Windows, para generar el `.ico` del ejecutable.
const ICON_PATTERN: [&str; 16] = [
    "................",
    "......oo........",
    ".....oooo.......",
    "....oooooo......",
    "...oooooOo......",
    "...ooooOOo......",
    "..oooOOOOoo.....",
    "..ooOOOOOOo.....",
    ".oooOOOOOOoo....",
    ".ooOOOOOOOOo....",
    ".ooOOOOOOOOo....",
    "..oOOOOOOOOo....",
    "..ooOOOOOOoo....",
    "...oooooooo.....",
    "....oooooo......",
    "................",
];

fn icon_rgba(size: usize) -> Vec<u8> {
    let mut rgba = vec![0u8; size * size * 4];
    // Fondo azul oscuro con un borde sutil, para que el icono se lea en
    // cualquier barra de tareas.
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) * 4;
            let edge = x == 0 || y == 0 || x + 1 == size || y + 1 == size;
            let (r, g, b) = if edge { (18, 22, 34) } else { (28, 34, 52) };
            rgba[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    let cell = (size / 16).max(1);
    for (py, row) in ICON_PATTERN.iter().enumerate() {
        for (px, ch) in row.chars().enumerate() {
            let color = match ch {
                'o' => [235, 96, 24, 255],
                'O' => [255, 214, 64, 255],
                _ => continue,
            };
            for dy in 0..cell {
                for dx in 0..cell {
                    let x = px * cell + dx;
                    let y = py * cell + dy;
                    if x < size && y < size {
                        let i = (y * size + x) * 4;
                        rgba[i..i + 4].copy_from_slice(&color);
                    }
                }
            }
        }
    }
    rgba
}

fn window_icon() -> Option<Icon> {
    Icon::from_rgba(icon_rgba(32), 32, 32).ok()
}

/// Puntúa las configuraciones que ofrece el driver: queremos depth de 24 bits
/// y **cero multisampling** (el MSAA emborrona el pixel-art).
fn config_score(config: &Config) -> (bool, i32) {
    (config.depth_size() >= 24, -(config.num_samples() as i32))
}

/// Elige la configuración con profundidad de 24 bits y menos muestras.
/// `glutin-winit` entra en pánico si el iterador queda vacío.
fn pick_config(configs: Box<dyn Iterator<Item = Config> + '_>) -> Config {
    configs
        .reduce(|best, candidate| {
            if config_score(&candidate) > config_score(&best) {
                candidate
            } else {
                best
            }
        })
        .expect("el driver no ofreció ninguna configuración OpenGL")
}

pub struct GlWindow {
    /// La superficie debe soltarse antes que el contexto y que la ventana
    /// nativa. Rust destruye los campos en orden de declaración; en Android
    /// destruir la ventana con EGL todavía vivo puede tumbar el proceso.
    pub surface: Surface<WindowSurface>,
    pub context: PossiblyCurrentContext,
    pub gl: glow::Context,
    pub window: Arc<Window>,
}

impl GlWindow {
    pub fn new(
        event_loop: &ActiveEventLoop,
        title: &str,
        width: u32,
        height: u32,
        vsync: bool,
    ) -> Result<Self, String> {
        // El tamaño pedido es lógico, pero en pantallas pequeñas (o con
        // escala 125 %) una ventana de 1280×720 puede acabar siendo mayor que
        // el monitor y dejar el menú centrado fuera de la vista. Se recorta al
        // espacio lógico disponible dejando margen para decoraciones.
        let (mut target_w, mut target_h) = (width as f64, height as f64);
        if let Some(monitor) = event_loop.primary_monitor() {
            let scale = monitor.scale_factor().max(0.5);
            let size = monitor.size();
            let avail_w = (size.width as f64 / scale - 64.0).max(640.0);
            let avail_h = (size.height as f64 / scale - 120.0).max(360.0);
            target_w = target_w.min(avail_w);
            target_h = target_h.min(avail_h);
        }
        let attributes: WindowAttributes = Window::default_attributes()
            .with_title(title)
            .with_window_icon(window_icon())
            .with_visible(false)
            .with_inner_size(LogicalSize::new(
                target_w.round() as u32,
                target_h.round() as u32,
            ))
            .with_min_inner_size(LogicalSize::new(640u32, 360u32));

        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(0)
            .with_depth_size(24)
            .with_stencil_size(0)
            .with_transparency(false);

        // La API de `glutin-winit` exige devolver una `Config` del iterador y
        // entra en pánico si el driver no ofrece ninguna. Se captura ese caso
        // para convertirlo en un error normal y poder mostrar el diálogo
        // nativo en vez de abortar el proceso.
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || -> Result<(Window, Config), String> {
                // En Android la ventana nativa todavía no está disponible
                // cuando se buscan las configuraciones; se crea después con
                // `finalize_window`. En escritorio se mantiene la ruta que
                // necesita WGL para exponer OpenGL moderno.
                #[cfg(target_os = "android")]
                {
                    let (_, gl_config) = DisplayBuilder::new()
                        .build(event_loop, template, pick_config)
                        .map_err(|err| format!("no se pudo crear la plataforma GL: {err}"))?;
                    let window = glutin_winit::finalize_window(event_loop, attributes, &gl_config)
                        .map_err(|err| format!("no se pudo crear la ventana nativa: {err}"))?;
                    Ok((window, gl_config))
                }
                #[cfg(not(target_os = "android"))]
                {
                    let (window, gl_config) = DisplayBuilder::new()
                        .with_window_attributes(Some(attributes))
                        .build(event_loop, template, pick_config)
                        .map_err(|err| {
                            format!("no se pudo crear la ventana / plataforma GL: {err}")
                        })?;
                    let window = window
                        .ok_or_else(|| "la plataforma GL no devolvió una ventana".to_string())?;
                    Ok((window, gl_config))
                }
            },
        ));
        let (window, gl_config) = match built {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(err),
            Err(_) => {
                return Err(
                    "el driver no ofreció ninguna configuración OpenGL compatible".to_string(),
                );
            }
        };

        let window = Arc::new(window);

        let raw_window_handle = window.window_handle().ok().map(|handle| handle.as_raw());
        let display = gl_config.display();

        // En escritorio se pide GL 2.1 (el mismo subconjunto que GLES 2.0); en
        // Android, GLES 2.0 explícito. Si el driver solo ofrece core profiles
        // o una versión por defecto, se cae al contexto sin restricciones.
        let context_builder = ContextAttributesBuilder::new();
        #[cfg(target_os = "android")]
        let context_builder =
            context_builder.with_context_api(ContextApi::Gles(Some(Version::new(2, 0))));
        #[cfg(not(target_os = "android"))]
        let context_builder =
            context_builder.with_context_api(ContextApi::OpenGl(Some(Version::new(2, 1))));
        let requested = context_builder.build(raw_window_handle);
        let fallback = ContextAttributesBuilder::new().build(raw_window_handle);

        let not_current = unsafe {
            display
                .create_context(&gl_config, &requested)
                .or_else(|_| display.create_context(&gl_config, &fallback))
        }
        .map_err(|err| format!("no se pudo crear el contexto gráfico: {err}"))?;

        let surface_attributes = window
            .build_surface_attributes(Default::default())
            .map_err(|err| format!("no se pudo describir la superficie: {err}"))?;
        let surface = unsafe { display.create_window_surface(&gl_config, &surface_attributes) }
            .map_err(|err| format!("no se pudo crear la superficie: {err}"))?;

        let context = not_current
            .make_current(&surface)
            .map_err(|err| format!("no se pudo activar el contexto: {err}"))?;

        let interval = if vsync {
            SwapInterval::Wait(NonZeroU32::new(1).expect("1 != 0"))
        } else {
            SwapInterval::DontWait
        };
        if let Err(err) = surface.set_swap_interval(&context, interval) {
            log::warn!("vsync no disponible, se renderiza sin límite: {err}");
        }

        // `glow` carga las funciones GL del driver a través de glutin.
        let gl = unsafe {
            glow::Context::from_loader_function(|symbol| {
                let name = CString::new(symbol).unwrap_or_default();
                display.get_proc_address(&name)
            })
        };

        Ok(Self {
            window,
            gl,
            context,
            surface,
        })
    }

    /// Muestra la ventana. Se llama solo después de superar la comprobación
    /// de OpenGL y crear el renderer, para no enseñar una ventana negra que
    /// luego vaya a cerrarse.
    pub fn show_window(&self) {
        self.window.set_visible(true);
    }

    /// Activa o desactiva VSync en caliente. Si el driver no lo permite, se
    /// devuelve el error para que el ajuste se revierta y no se reintente.
    pub fn set_vsync(&self, enabled: bool) -> Result<(), String> {
        let interval = if enabled {
            SwapInterval::Wait(NonZeroU32::new(1).expect("1 != 0"))
        } else {
            SwapInterval::DontWait
        };
        self.surface
            .set_swap_interval(&self.context, interval)
            .map_err(|err| err.to_string())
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
    /// plataforma lo impide (algunos compositores Wayland) o si no hay ratón.
    pub fn grab_cursor(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            false
        }
        #[cfg(not(target_os = "android"))]
        {
            let grabbed = self
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined))
                .is_ok();
            self.window.set_cursor_visible(false);
            grabbed
        }
    }

    pub fn release_cursor(&self) {
        #[cfg(not(target_os = "android"))]
        {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.window.set_cursor_visible(true);
        }
    }

    /// Activa o desactiva la pantalla completa sin bordes. Android ya ocupa
    /// toda la actividad; el ajuste de escritorio no se aplica.
    pub fn set_fullscreen(&self, enabled: bool) -> Result<(), String> {
        #[cfg(target_os = "android")]
        {
            let _ = enabled;
        }
        #[cfg(not(target_os = "android"))]
        if enabled {
            if self.window.fullscreen().is_none() {
                let monitor = self
                    .window
                    .current_monitor()
                    .ok_or_else(|| "no hay un monitor actual".to_string())?;
                self.window
                    .set_fullscreen(Some(Fullscreen::Borderless(Some(monitor))));
            }
        } else {
            self.window.set_fullscreen(None);
        }
        Ok(())
    }

    /// Alterna pantalla completa sin bordes (F11). Devuelve el modo nuevo.
    pub fn toggle_fullscreen(&self) -> Result<bool, String> {
        let enabled = self.window.fullscreen().is_none();
        self.set_fullscreen(enabled)?;
        Ok(enabled)
    }
}
