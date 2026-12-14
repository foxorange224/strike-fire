//! Envoltorios mínimos sobre OpenGL.
//!
//! Se usa deliberadamente **solo GL 2.1 / GLSL 120** en escritorio y
//! **GLES 2.0 / GLSL ES 1.00** en Android: sin VAOs, sin
//! `layout(location=)`, sin `glGenVertexArrays`. Las fuentes de los shaders no
//! llevan cabecera; [`Shader::new`] la añade según el contexto.

use glow::HasContext;

/// `true` si el contexto es OpenGL ES. En Android siempre lo es; en escritorio
/// sirve para diagnosticar drivers EGL que exponen GLES por accidente.
pub fn is_gles(gl: &glow::Context) -> bool {
    let version = unsafe { gl.get_parameter_string(glow::VERSION) };
    version
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("opengl es")
}

/// Cabecera que se antepone a cada shader. En GLSL ES 1.00 el shader de
/// fragmento debe declarar la precisión de `float`; el de vértice tiene
/// `highp` por defecto y no hace falta repetirla.
fn prefix(gles: bool, kind: u32) -> &'static str {
    if gles {
        if kind == glow::FRAGMENT_SHADER {
            "#version 100\nprecision mediump float;\n"
        } else {
            "#version 100\n"
        }
    } else {
        "#version 120\n"
    }
}

fn prepare_source(gles: bool, kind: u32, source: &str) -> String {
    let mut prepared = String::with_capacity(source.len() + 48);
    prepared.push_str(prefix(gles, kind));
    prepared.push_str(source.trim_start_matches(['\r', '\n']));
    prepared
}

/// Programa de shader con atributos vinculados por índice fijo.
pub struct Shader {
    program: glow::Program,
}

impl Shader {
    /// Compila y enlaza. `attributes[i]` queda ligado al índice `i`
    /// (`bind_attrib_location`), así no hace falta `glGetAttribLocation`.
    pub fn new(
        gl: &glow::Context,
        vertex_src: &str,
        fragment_src: &str,
        attributes: &[&str],
    ) -> Result<Self, String> {
        let gles = is_gles(gl);
        let vertex = compile(
            gl,
            glow::VERTEX_SHADER,
            &prepare_source(gles, glow::VERTEX_SHADER, vertex_src),
        )?;
        let fragment = compile(
            gl,
            glow::FRAGMENT_SHADER,
            &prepare_source(gles, glow::FRAGMENT_SHADER, fragment_src),
        )?;
        unsafe {
            let program = gl.create_program()?;
            gl.attach_shader(program, vertex);
            gl.attach_shader(program, fragment);
            for (index, name) in attributes.iter().enumerate() {
                gl.bind_attrib_location(program, index as u32, name);
            }
            gl.link_program(program);

            let linked = gl.get_program_link_status(program);
            gl.detach_shader(program, vertex);
            gl.detach_shader(program, fragment);
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);

            if !linked {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(format!("no se pudo enlazar el programa: {log}"));
            }

            Ok(Self { program })
        }
    }

    pub fn bind(&self, gl: &glow::Context) {
        unsafe { gl.use_program(Some(self.program)) };
    }

    /// Libera el programa al reemplazar el modelo del jugador. El shader no
    /// implementa `Drop` porque necesita un contexto OpenGL vivo.
    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_program(self.program) };
    }

    /// Localización de un uniform. Se resuelve una vez al crear el programa
    /// (no por frame) y falla ruidosamente si el nombre no existe.
    pub fn uniform(&self, gl: &glow::Context, name: &str) -> Result<glow::UniformLocation, String> {
        unsafe {
            gl.get_uniform_location(self.program, name)
                .ok_or_else(|| format!("uniform no encontrado en el shader: {name}"))
        }
    }
}

fn compile(gl: &glow::Context, kind: u32, source: &str) -> Result<glow::Shader, String> {
    unsafe {
        let shader = gl.create_shader(kind)?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            let log = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(format!("error de compilación de shader: {log}"));
        }
        Ok(shader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_cabeceras_se_eligen_por_perfil_y_etapa() {
        assert_eq!(prefix(false, glow::VERTEX_SHADER), "#version 120\n");
        assert_eq!(prefix(false, glow::FRAGMENT_SHADER), "#version 120\n");
        assert_eq!(prefix(true, glow::VERTEX_SHADER), "#version 100\n");
        assert_eq!(
            prefix(true, glow::FRAGMENT_SHADER),
            "#version 100\nprecision mediump float;\n"
        );
    }

    #[test]
    fn la_fuente_no_conserva_saltos_iniciales() {
        let prepared = prepare_source(false, glow::FRAGMENT_SHADER, "\n\nvoid main() {}");
        assert_eq!(prepared, "#version 120\nvoid main() {}");
        let prepared = prepare_source(true, glow::FRAGMENT_SHADER, "\r\nvoid main() {}");
        assert_eq!(
            prepared,
            "#version 100\nprecision mediump float;\nvoid main() {}"
        );
    }
}
