//! Comprobación de los requisitos gráficos mínimos.
//!
//! En escritorio el renderer usa GLSL 1.20 (`#version 120`), así que el mínimo
//! real es OpenGL 2.1 / GLSL 1.20. En Android usa GLSL ES 1.00 y el mínimo es
//! GLES 2.0. No basta con que el driver acepte crear el contexto: algunos
//! drivers antiguos o emulados anuncian una versión y luego fallan al compilar
//! shaders. Por eso se compila un shader de prueba antes de inicializar el
//! renderer de verdad.

use glow::HasContext;

/// Versión mínima de OpenGL de escritorio para el renderer actual.
pub const MIN_OPENGL: (u32, u32) = (2, 1);
/// Versión mínima de GLSL de escritorio (`#version 120`).
pub const MIN_GLSL: (u32, u32) = (1, 20);
/// Versión mínima de OpenGL ES.
pub const MIN_GLES: (u32, u32) = (2, 0);
/// Versión mínima de GLSL ES (`#version 100`).
pub const MIN_GLSL_ES: (u32, u32) = (1, 0);

const TEST_VERTEX: &str =
    "#version 120\nattribute vec2 a_pos;\nvoid main(){gl_Position=vec4(a_pos,0.0,1.0);}\n";
const TEST_FRAGMENT: &str = "#version 120\nvoid main(){gl_FragColor=vec4(1.0);}\n";
const TEST_VERTEX_ES: &str =
    "#version 100\nattribute vec2 a_pos;\nvoid main(){gl_Position=vec4(a_pos,0.0,1.0);}\n";
const TEST_FRAGMENT_ES: &str =
    "#version 100\nprecision mediump float;\nvoid main(){gl_FragColor=vec4(1.0);}\n";

#[derive(Debug, Clone)]
pub struct GlInfo {
    pub version: String,
    pub glsl: String,
    pub renderer: String,
    pub vendor: String,
    /// `true` para un contexto OpenGL ES (Android).
    pub gles: bool,
}

impl GlInfo {
    /// `true` si el renderer parece software (Mesa llvmpipe/softpipe/swrast,
    /// GDI de Windows, etc.). Solo se usa para los logs.
    pub fn software_hint(&self) -> bool {
        let text = format!("{} {}", self.renderer, self.version).to_ascii_lowercase();
        ["llvmpipe", "softpipe", "swrast", "software", "gdi generic"]
            .iter()
            .any(|needle| text.contains(needle))
    }
}

/// `true` si la cadena de versión pertenece a OpenGL ES.
pub fn is_gles_version(raw: &str) -> bool {
    raw.trim_start()
        .to_ascii_lowercase()
        .starts_with("opengl es")
}

/// Extrae `mayor.menor` sin distinguir OpenGL de OpenGL ES. Para GLES,
/// `"OpenGL ES 3.2"` produce `(3, 2)` y `"OpenGL ES GLSL ES 1.00"` produce
/// `(1, 0)`.
pub fn parse_any_version(raw: &str) -> Option<(u32, u32)> {
    let text = raw.trim();
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let mut parts = rest[..end].split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor))
}

pub fn at_least(version: (u32, u32), required: (u32, u32)) -> bool {
    version.0 > required.0 || (version.0 == required.0 && version.1 >= required.1)
}

