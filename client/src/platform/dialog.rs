//! Diálogo gráfico nativo y relanzamiento en modo software.
//!
//! - Linux: GTK3 mediante `rfd` (etiquetas de botón personalizadas).
//! - Windows: `TaskDialogIndirect` de Common Controls v6. `MessageBoxW` no
//!   permite cambiar el texto de los botones.
//!
//! El fallback no recrea solo el contexto: relanza el proceso con las
//! variables que fuerzan el renderizador software antes de que se cargue
//! libGL/opengl32. Eso evita los problemas de un contexto ya inicializado.

use std::process::Command;

/// Marca que impide entrar en un bucle de relanzamientos si el modo software
/// tampoco cumple los requisitos.
pub const SOFTWARE_RENDER_ENV: &str = "SF_SOFTWARE_RENDER";
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub const SOFTWARE_BUTTON: &str = "Ejecutar por software";
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub const CLOSE_BUTTON: &str = "Cerrar";
pub const GRAPHICS_MESSAGE: &str = "No cumple con los requisitos minimos graficos de OpenGL para poder ejecutar este juego correctamente, si quiere de todas maneras ejecutarlo, lo podra hacer mediante software.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsChoice {
    // En Android no hay diálogo nativo, así que `show_graphics_failure` nunca
    // devuelve esta variante; se conserva para no duplicar el match de `app`.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Software,
    Close,
}

/// `true` si este proceso ya es el intento en modo software.
pub fn software_attempted() -> bool {
    std::env::var(SOFTWARE_RENDER_ENV).is_ok()
}

/// Muestra el diálogo nativo. `allow_software = false` deja solo «Cerrar»
/// para el segundo intento fallido.
pub fn show_graphics_failure(allow_software: bool) -> GraphicsChoice {
    // Sin servidor gráfico no hay diálogo posible; GTK se quedaría esperando
    // en su hilo. Es preferible registrar el motivo y cerrar.
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        log::error!("{GRAPHICS_MESSAGE}");
        return GraphicsChoice::Close;
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

        let buttons = if allow_software {
            MessageButtons::OkCancelCustom(SOFTWARE_BUTTON.to_string(), CLOSE_BUTTON.to_string())
        } else {
            MessageButtons::OkCustom(CLOSE_BUTTON.to_string())
        };
        let result = MessageDialog::new()
            .set_level(MessageLevel::Error)
            .set_title("Strike Fire")
            .set_description(GRAPHICS_MESSAGE)
            .set_buttons(buttons)
            .show();
        if allow_software
            && matches!(result, MessageDialogResult::Custom(ref text) if text.as_str() == SOFTWARE_BUTTON)
        {
            return GraphicsChoice::Software;
        }
        log::info!("diálogo gráfico: {result:?}");
        GraphicsChoice::Close
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = allow_software;
        log::error!("{GRAPHICS_MESSAGE}");
        GraphicsChoice::Close
    }
}

/// Relanza el cliente conservando argumentos y directorio de trabajo.
pub fn restart_with_software() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("no se pudo localizar el ejecutable: {err}"))?;
    let mut command = Command::new(&exe);
    command.args(std::env::args_os().skip(1));
    command.env(SOFTWARE_RENDER_ENV, "1");

    #[cfg(target_os = "linux")]
    {
        // libGL decide el driver al cargarse; hay que fijarlo antes del
        // relanzamiento, no después de crear el contexto. Se cubren GLX
        // (`LIBGL_ALWAYS_SOFTWARE`) y EGL (`MESA_LOADER_DRIVER_OVERRIDE`).
        command.env("LIBGL_ALWAYS_SOFTWARE", "1");
        command.env("GALLIUM_DRIVER", "llvmpipe");
        command.env("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe");
    }

    #[cfg(target_os = "windows")]
    {
        // glutin carga opengl32.dll dinámicamente y respeta esta variable.
        // El paquete incluye Mesa3D en `software/`, nunca en el repositorio.
        let dir = exe.parent().unwrap_or_else(|| std::path::Path::new("."));
        let software_dir = dir.join("software");
        let mesa = software_dir.join("opengl32.dll");
        if mesa.is_file() {
            command.env("GLUTIN_WGL_OPENGL_DLL", &mesa);
            // Mesa necesita que sus DLLs acompañantes (llvmpipe, etc.) se
            // encuentren. Windows busca dependencias en PATH; se antepone la
            // carpeta software/ sin tocar el resto del entorno.
            let mut paths = vec![software_dir];
            paths.extend(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            ));
            if let Ok(path) = std::env::join_paths(paths) {
                command.env("PATH", path);
            }
            // Fuerza el rasterizador software de Mesa, no la GPU del sistema.
            command.env("GALLIUM_DRIVER", "llvmpipe");
            command.env("MESA_LOADER_DRIVER_OVERRIDE", "llvmpipe");
        } else {
            log::warn!(
                "no se encontró Mesa software en {}; se intentará el OpenGL del sistema",
                mesa.display()
            );
        }
    }

    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("no se pudo relanzar el cliente: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_texto_del_dialogo_es_el_pedido() {
        assert_eq!(
            GRAPHICS_MESSAGE,
            "No cumple con los requisitos minimos graficos de OpenGL para poder ejecutar este juego correctamente, si quiere de todas maneras ejecutarlo, lo podra hacer mediante software."
        );
        // Android no tiene diálogo nativo: esas etiquetas solo existen en
        // Linux y Windows, igual que el diálogo que las usa.
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            assert_eq!(SOFTWARE_BUTTON, "Ejecutar por software");
            assert_eq!(CLOSE_BUTTON, "Cerrar");
        }
    }
}
