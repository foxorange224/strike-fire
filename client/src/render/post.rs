//! Postprocesado de pantalla completa sin framebuffer.
//!
//! Un solo triángulo cubre la pantalla y el shader mezcla un tinte cálido muy
//! suave en el centro con una viñeta radial oscura hacia los bordes. Al usar
//! interpolación del shader en vez de bandas de quads, no aparecen anillos
//! concéntricos. Compatible con OpenGL 2.1 / GLSL 120.

use glow::HasContext;

use super::gl::Shader;

const VERTEX_SHADER: &str = r#"
#version 120
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
#version 120
varying vec2 v_uv;
void main() {
    vec2 p = (v_uv - 0.5) * 2.0;
    float d = length(p);
    float vignette = smoothstep(0.70, 1.35, d);
    vec3 tint = vec3(1.0, 0.96, 0.88);
    float alpha = mix(0.03, 0.34, vignette);
    gl_FragColor = vec4(mix(tint, vec3(0.0), vignette), alpha);
}
"#;

// Viñeta roja de vida baja. El degradado radial evita los cuatro rectángulos
// duros que se veían antes; las esquinas quedan algo más rojas porque la
// distancia es mayor, lo que refuerza la sensación de peligro sin cortes.
const HEALTH_FRAGMENT_SHADER: &str = r#"
#version 120
varying vec2 v_uv;
uniform float u_intensity;
void main() {
    vec2 p = (v_uv - 0.5) * 2.0;
    float d = length(p);
    float edge = smoothstep(0.30, 1.05, d);
    float alpha = edge * clamp(u_intensity, 0.0, 1.0) * mix(0.50, 0.75, edge);
    gl_FragColor = vec4(0.84, 0.02, 0.03, alpha);
}
"#;

// Viñeta de muerte: se cierra desde los bordes hacia el centro con un tono
// rojo muy oscuro. El centro conserva algo de visión para que la caída se
// siga leyendo; los bordes llegan a negro.
const DEATH_FRAGMENT_SHADER: &str = r#"
#version 120
varying vec2 v_uv;
uniform float u_intensity;
void main() {
    vec2 p = (v_uv - 0.5) * 2.0;
    float d = length(p);
    float edge = smoothstep(0.20, 1.06, d);
    float alpha = mix(0.42, 1.0, edge) * clamp(u_intensity, 0.0, 1.0);
    vec3 color = mix(vec3(0.26, 0.01, 0.02), vec3(0.01, 0.0, 0.0), edge);
    gl_FragColor = vec4(color, alpha);
}
"#;

pub struct PostProcess {
    shader: Shader,
    health_shader: Shader,
    u_health_intensity: glow::UniformLocation,
    death_shader: Shader,
    u_death_intensity: glow::UniformLocation,
    vbo: glow::Buffer,
}

impl PostProcess {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let shader = Shader::new(gl, VERTEX_SHADER, FRAGMENT_SHADER, &["a_pos"])?;
        let health_shader = Shader::new(gl, VERTEX_SHADER, HEALTH_FRAGMENT_SHADER, &["a_pos"])?;
        let u_health_intensity = health_shader.uniform(gl, "u_intensity")?;
        let death_shader = Shader::new(gl, VERTEX_SHADER, DEATH_FRAGMENT_SHADER, &["a_pos"])?;
        let u_death_intensity = death_shader.uniform(gl, "u_intensity")?;
        let vbo = unsafe { gl.create_buffer()? };
        // Triángulo que cubre el clip space completo (-1..1).
        let vertices: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&vertices),
                glow::STATIC_DRAW,
            );
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
        Ok(Self {
            shader,
            health_shader,
            u_health_intensity,
            death_shader,
            u_death_intensity,
            vbo,
        })
    }

    /// Se dibuja sobre la escena 3D y antes del HUD, para no oscurecer la
    /// interfaz. No escribe profundidad.
    pub fn draw(&self, gl: &glow::Context) {
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.shader.bind(gl);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.disable_vertex_attrib_array(0);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    /// Viñeta radial roja para vida baja. `intensity` va de 0 (sin efecto) a 1
    /// (rojo máximo). Se dibuja después del HUD para teñir también la interfaz,
    /// igual que antes, pero con un degradado suave en vez de tiras cuadradas.
    pub fn draw_health_vignette(&self, gl: &glow::Context, intensity: f32) {
        let intensity = intensity.clamp(0.0, 1.0);
        if intensity <= 0.001 {
            return;
        }
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.health_shader.bind(gl);
            gl.uniform_1_f32(Some(&self.u_health_intensity), intensity);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.disable_vertex_attrib_array(0);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.disable(glow::BLEND);
        }
    }

    /// Viñeta de muerte. `intensity` sigue el colapso (0..1): a 1 la pantalla
    /// queda casi negra en los bordes y muy oscura en el centro.
    pub fn draw_death_vignette(&self, gl: &glow::Context, intensity: f32) {
        let intensity = intensity.clamp(0.0, 1.0);
        if intensity <= 0.001 {
            return;
        }
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.death_shader.bind(gl);
            gl.uniform_1_f32(Some(&self.u_death_intensity), intensity);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.disable_vertex_attrib_array(0);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.disable(glow::BLEND);
        }
    }
}
