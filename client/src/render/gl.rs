//! Envoltorios mínimos sobre OpenGL.
//!
//! Se usa deliberadamente **solo GL 2.1 / GLSL 120**: sin VAOs, sin
//! `layout(location=)`, sin `glGenVertexArrays`. Es el subconjunto que se
//! traduce 1:1 a GLES 2.0 para el port a Android de la Fase 4.

use glow::HasContext;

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
        unsafe {
            let vertex = compile(gl, glow::VERTEX_SHADER, vertex_src)?;
            let fragment = compile(gl, glow::FRAGMENT_SHADER, fragment_src)?;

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

unsafe fn compile(gl: &glow::Context, kind: u32, source: &str) -> Result<glow::Shader, String> {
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
