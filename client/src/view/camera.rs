//! Cámara del jugador.
//!
//! Es puramente de vista: no simula nada. `app.rs` decide si está en los ojos
//! del jugador (primera persona) o detrás de él (tercera persona, F5), y le
//! añade el *bobbing*. La mano en primera persona se ancla a esta cámara
//! (`view_matrix`).

use glam::camera::rh::{proj::opengl, view};
use glam::{Mat4, Vec3};
use sf_common::math::{clamp_pitch, look_dir, wrap_yaw};

#[derive(Clone, Copy)]
pub struct Camera {
    /// Posición de los ojos, en bloques.
    pub position: Vec3,
    /// Grados; 0 mira hacia -Z, positivo gira a la izquierda.
    pub yaw: f32,
    /// Grados; positivo mira hacia arriba.
    pub pitch: f32,
    /// Grados de alabeo alrededor de la dirección de vista. Solo se usa en la
    /// animación de muerte: el horizonte se ladea sin cambiar hacia dónde se
    /// mira.
    pub roll: f32,
    pub fov_y_deg: f32,
    pub near: f32,
    pub far: f32,
}

impl Camera {
    pub fn new(position: Vec3, yaw: f32, pitch: f32) -> Self {
        Self {
            position,
            yaw: wrap_yaw(yaw),
            pitch: clamp_pitch(pitch),
            roll: 0.0,
            fov_y_deg: 75.0,
            near: 0.05,
            far: 400.0,
        }
    }

    pub fn forward(&self) -> Vec3 {
        look_dir(self.yaw, self.pitch)
    }

    /// Aplica un desplazamiento del ratón en píxeles.
    pub fn look_delta(&mut self, dx: f32, dy: f32, sensitivity: f32) {
        // Mover el ratón a la derecha (dx > 0) gira a la derecha, y `yaw`
        // crece hacia la izquierda: de ahí el signo negativo.
        self.yaw = wrap_yaw(self.yaw - dx * sensitivity);
        self.pitch = clamp_pitch(self.pitch - dy * sensitivity);
    }

    /// Matriz de vista (mundo → cámara).
    ///
    /// `roll` ladea el horizonte girando el vector "arriba" alrededor de la
    /// dirección de vista. La cámara sigue mirando al mismo punto; solo cambia
    /// la orientación de la pantalla.
    pub fn view_matrix(&self) -> Mat4 {
        let forward = self.forward();
        // Al mirar exactamente arriba o abajo, `Vec3::Y` es paralelo a la
        // dirección y el producto vectorial de `look_to_mat4` degenera. Se usa
        // la dirección horizontal del yaw como referencia de giro: la cámara
        // sigue siendo estable y sin NaN en la vertical.
        //
        // El signo debe ser el del límite: +horizontal al mirar abajo y
        // -horizontal al mirar arriba. Usar siempre +horizontal invertía la
        // pantalla 180° justo al llegar a +90° (la cabeza parecía torcerse
        // hacia abajo).
        let horizontal = Vec3::new(
            -self.yaw.to_radians().sin(),
            0.0,
            -self.yaw.to_radians().cos(),
        );
        let mut up = if forward.cross(Vec3::Y).length_squared() < 1e-8 {
            -forward.y.signum() * horizontal
        } else {
            Vec3::Y
        };
        if self.roll.abs() > 1e-4 {
            up = glam::Quat::from_axis_angle(forward, self.roll.to_radians()) * up;
        }
        view::look_to_mat4(self.position, forward, up)
    }

    /// Matriz `proyección * vista`, con clip space de OpenGL (z en [-1, 1]).
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        // glam 0.34 movió estos helpers a `camera::rh`; `opengl::perspective`
        // produce exactamente el clip space de GL (z en [-1, 1]).
        let view_matrix = self.view_matrix();
        let projection = opengl::perspective(
            self.fov_y_deg.to_radians(),
            aspect.max(0.01),
            self.near,
            self.far,
        );
        projection * view_matrix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec4;

    /// Comprueba de paso la convención de `look_dir`, la proyección y el clip
    /// space de OpenGL: un punto centrado delante de la cámara debe caer en el
    /// centro de la pantalla y dentro del rango de profundidad.
    #[test]
    fn un_punto_frente_a_la_camara_cae_en_el_centro() {
        let camera = Camera::new(Vec3::new(0.0, 1.62, 0.0), 0.0, 0.0);
        let vp = camera.view_projection(16.0 / 9.0);
        let clip = vp * Vec4::new(0.0, 1.62, -10.0, 1.0);
        let ndc = clip.truncate() / clip.w;

        assert!(ndc.x.abs() < 1e-3, "x: {}", ndc.x);
        assert!(ndc.y.abs() < 1e-3, "y: {}", ndc.y);
        assert!((-1.0..1.0).contains(&ndc.z), "z: {}", ndc.z);
    }

    #[test]
    fn la_derecha_de_la_camara_cae_a_la_derecha_de_la_pantalla() {
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let vp = camera.view_projection(16.0 / 9.0);
        let clip = vp * Vec4::new(2.0, 0.0, -10.0, 1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(ndc.x > 0.0, "x: {}", ndc.x);
    }

    /// Mirar exactamente arriba o abajo no debe producir NaN ni una base de
    /// cámara degenerada. La referencia de giro pasa a ser el yaw horizontal.
    #[test]
    fn la_vertical_exacta_no_degenera_la_camara() {
        for pitch in [90.0, -90.0] {
            let camera = Camera::new(Vec3::new(1.0, 2.0, 3.0), 35.0, pitch);
            let vp = camera.view_projection(16.0 / 9.0);
            assert!(
                vp.to_cols_array().iter().all(|v| v.is_finite()),
                "pitch {pitch}: matriz no finita"
            );
            let point = camera.position + camera.forward() * 10.0;
            let clip = vp * point.extend(1.0);
            assert!(clip.w > 0.0, "pitch {pitch}: punto delante con w<=0");
        }
    }

    /// El "arriba" de la pantalla debe ser continuo al llegar al límite
    /// vertical. Si en +90° se elige el signo contrario, el mundo se gira
    /// 180° de golpe y la cabeza parece torcerse hacia abajo.
    #[test]
    fn la_pantalla_no_se_invierte_en_los_limites_verticales() {
        for yaw in [0.0, 35.0, 90.0, -120.0] {
            for (near, exact) in [(89.9, 90.0), (-89.9, -90.0)] {
                let up_near = Camera::new(Vec3::ZERO, yaw, near)
                    .view_matrix()
                    .inverse()
                    .y_axis
                    .truncate();
                let up_exact = Camera::new(Vec3::ZERO, yaw, exact)
                    .view_matrix()
                    .inverse()
                    .y_axis
                    .truncate();
                assert!(
                    up_near.dot(up_exact) > 0.9,
                    "yaw {yaw}, pitch {near}→{exact}: arriba {up_near:?} → {up_exact:?}"
                );
            }
        }
    }

    /// El alabeo de la muerte no debe cambiar hacia dónde se mira, solo cómo
    /// se orienta la pantalla; la matriz sigue siendo finita y usable.
    #[test]
    fn el_alabeo_conserva_la_direccion_de_mirada() {
        let mut camera = Camera::new(Vec3::new(1.0, 1.62, 2.0), -35.0, 12.0);
        let before = camera.forward();
        camera.roll = 72.0;
        assert!((camera.forward() - before).length() < 1e-6);
        let vp = camera.view_projection(16.0 / 9.0);
        assert!(vp.to_cols_array().iter().all(|v| v.is_finite()));
    }
}