/// Comprueba versión de OpenGL/GLES, versión de GLSL y compilación real de un
/// shader de prueba. Devuelve la información del driver si todo va bien.
///
/// Se lee `GL_VERSION` antes que `GLSL` a propósito: en un contexto OpenGL 1.x
/// la consulta de versión GLSL devuelve `NULL` y `glow` entra en pánico. Con
/// esta comprobación, un driver demasiado antiguo se rechaza sin tocar
/// funciones de shaders que no existen.
pub fn check(gl: &glow::Context) -> Result<GlInfo, String> {
    let version = unsafe { gl.get_parameter_string(glow::VERSION) };
    let gles = is_gles_version(&version);

    let parsed = parse_any_version(&version).ok_or_else(|| {
        if gles {
            format!(
                "OpenGL ES no compatible (se requiere {}.{}): {version}",
                MIN_GLES.0, MIN_GLES.1
            )
        } else {
            format!(
                "OpenGL no compatible (se requiere {}.{} de escritorio): {version}",
                MIN_OPENGL.0, MIN_OPENGL.1
            )
        }
    })?;
    let (min_api, api_label) = if gles {
        (MIN_GLES, "OpenGL ES")
    } else {
        (MIN_OPENGL, "OpenGL")
    };
    if !at_least(parsed, min_api) {
        return Err(format!(
            "{api_label} {}.{} insuficiente; se requiere {}.{}",
            parsed.0, parsed.1, min_api.0, min_api.1
        ));
    }

    let info = unsafe {
        GlInfo {
            version,
            glsl: gl.get_parameter_string(glow::SHADING_LANGUAGE_VERSION),
            renderer: gl.get_parameter_string(glow::RENDERER),
            vendor: gl.get_parameter_string(glow::VENDOR),
            gles,
        }
    };
    let (min_glsl, glsl_label) = if gles {
        (MIN_GLSL_ES, "GLSL ES")
    } else {
        (MIN_GLSL, "GLSL")
    };
    let glsl = parse_any_version(&info.glsl).ok_or_else(|| {
        format!(
            "{glsl_label} no compatible (se requiere {}.{}): {}",
            min_glsl.0, min_glsl.1, info.glsl
        )
    })?;
    if !at_least(glsl, min_glsl) {
        return Err(format!(
            "{glsl_label} {}.{} insuficiente; se requiere {}.{}",
            glsl.0, glsl.1, min_glsl.0, min_glsl.1
        ));
    }

    if gles {
        compile_test_shader(gl, glow::VERTEX_SHADER, TEST_VERTEX_ES, "vértice ES")?;
        compile_test_shader(gl, glow::FRAGMENT_SHADER, TEST_FRAGMENT_ES, "fragmento ES")?;
    } else {
        compile_test_shader(gl, glow::VERTEX_SHADER, TEST_VERTEX, "vértice")?;
        compile_test_shader(gl, glow::FRAGMENT_SHADER, TEST_FRAGMENT, "fragmento")?;
    }
    Ok(info)
}

fn compile_test_shader(
    gl: &glow::Context,
    kind: u32,
    source: &str,
    label: &str,
) -> Result<(), String> {
    unsafe {
        let shader = gl
            .create_shader(kind)
            .map_err(|err| format!("no se pudo crear el shader de prueba ({label}): {err}"))?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        let ok = gl.get_shader_compile_status(shader);
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        if ok {
            Ok(())
        } else if log.trim().is_empty() {
            Err(format!("el shader de prueba ({label}) no compiló"))
        } else {
            Err(format!("el shader de prueba ({label}) no compiló: {log}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpreta_versiones_de_escritorio() {
        assert_eq!(parse_any_version("4.6.0 NVIDIA 560.94"), Some((4, 6)));
        assert_eq!(parse_any_version("2.1 Mesa 24.1.2"), Some((2, 1)));
        assert_eq!(parse_any_version("1.20"), Some((1, 20)));
        assert_eq!(parse_any_version("OpenGL 3.3"), Some((3, 3)));
        assert_eq!(
            parse_any_version("  1.20 NVIDIA via Cg compiler"),
            Some((1, 20))
        );
    }

    #[test]
    fn rechaza_cadenas_sin_version() {
        assert_eq!(parse_any_version("sin versión"), None);
        assert!(!is_gles_version("4.6.0 NVIDIA"));
    }

    #[test]
    fn interpreta_versiones_de_opengl_es() {
        assert!(is_gles_version("OpenGL ES 3.2 Mesa"));
        assert!(is_gles_version("OpenGL ES-CM 1.1"));
        assert!(!is_gles_version("4.6.0 NVIDIA"));
        assert_eq!(parse_any_version("OpenGL ES 3.2 Mesa"), Some((3, 2)));
        assert_eq!(parse_any_version("OpenGL ES-CM 1.1"), Some((1, 1)));
        assert_eq!(parse_any_version("OpenGL ES GLSL ES 1.00"), Some((1, 0)));
    }

    #[test]
    fn compara_versiones_por_componentes() {
        assert!(at_least((2, 1), (2, 1)));
        assert!(at_least((2, 2), (2, 1)));
        assert!(at_least((4, 6), (2, 1)));
        assert!(at_least((1, 20), (1, 20)));
        assert!(!at_least((2, 0), (2, 1)));
        assert!(!at_least((1, 10), (1, 20)));
        assert!(!at_least((1, 2), (1, 20)));
    }

    #[test]
    fn detecta_renderer_software() {
        let mut info = GlInfo {
            version: "4.5".into(),
            glsl: "4.50".into(),
            renderer: "llvmpipe (LLVM 18.1)".into(),
            vendor: "Mesa".into(),
            gles: false,
        };
        assert!(info.software_hint());
        info.renderer = "NVIDIA GeForce".into();
        assert!(!info.software_hint());
    }
}
