//! Modelo articulado del jugador, piel 64×64 y mano en primera persona.
//!
//! El cuerpo se construye una sola vez como seis cajas (cabeza, torso, brazos y
//! piernas) en un único VBO, y cada parte se dibuja con su propia matriz de
//! modelo. Así las articulaciones son solo rotaciones alrededor de un pivote,
//! sin huesos ni formatos de malla.
//!
//! Las UV salen del formato de piel de Minecraft (64×64): cada cara de cada
//! caja muestrea su rectángulo del atlas. La escala del modelo es
//! `PLAYER_HEIGHT / 32`, es decir, un píxel del modelo = 1/16 de bloque, con la
//! altura total ajustada a la caja de colisión (1,8).
//!
//! Convención: el modelo mira hacia **-Z** (igual que `look_dir` con `yaw = 0`),
//! `+X` es su derecha y `+Y` arriba. Las coordenadas de las cajas están en
//! píxeles de modelo (0..32 de alto).

use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Quat, Vec3};
use glow::HasContext;
use sf_common::consts::PLAYER_HEIGHT;
use sf_common::lua::ModPose;

use super::gl::Shader;
use super::skin::{self, Skin};
use super::texture::{self, SKIN_SIZE, Texture};

/// Escala de un píxel de modelo a bloques: 32 píxeles = 1,8 bloques.
pub(crate) const MODEL_SCALE: f32 = PLAYER_HEIGHT / 32.0;

/// Sombreado por orientación de cara, igual que en el mundo: sin luces, pero
/// con volúmenes legibles.
const SHADE_TOP: f32 = 1.0;
const SHADE_BOTTOM: f32 = 0.48;
const SHADE_X: f32 = 0.80;
const SHADE_Z: f32 = 0.90;

// --- Mano en primera persona ----------------------------------------------
// Pose al estilo de Minecraft: el brazo entra desde la esquina inferior
// derecha, extendido hacia delante y hacia el centro, con el dorso de la mano
// hacia arriba. El hombro queda **fuera** de la pantalla para que no se vea la
// tapa del cubo, y no hay alabeo (giro sobre el eje del brazo): la caja de 4×4
// px se ve retorcida en cuanto se la hace rodar.

/// Pivote del brazo: base inferior (para que salga del borde inferior de la
/// pantalla y no flote al rotar).
const HAND_SHOULDER: Vec3 = Vec3::new(6.0, 12.0, 0.0);
/// Pose base en espacio de cámara (Minecraft viewmodel).
const HAND_BASE_POS: Vec3 = Vec3::new(0.711, -1.135, -0.82);
const HAND_PITCH: f32 = -37.7_f32.to_radians();
const HAND_YAW: f32 = 16.0_f32.to_radians();
const HAND_ROLL: f32 = -21.4_f32.to_radians();
/// Lo que se alarga el brazo del viewmodel hacia abajo, en píxeles de modelo.
/// La tapa inferior queda así fuera de cámara al golpear; el brazo del cuerpo
/// (tercera persona y ragdoll) conserva su longitud original.
const HAND_VIEWMODEL_EXTENSION: f32 = 8.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ModelVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 3],
}

const VERTEX_SHADER: &str = r#"
uniform mat4 u_vp;
uniform mat4 u_model;
attribute vec3 a_pos;
attribute vec2 a_uv;
attribute vec3 a_color;
varying vec2 v_uv;
varying vec3 v_color;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    gl_Position = u_vp * u_model * vec4(a_pos, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
uniform sampler2D u_tex;
varying vec2 v_uv;
varying vec3 v_color;
void main() {
    vec4 texel = texture2D(u_tex, v_uv);
    // Corte alfa: descarta píxeles transparentes (orejas, ojos, etc.)
    if (texel.a < 0.5) {
        discard;
    }
    gl_FragColor = vec4(texel.rgb * v_color, 1.0);
}
"#;

/// Posa de un frame para el modelo. La construye `app.rs` a partir del estado
/// del jugador y de la cámara; el render no simula nada.
#[derive(Debug, Clone, Copy)]
pub struct PlayerView {
    /// Posición de los pies, en bloques.
    pub feet: Vec3,
    /// Guiñada de la cámara: hacia donde mira la cabeza.
    pub yaw_deg: f32,
    /// Guiñada del cuerpo. Cuando se camina de lado se desvía hacia la
    /// dirección del movimiento (como en Minecraft) y la cabeza compensa.
    pub body_yaw_deg: f32,
    /// Cabeceo de la cámara: la cabeza acompaña (atenuado).
    pub pitch_deg: f32,
    /// Fase del ciclo de caminar, en radianes.
    pub walk_phase: f32,
    /// 0 quieto, 1 a velocidad de caminar, >1 esprintando.
    pub walk_amount: f32,
    /// Componente adelante (+) / atrás (-) del movimiento respecto a la mirada.
    pub move_forward: f32,
    /// Componente derecha (+) / izquierda (-) del movimiento respecto a la mirada.
    pub move_side: f32,
    /// 0 de pie, 1 totalmente agachado.
    pub crouch: f32,
    /// 0 quieto, 1 deslizándose: piernas al frente, torso atrás.
    pub slide: f32,
    /// En primera persona no se dibuja el cuerpo (solo la mano).
    pub first_person: bool,
    /// Velocidad vertical normalizada: 0 en el suelo, positiva al subir y
    /// negativa al caer. Se usa para tuckear brazos y piernas en el aire.
    pub air: f32,
    /// Progreso del golpe de melee (1 al empezar, 0 al terminar).
    pub melee: f32,
    /// Vida del jugador (para HUD).
    pub health: f32,
    /// Progreso del colapso al morir (0 vivo, 1 en el suelo). Solo es visual;
    /// la muerte y el respawn son autoritativos del servidor.
    pub death: f32,
    /// Pose de ragdoll ya resuelta, en espacio de mundo. Si está presente, el
    /// renderer ignora la pose rígida de muerte y dibuja cada parte con su
    /// matriz.
    pub ragdoll: Option<RagdollPose>,
    /// Pose adicional calculada por un addon Lua (`mod.lua`). Sus rotaciones
    /// se suman al rig normal y su parpadeo comprime los ojos.
    pub mod_pose: ModPose,
}

/// Matrices de las seis partes de un ragdoll, ya en espacio de mundo. El orden
/// coincide con `PARTS`: cabeza, torso, brazo derecho, brazo izquierdo, pierna
/// derecha, pierna izquierda.
#[derive(Debug, Clone, Copy)]
pub struct RagdollPose {
    pub parts: [Mat4; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Head,
    Body,
    RightArm,
    LeftArm,
    RightLeg,
    LeftLeg,
}

const PARTS: [Part; 6] = [
    Part::Head,
    Part::Body,
    Part::RightArm,
    Part::LeftArm,
    Part::RightLeg,
    Part::LeftLeg,
];

impl Part {
    pub(crate) fn index(self) -> usize {
        match self {
            Part::Head => 0,
            Part::Body => 1,
            Part::RightArm => 2,
            Part::LeftArm => 3,
            Part::RightLeg => 4,
            Part::LeftLeg => 5,
        }
    }
}

fn part_for_joint(joint: skin::atlas::RigJoint) -> Part {
    match joint {
        skin::atlas::RigJoint::Body => Part::Body,
        skin::atlas::RigJoint::Head => Part::Head,
        skin::atlas::RigJoint::RightArm => Part::RightArm,
        skin::atlas::RigJoint::LeftArm => Part::LeftArm,
        skin::atlas::RigJoint::RightLeg => Part::RightLeg,
        skin::atlas::RigJoint::LeftLeg => Part::LeftLeg,
    }
}

#[derive(Clone, Copy)]
struct PartRange {
    first: i32,
    count: i32,
}

/// Rectángulo del atlas de piel, en texeles desde la esquina superior izquierda
/// (como se pinta en un editor de skins).
#[derive(Clone, Copy)]
struct SkinRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl SkinRect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Esquina inferior izquierda y superior derecha en UV. Las filas del atlas
    /// se pintan de arriba abajo, mientras que OpenGL pone `v = 0` abajo, de ahí
    /// el giro vertical.
    fn uv(self) -> ([f32; 2], [f32; 2]) {
        let s = 1.0 / SKIN_SIZE as f32;
        let u0 = self.x * s;
        let u1 = (self.x + self.w) * s;
        let v0 = (SKIN_SIZE as f32 - self.y - self.h) * s;
        let v1 = (SKIN_SIZE as f32 - self.y) * s;
        ([u0, v0], [u1, v1])
    }
}

pub struct PlayerModel {
    shader: Shader,
    vbo: glow::Buffer,
    u_vp: glow::UniformLocation,
    u_model: glow::UniformLocation,
    texture: Texture,
    parts: [PartRange; 6],
    /// Brazo alargado exclusivo del viewmodel en primera persona.
    hand: PartRange,
    /// Modelo custom cargado desde un skin mod (None si se usa la piel por
    /// defecto). Cuando está presente, `texture` es el atlas del skin y el
    /// VBO contiene la geometría del .mimodel.
    custom: Option<skin::atlas::CustomModel>,
    // Estado de inercia de la mano al mover el raton.
    hand_sway: Vec3,
    hand_prev_yaw: f32,
    hand_prev_pitch: f32,
    // Agachado suavizado para la mano.
    hand_crouch_smooth: f32,
}

impl PlayerModel {
    pub fn new(gl: &glow::Context, skin: Option<Skin>) -> Result<Self, String> {
        let (texture, custom) = match skin {
            Some(skin) => {
                let Skin { model, atlas } = skin;
                let atlas_texture = Texture { id: atlas.id };
                let custom = match skin::atlas::CustomModel::new(gl, &model, &atlas) {
                    Ok(custom) => custom,
                    Err(e) => {
                        atlas_texture.delete(gl);
                        return Err(format!("no se pudo crear el modelo custom: {e}"));
                    }
                };
                (atlas_texture, Some(custom))
            }
            None => {
                let texture = Texture::new_nearest(
                    gl,
                    SKIN_SIZE as u32,
                    SKIN_SIZE as u32,
                    &texture::skin_texture(),
                )?;
                (texture, None)
            }
        };

        let shader = Shader::new(
            gl,
            VERTEX_SHADER,
            FRAGMENT_SHADER,
            &["a_pos", "a_uv", "a_color"],
        )?;
        let u_vp = shader.uniform(gl, "u_vp")?;
        let u_model = shader.uniform(gl, "u_model")?;
        let u_tex = shader.uniform(gl, "u_tex")?;

        // VBO y partes solo para el modo predeterminado (sin skin mod).
        let (vbo, parts, hand) = match &custom {
            Some(_) => {
                // El VBO del modelo custom ya se creó en CustomModel::new.
                // Usamos un VBO vacío como placeholder.
                let vbo = unsafe { gl.create_buffer()? };
                (
                    vbo,
                    [PartRange { first: 0, count: 0 }; 6],
                    PartRange { first: 0, count: 0 },
                )
            }
            None => {
                let mut vertices = Vec::with_capacity(6 * 6 * 6);
                let mut parts = [PartRange { first: 0, count: 0 }; 6];
                for part in PARTS {
                    let first = vertices.len() as i32;
                    let (min, max, rects) = part_spec(part);
                    push_box(&mut vertices, min, max, rects);
                    parts[part.index()] = PartRange {
                        first,
                        count: vertices.len() as i32 - first,
                    };
                }

                // El viewmodel necesita un brazo más largo que el del cuerpo para que
                // la tapa inferior no entre en el encuadre durante el golpe.
                let first = vertices.len() as i32;
                let (min, max, rects) = viewmodel_arm_spec();
                push_box(&mut vertices, min, max, rects);
                let hand = PartRange {
                    first,
                    count: vertices.len() as i32 - first,
                };

                let vbo = unsafe { gl.create_buffer()? };
                unsafe {
                    shader.bind(gl);
                    gl.uniform_1_i32(Some(&u_tex), 0);
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                    gl.buffer_data_u8_slice(
                        glow::ARRAY_BUFFER,
                        bytemuck::cast_slice(&vertices),
                        glow::STATIC_DRAW,
                    );
                    gl.bind_buffer(glow::ARRAY_BUFFER, None);
                }
                (vbo, parts, hand)
            }
        };

        Ok(Self {
            shader,
            vbo,
            u_vp,
            u_model,
            texture,
            parts,
            hand,
            custom,
            hand_sway: Vec3::ZERO,
            hand_prev_yaw: 0.0,
            hand_prev_pitch: 0.0,
            hand_crouch_smooth: 0.0,
        })
    }

    /// Reemplaza la piel en caliente. Primero construye el modelo nuevo; si
    /// falla, el actual queda intacto. Solo entonces libera los recursos GL
    /// antiguos, para no dejar shaders, VBOs ni texturas huérfanos.
    pub fn replace(&mut self, gl: &glow::Context, skin: Option<Skin>) -> Result<(), String> {
        let replacement = Self::new(gl, skin)?;
        self.release(gl);
        *self = replacement;
        Ok(())
    }

    /// Libera todos los recursos OpenGL propios del modelo. No se puede usar
    /// `Drop` porque hace falta un contexto GL vivo.
    pub(crate) fn release(&self, gl: &glow::Context) {
        self.texture.delete(gl);
        if let Some(custom) = &self.custom {
            custom.delete(gl);
        }
        unsafe { gl.delete_buffer(self.vbo) };
        self.shader.delete(gl);
    }

    /// Dibuja el cuerpo entero (tercera persona).
    pub fn draw(&self, gl: &glow::Context, view_projection: &Mat4, view: &PlayerView, time: f32) {
        unsafe {
            self.begin(gl, view_projection);
            if let Some(custom) = &self.custom {
                self.draw_custom(gl, view_projection, view, time, custom);
            } else if let Some(ragdoll) = view.ragdoll {
                for part in PARTS {
                    self.draw_part(gl, part, &ragdoll.parts[part.index()]);
                }
            } else {
                let root = self.root_matrix(view);
                for part in PARTS {
                    let model = root * view.part_matrix(part, time);
                    self.draw_part(gl, part, &model);
                }
            }
            self.end(gl);
        }
    }

    /// Dibuja el modelo custom (.mimodel) aplicando la jerarquía de partes y
    /// la animación del rig (cabeza, cuerpo, brazos, piernas).
    fn draw_custom(
        &self,
        gl: &glow::Context,
        _view_projection: &Mat4,
        view: &PlayerView,
        time: f32,
        custom: &skin::atlas::CustomModel,
    ) {
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(custom.vbo));
            let stride = size_of::<skin::atlas::CustomVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 3, glow::FLOAT, false, stride, 20);
        }

        let root = self.root_matrix(view);
        let eyes_closed = view.mod_pose.blink >= 0.5;

        for range in &custom.ranges {
            if matches!(
                (range.blink, eyes_closed),
                (skin::atlas::BlinkFrame::Open, true) | (skin::atlas::BlinkFrame::Closed, false)
            ) {
                continue;
            }

            let model = if let Some(ragdoll) = view.ragdoll {
                // En el ragdoll cada rango sigue a su última articulación y se
                // ancla por su costura, no por su pivote: así cualquier piel
                // cae con la misma física sin que las piezas se despeguen
                // (véase `ragdoll_range_matrix`).
                let joint = range
                    .rig
                    .last()
                    .copied()
                    .unwrap_or(skin::atlas::RigJoint::Body);
                ragdoll_range_matrix(
                    &custom.bounds,
                    custom.normalize,
                    range.hierarchy,
                    joint,
                    &ragdoll,
                )
            } else {
                // Rotaciones del rig alrededor de los pivotes reales del
                // modelo. El orden de la cadena va de la raíz a la
                // articulación más cercana, de modo que el cuerpo arrastra a
                // la cabeza y a los brazos, y cada articulación gira sobre su
                // propio pivote.
                let mut rig = Mat4::IDENTITY;
                for joint in &range.rig {
                    rig *= rotate_about(
                        custom.pivots[joint.index()],
                        view.rig_rotation(*joint, time),
                    );
                }

                // root_model * rig * normalize * jerarquía de la parte.
                root * rig * custom.normalize * range.hierarchy
            };

            unsafe {
                gl.uniform_matrix_4_f32_slice(Some(&self.u_model), false, &model.to_cols_array());
                gl.draw_arrays(glow::TRIANGLES, range.first as i32, range.count as i32);
            }
        }

        unsafe {
            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.disable_vertex_attrib_array(2);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
        }
    }

    /// Dibuja solo el brazo derecho anclado a la cámara (primera persona).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_hand(
        &mut self,
        gl: &glow::Context,
        view_projection: &Mat4,
        camera: &crate::view::Camera,
        walk_phase: f32,
        walk_amount: f32,
        crouch: f32,
        melee_anim: f32,
        time: f32,
        cinematic: f32,
        death: f32,
    ) {
        let sway = walk_phase.sin() * walk_amount;
        let bounce = (walk_phase * 2.0).sin().abs() * walk_amount;

        // Inercia al mover el raton: pequeña y que regresa a la pose base.
        let dyaw = sf_common::math::wrap_yaw(camera.yaw - self.hand_prev_yaw);
        let dpitch = camera.pitch - self.hand_prev_pitch;
        self.hand_sway.x += dyaw * 0.0015;
        self.hand_sway.y += dpitch * 0.0015;
        self.hand_sway.x *= 0.88;
        self.hand_sway.y *= 0.88;
        self.hand_prev_yaw = camera.yaw;
        self.hand_prev_pitch = camera.pitch;

        // Bobbing al caminar, proporcional a la velocidad (walk_amount). La
        // amplitud sube y la fase ya viene más lenta desde app.rs.
        let bob_x = sway * 0.012;
        let bob_y = -bounce * 0.02;
        let idle = (1.0 - walk_amount.clamp(0.0, 1.0)).max(0.0);
        let breathe = (time * 1.7).sin() * 0.008 * idle;

        // Sneak suavizado: la mano baja y se mete hacia dentro.
        let target = crouch.clamp(0.0, 1.0);
        self.hand_crouch_smooth += (target - self.hand_crouch_smooth) * 0.18;
        let sneak = self.hand_crouch_smooth;
        let sneak_offset = Vec3::new(-0.04 * sneak, -0.08 * sneak, 0.06 * sneak);

        // Golpe hacia delante: la mano retrocede un instante, avanza en -Z
        // (hacia donde mira la cámara) y vuelve. La rotación X negativa inclina
        // el brazo hacia delante; el signo contrario parecía un autogolpe.
        let punch = melee_curve(melee_anim);
        let melee_offset = Vec3::new(-0.07 * punch, -0.02 * punch, -0.50 * punch);
        let melee_pitch = -1.05 * punch;
        let melee_roll = 0.20 * punch;

        // Modo cine (F1): la mano baja fuera de la pantalla en vez de
        // desaparecer de golpe; al desactivarlo vuelve a la pose base.
        let cine = cinematic.clamp(0.0, 1.0);
        let cine_offset = Vec3::new(0.0, -1.75 * cine, 0.08 * cine);

        // Muerte: el brazo se suelta y resbala fuera del encuadre mientras la
        // cámara cae. La pose base se recupera sola al revivir porque el
        // factor vuelve a 0.
        let dying = death.clamp(0.0, 1.0);
        let death_offset = Vec3::new(0.20 * dying, -1.95 * dying, 0.22 * dying);
        let death_pitch = -1.15 * dying;
        let death_roll = 0.85 * dying;

        let pos = HAND_BASE_POS
            + Vec3::new(bob_x, bob_y + breathe, 0.0)
            + sneak_offset
            + melee_offset
            + cine_offset
            + death_offset
            + Vec3::new(self.hand_sway.x * 0.004, self.hand_sway.y * 0.004, 0.0);

        let scale = Vec3::new(0.085, 0.0625, 0.085);
        let local = Mat4::from_translation(pos)
            * Mat4::from_rotation_y(HAND_YAW + self.hand_sway.x * 0.012)
            * Mat4::from_rotation_x(
                HAND_PITCH + self.hand_sway.y * 0.012 + melee_pitch + 0.45 * cine + death_pitch,
            )
            * Mat4::from_rotation_z(HAND_ROLL + melee_roll + death_roll)
            * Mat4::from_scale(scale)
            * Mat4::from_translation(-HAND_SHOULDER);
        let world = camera.view_matrix().inverse() * local;

        unsafe {
            self.begin(gl, view_projection);
            if let Some(custom) = &self.custom {
                // Primera persona con modelo custom: el brazo derecho usa la
                // misma transformación que la mano procedural. Se toma el
                // extremo superior e inferior del brazo default ya transformado
                // por `local` y se lleva el hombro y la pata del modelo custom
                // exactamente a esos dos puntos, con el mismo frente.
                if let Some(hand) = &custom.hand {
                    let shoulder = custom.pivots[skin::atlas::RigJoint::RightArm.index()];
                    let source = hand.paw - shoulder;
                    let source_length = source.length();
                    if source_length > 1e-5 {
                        let (arm_min, arm_max, _) = viewmodel_arm_spec();
                        let top_px = Vec3::new(
                            (arm_min.x + arm_max.x) * 0.5,
                            arm_max.y,
                            (arm_min.z + arm_max.z) * 0.5,
                        );
                        let bottom_px = Vec3::new(
                            (arm_min.x + arm_max.x) * 0.5,
                            arm_min.y,
                            (arm_min.z + arm_max.z) * 0.5,
                        );
                        let top = local.transform_point3(top_px);
                        let bottom = local.transform_point3(bottom_px);

                        let src_y = source / source_length;
                        let mut src_z = Vec3::NEG_Z - src_y * src_y.dot(Vec3::NEG_Z);
                        src_z = src_z.normalize_or_zero();
                        if src_z.length_squared() < 0.5 {
                            src_z = Vec3::Z;
                        }
                        let src_x = src_y.cross(src_z).normalize_or_zero();

                        let dst_y = (bottom - top).normalize_or_zero();
                        let mut dst_z = local.transform_vector3(Vec3::NEG_Z);
                        dst_z = (dst_z - dst_y * dst_y.dot(dst_z)).normalize_or_zero();
                        if dst_z.length_squared() < 0.5 {
                            dst_z = Vec3::Z;
                        }
                        let dst_x = dst_y.cross(dst_z).normalize_or_zero();

                        if src_x.length_squared() > 0.5
                            && dst_x.length_squared() > 0.5
                            && dst_y.length_squared() > 0.5
                        {
                            let src_basis = Mat3::from_cols(src_x, src_y, src_z);
                            let dst_basis = Mat3::from_cols(dst_x, dst_y, dst_z);
                            let rotation = Mat4::from_mat3(dst_basis * src_basis.transpose());

                            // La longitud se estira hasta el brazo default; la
                            // sección se escala a su vez para igualar el grosor
                            // de la caja procedural, sin deformar la pata.
                            let length_scale = (bottom - top).length() / source_length;
                            let default_width =
                                local.transform_vector3(Vec3::new(4.0, 0.0, 0.0)).length();
                            let default_depth =
                                local.transform_vector3(Vec3::new(0.0, 0.0, 4.0)).length();
                            let width_scale = default_width / hand.width.max(1e-4);
                            let depth_scale = default_depth / hand.depth.max(1e-4);
                            let section = src_basis
                                * Mat3::from_diagonal(Vec3::new(
                                    width_scale,
                                    length_scale,
                                    depth_scale,
                                ))
                                * src_basis.transpose();
                            let local = Mat4::from_translation(top)
                                * rotation
                                * Mat4::from_mat3(section)
                                * Mat4::from_translation(-shoulder);
                            let world = camera.view_matrix().inverse()
                                * local
                                * custom.normalize
                                * hand.hierarchy;

                            gl.bind_buffer(glow::ARRAY_BUFFER, Some(custom.vbo));
                            let stride = size_of::<skin::atlas::CustomVertex>() as i32;
                            gl.enable_vertex_attrib_array(0);
                            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
                            gl.enable_vertex_attrib_array(1);
                            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 12);
                            gl.enable_vertex_attrib_array(2);
                            gl.vertex_attrib_pointer_f32(2, 3, glow::FLOAT, false, stride, 20);

                            gl.uniform_matrix_4_f32_slice(
                                Some(&self.u_model),
                                false,
                                &world.to_cols_array(),
                            );
                            gl.draw_arrays(glow::TRIANGLES, hand.first as i32, hand.count as i32);

                            gl.disable_vertex_attrib_array(0);
                            gl.disable_vertex_attrib_array(1);
                            gl.disable_vertex_attrib_array(2);
                            gl.bind_buffer(glow::ARRAY_BUFFER, None);
                        }
                    }
                }
            } else {
                self.draw_range(gl, self.hand, &world);
            }
            self.end(gl);
        }
    }

    fn root_matrix(&self, view: &PlayerView) -> Mat4 {
        let slide = view.slide.clamp(0.0, 1.0);
        // Al deslizarse el cuerpo baja: las piernas van extendidas y el torso
        // queda casi a ras de suelo. Al agacharse baja solo un poco para no
        // hundir los pies: la pose de las piernas hace el resto.
        let crouch = view.crouch.clamp(0.0, 1.0) * (1.0 - slide);
        let drop = Vec3::Y * (6.0 * MODEL_SCALE * slide + 1.4 * MODEL_SCALE * crouch);
        // Pequeño rebote vertical del paso: da peso al cuerpo sin mover los
        // pies de la cámara, que se controla por separado.
        let walk = view.walk_amount.clamp(0.0, 1.35) * (1.0 - slide);
        let step_bob = Vec3::Y * ((view.walk_phase * 2.0).sin().abs() * 0.022 * walk);
        // Colapso: el modelo pivota sobre los pies y cae hacia delante. El
        // pequeño levantamiento evita que el torso atraviese el suelo al
        // quedar tumbado. La cámara no depende de esto: es solo la pose.
        let death = view.death.clamp(0.0, 1.0);
        let death_lift = Vec3::Y * (0.08 * death);
        let offset = view.mod_pose.offset;
        let scale = MODEL_SCALE * view.mod_pose.scale.clamp(0.2, 4.0);
        Mat4::from_translation(view.feet + offset - drop + step_bob + death_lift)
            * Mat4::from_rotation_y(view.body_yaw_deg.to_radians())
            * Mat4::from_rotation_x(-1.35 * death)
            * Mat4::from_rotation_z(0.28 * death)
            * Mat4::from_scale(Vec3::splat(scale))
    }

    unsafe fn begin(&self, gl: &glow::Context, view_projection: &Mat4) {
        unsafe {
            self.shader.bind(gl);
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_vp),
                false,
                &view_projection.to_cols_array(),
            );
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture.id));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));

            let stride = size_of::<ModelVertex>() as i32;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 3, glow::FLOAT, false, stride, 20);
        }
    }

    unsafe fn draw_part(&self, gl: &glow::Context, part: Part, model: &Mat4) {
        unsafe {
            self.draw_range(gl, self.parts[part.index()], model);
        }
    }

    unsafe fn draw_range(&self, gl: &glow::Context, range: PartRange, model: &Mat4) {
        unsafe {
            gl.uniform_matrix_4_f32_slice(Some(&self.u_model), false, &model.to_cols_array());
            gl.draw_arrays(glow::TRIANGLES, range.first, range.count);
        }
    }

    unsafe fn end(&self, gl: &glow::Context) {
        unsafe {
            gl.disable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.disable_vertex_attrib_array(2);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }
}

impl PlayerView {
    /// Rotación extra de un hueso pedida por un addon. Se compone después del
    /// rig normal, así que un valor cero deja la animación intacta.
    fn mod_rotation(&self, joint: skin::atlas::RigJoint) -> Mat4 {
        let rotation = self.mod_pose.bones[joint.index()] * (std::f32::consts::PI / 180.0);
        if rotation == Vec3::ZERO {
            return Mat4::IDENTITY;
        }
        Mat4::from_rotation_y(rotation.y)
            * Mat4::from_rotation_x(rotation.x)
            * Mat4::from_rotation_z(rotation.z)
    }

    /// Rotación de una articulación para el modelo custom, sin traslaciones.
    /// Las traslaciones las aporta el pivote real de cada parte.
    pub(crate) fn rig_rotation(&self, joint: skin::atlas::RigJoint, time: f32) -> Mat4 {
        use skin::atlas::RigJoint;

        let slide = self.slide.clamp(0.0, 1.0);
        let walk = self.walk_amount.clamp(0.0, 1.35) * (1.0 - slide);
        let stride = self.walk_phase.sin();
        let bounce = (self.walk_phase * 2.0).sin().abs();
        // Dirección exacta: retroceder invierte el balanceo y el strafe mueve
        // las piernas de lado en vez de fingir que se camina de frente.
        let advance = self.move_forward.clamp(-1.0, 1.0);
        let lateral = self.move_side.clamp(-1.0, 1.0);
        let swing = stride * 0.82 * walk * advance;
        let side_swing = stride * walk * lateral;
        let crouch = self.crouch.clamp(0.0, 1.0) * (1.0 - slide);
        let idle = (1.0 - walk.min(1.0)).max(0.0);
        let breath = (time * 1.7).sin() * 0.04 * idle * (1.0 - self.death.clamp(0.0, 1.0));
        let sway = (time * 0.8).sin() * 0.018 * idle;
        let air = self.air.clamp(-1.0, 1.0);
        let rising = air.max(0.0);
        let falling = (-air).max(0.0);
        let punch = melee_curve(self.melee);
        let lean = -0.68 * crouch + 0.5 * slide - 0.06 * rising;
        let head_yaw = sf_common::math::wrap_yaw(self.yaw_deg - self.body_yaw_deg).to_radians();
        // La cabeza sigue el pitch de la cámara 1:1, como en Minecraft: el
        // límite de ±90° lo pone la propia cámara, no el rig.
        let head_pitch = self.pitch_deg.to_radians() + 0.7 * crouch;

        let base = match joint {
            RigJoint::Body => {
                Mat4::from_rotation_y(-swing * 0.14 + punch * 0.12 + sway)
                    * Mat4::from_rotation_x(lean + 0.03 * bounce * walk)
                    * Mat4::from_rotation_z(
                        stride * 0.045 * walk * advance + side_swing * 0.06 + sway * 1.5,
                    )
            }
            RigJoint::Head => {
                Mat4::from_rotation_y(head_yaw + swing * 0.05 - side_swing * 0.03)
                    * Mat4::from_rotation_x(head_pitch - 0.025 * bounce * walk + 0.12 * falling)
                    * Mat4::from_rotation_z(-stride * 0.06 * walk - sway)
            }
            RigJoint::RightArm => {
                Mat4::from_rotation_x(
                    -swing * 1.05 + side_swing * 0.45 - 0.45 * crouch - 0.9 * slide + breath
                        - 0.35 * rising
                        + 1.15 * punch,
                ) * Mat4::from_rotation_z(-0.06 - 0.05 * falling + side_swing * 0.18)
            }
            RigJoint::LeftArm => {
                Mat4::from_rotation_x(
                    swing * 1.05
                        - side_swing * 0.45
                        - 0.45 * crouch
                        - 0.9 * slide
                        - breath
                        - 0.35 * rising
                        + 0.25 * punch,
                ) * Mat4::from_rotation_z(0.06 + 0.05 * falling + side_swing * 0.18)
            }
            RigJoint::RightLeg => {
                Mat4::from_rotation_x(
                    swing * 1.12 + side_swing * 0.22 + 1.2 * slide + 0.38 * crouch + 0.28 * rising,
                ) * Mat4::from_rotation_z(0.035 * stride * walk * advance + side_swing * 0.45)
            }
            RigJoint::LeftLeg => {
                Mat4::from_rotation_x(
                    -swing * 1.12 - side_swing * 0.22
                        + 1.05 * slide
                        + 0.32 * crouch
                        + 0.22 * rising,
                ) * Mat4::from_rotation_z(-0.035 * stride * walk * advance - side_swing * 0.45)
            }
        };
        base * self.mod_rotation(joint)
    }

    /// Matriz local de cada parte en píxeles de modelo (antes de escala/raíz).
    fn part_matrix(&self, part: Part, time: f32) -> Mat4 {
        let slide = self.slide.clamp(0.0, 1.0);
        let walk = self.walk_amount.clamp(0.0, 1.35) * (1.0 - slide);
        // El ciclo de marcha se apaga al deslizarse, que tiene pose propia.
        let stride = self.walk_phase.sin();
        let bounce = (self.walk_phase * 2.0).sin().abs();
        let advance = self.move_forward.clamp(-1.0, 1.0);
        let lateral = self.move_side.clamp(-1.0, 1.0);
        let swing = stride * 0.82 * walk * advance;
        let side_swing = stride * walk * lateral;
        let crouch = self.crouch.clamp(0.0, 1.0) * (1.0 - slide);

        // Respiración en reposo: los brazos se abren y cierran muy despacio,
        // con la misma frecuencia que la mano en primera persona. Se apaga al
        // caminar y al morir para no competir con el balanceo ni el colapso.
        let idle = (1.0 - walk.min(1.0)).max(0.0);
        let breathe = (time * 1.7).sin() * 0.04 * idle * (1.0 - self.death.clamp(0.0, 1.0));
        let sway = (time * 0.8).sin() * 0.018 * idle;
        let air = self.air.clamp(-1.0, 1.0);
        let rising = air.max(0.0);
        let falling = (-air).max(0.0);
        let punch = melee_curve(self.melee);

        // El torso se inclina hacia delante al agacharse y hacia atrás al
        // deslizarse; cabeza y brazos son hijos suyos, así que acompañan.
        let lean = -0.68 * crouch + 0.5 * slide - 0.06 * rising;
        let torso = rotate_about(
            Vec3::new(0.0, 12.0, 0.0),
            Mat4::from_rotation_y(-swing * 0.14 + punch * 0.12 + sway)
                * Mat4::from_rotation_x(lean + 0.03 * bounce * walk)
                * Mat4::from_rotation_z(
                    stride * 0.045 * walk * advance + side_swing * 0.06 + sway * 1.5,
                ),
        );

        // La cabeza mira a la cámara aunque el cuerpo se haya girado hacia el
        // movimiento: la diferencia se compensa girando solo la cabeza.
        let head_yaw = sf_common::math::wrap_yaw(self.yaw_deg - self.body_yaw_deg).to_radians();

        let base = match part {
            Part::Head => {
                let pitch = self.pitch_deg.to_radians() + 0.7 * crouch;
                torso
                    * rotate_about(
                        Vec3::new(0.0, 24.0, 0.0),
                        Mat4::from_rotation_y(head_yaw + swing * 0.05 - side_swing * 0.03)
                            * Mat4::from_rotation_x(pitch - 0.025 * bounce * walk + 0.12 * falling)
                            * Mat4::from_rotation_z(-stride * 0.06 * walk - sway),
                    )
            }
            Part::Body => torso,
            Part::RightArm => {
                torso
                    * rotate_about(
                        Vec3::new(6.0, 22.0, 0.0),
                        Mat4::from_rotation_x(
                            -swing * 1.05 + side_swing * 0.45 - 0.45 * crouch - 0.9 * slide
                                + breathe
                                - 0.35 * rising
                                + 1.15 * punch,
                        ) * Mat4::from_rotation_z(-0.06 - 0.05 * falling + side_swing * 0.18),
                    )
            }
            Part::LeftArm => {
                torso
                    * rotate_about(
                        Vec3::new(-6.0, 22.0, 0.0),
                        Mat4::from_rotation_x(
                            swing * 1.05
                                - side_swing * 0.45
                                - 0.45 * crouch
                                - 0.9 * slide
                                - breathe
                                - 0.35 * rising
                                + 0.25 * punch,
                        ) * Mat4::from_rotation_z(0.06 + 0.05 * falling + side_swing * 0.18),
                    )
            }
            Part::RightLeg => rotate_about(
                Vec3::new(2.0, 12.0, 0.0),
                Mat4::from_rotation_x(
                    swing * 1.12 + side_swing * 0.22 + 1.2 * slide + 0.38 * crouch + 0.28 * rising,
                ) * Mat4::from_rotation_z(0.035 * stride * walk * advance + side_swing * 0.45),
            ),
            Part::LeftLeg => rotate_about(
                Vec3::new(-2.0, 12.0, 0.0),
                Mat4::from_rotation_x(
                    -swing * 1.12 - side_swing * 0.22
                        + 1.05 * slide
                        + 0.32 * crouch
                        + 0.22 * rising,
                ) * Mat4::from_rotation_z(-0.035 * stride * walk * advance - side_swing * 0.45),
            ),
        };
        let joint = match part {
            Part::Head => skin::atlas::RigJoint::Head,
            Part::Body => skin::atlas::RigJoint::Body,
            Part::RightArm => skin::atlas::RigJoint::RightArm,
            Part::LeftArm => skin::atlas::RigJoint::LeftArm,
            Part::RightLeg => skin::atlas::RigJoint::RightLeg,
            Part::LeftLeg => skin::atlas::RigJoint::LeftLeg,
        };
        base * self.mod_rotation(joint)
    }
}

/// `T(pivote) * rotación * T(-pivote)`.
fn rotate_about(pivot: Vec3, rotation: Mat4) -> Mat4 {
    Mat4::from_translation(pivot) * rotation * Mat4::from_translation(-pivot)
}

/// Curva de suavizado para el golpe: arranca y termina con pendiente cero.
fn smoothstep(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

/// Convierte el temporizador de melee (1 al empezar, 0 al terminar) en una
/// curva de anticipación, golpe y recuperación. La usan el brazo en primera
/// persona y el rig de la tercera persona para que ambos vayan sincronizados.
fn melee_curve(melee_anim: f32) -> f32 {
    let t = 1.0 - melee_anim.clamp(0.0, 1.0);
    if t < 0.12 {
        -0.12 * smoothstep(t / 0.12)
    } else if t < 0.30 {
        smoothstep((t - 0.12) / 0.18)
    } else {
        (1.0 - (t - 0.30) / 0.70).powf(1.6)
    }
}

/// Matriz de una pieza del modelo custom dentro del ragdoll.
///
/// El ragdoll coloca cada parte **procedural** con su centro en un punto del
/// esqueleto (véase `ragdoll_part_matrix`). Anclar el modelo custom por su
/// pivote desalineaba las piezas entre sí: en el boykisser la cintura quedaba
/// con un hueco de 11 px sobre los 32 px del cuerpo, como si el personaje se
/// partiera en dos al morir. Aquí cada pieza se ancla por un borde fijo de su
/// caja —la base del torso, que es la costura con las piernas; la cadera y el
/// hombro, que se enganchan al torso; la cresta de la cabeza— y ese borde cae
/// exactamente donde cae el borde correspondiente de la parte procedural, de
/// modo que las costuras coinciden.
pub(crate) fn ragdoll_range_matrix(
    bounds: &[skin::atlas::JointBounds; 6],
    normalize: Mat4,
    hierarchy: Mat4,
    joint: skin::atlas::RigJoint,
    pose: &RagdollPose,
) -> Mat4 {
    let part = part_for_joint(joint);
    let (min, max, _) = part_spec(part);
    let center_px = (min + max) * 0.5;
    // `RagdollPose::parts` está ordenado como `PARTS` (cabeza 0, torso 1), no
    // como `RigJoint::index()` (torso 0, cabeza 1). Indexar con el de la
    // articulación dibujaba el torso con la pose de la cabeza y al revés, y
    // al caer los brazos quedaban separados del cuerpo.
    let part_pose = pose.parts[part.index()];
    let center = part_pose.transform_point3(center_px);
    let linear = Mat4::from_mat3(Mat3::from_cols(
        part_pose.x_axis.truncate(),
        part_pose.y_axis.truncate(),
        part_pose.z_axis.truncate(),
    ));
    Mat4::from_translation(center)
        * linear
        * Mat4::from_translation(-ragdoll_anchor(bounds[joint.index()], joint))
        * normalize
        * hierarchy
}

/// Punto de anclaje de una pieza del modelo custom, en espacio normalizado.
///
/// El desplazamiento hasta el borde de la caja procedural es el mismo que usa
/// el ragdoll, así que ese borde de la pieza custom cae exactamente sobre el
/// borde de la caja. El torso se ancla por su base: es la costura con las
/// piernas, la que se abría en el boykisser. Cadera y hombro se anclan por
/// arriba, donde se enganchan al torso. La cabeza se ancla también por arriba
/// para que la cresta de las orejas no sobresalga por encima de la caja
/// procedural; la nuca queda dentro del torso, como en el modelo de pie, donde
/// el diseño ya la mete en el pecho.
fn ragdoll_anchor(bound: skin::atlas::JointBounds, joint: skin::atlas::RigJoint) -> Vec3 {
    let (min, max, _) = part_spec(part_for_joint(joint));
    let center_px = (min + max) * 0.5;
    let y = if joint == skin::atlas::RigJoint::Body {
        bound.min.y - (min.y - center_px.y)
    } else {
        bound.max.y - (max.y - center_px.y)
    };
    let lateral = bound.lateral_center();
    Vec3::new(lateral.x, y, lateral.z)
}

/// Matriz de una parte del ragdoll a partir de su centro y orientación en el
/// mundo. La caja se centra en sus píxeles de modelo y se escala con el resto
/// del cuerpo; el ragdoll solo aporta posición y rotación.
pub(crate) fn ragdoll_part_matrix(index: usize, center: Vec3, rotation: Mat4) -> Mat4 {
    let part = PARTS[index.min(PARTS.len() - 1)];
    let (min, max, _) = part_spec(part);
    let center_px = (min + max) * 0.5;
    Mat4::from_translation(center)
        * rotation
        * Mat4::from_scale(Vec3::splat(MODEL_SCALE))
        * Mat4::from_translation(-center_px)
}

/// Matriz de una extremidad del ragdoll: la caja se ancla por su extremo
/// superior (`top`, el hombro o la cadera) y se estira para terminar
/// exactamente en `end` (la mano; en las piernas, el pie `end` más
/// `extra_px` de talón). Así el brazo nunca se despega del hombro ni
/// sobresale por la mano: sin este ajuste la caja, centrada en el punto
/// medio con longitud fija, se clavaba en el suelo y atravesaba el torso.
pub(crate) fn ragdoll_limb_matrix(part: Part, top: Vec3, end: Vec3, extra_px: f32) -> Mat4 {
    let (min, max, _) = part_spec(part);
    let top_px = Vec3::new((min.x + max.x) * 0.5, max.y, (min.z + max.z) * 0.5);
    let length_px = max.y - min.y;
    let span = (top - end).length() + extra_px * MODEL_SCALE;
    let stretch = span / (length_px * MODEL_SCALE);
    Mat4::from_translation(top)
        * rotation_from_y(top - end)
        * Mat4::from_scale(Vec3::new(MODEL_SCALE, MODEL_SCALE * stretch, MODEL_SCALE))
        * Mat4::from_translation(-top_px)
}

/// Rotación que alinea el eje +Y del modelo con `direction`. El +Y de una
/// caja va de la base a la cima, así que la cima queda apuntando a la
/// articulación de la que cuelga la extremidad.
fn rotation_from_y(direction: Vec3) -> Mat4 {
    let direction = direction.normalize_or_zero();
    if direction.length_squared() < 0.5 {
        Mat4::IDENTITY
    } else {
        Mat4::from_quat(Quat::from_rotation_arc(Vec3::Y, direction))
    }
}

/// Geometría y rectángulos de piel de cada parte, en píxeles de modelo. El
/// orden de las caras es `+X, -X, +Y, -Y, +Z, -Z`.
fn part_spec(part: Part) -> (Vec3, Vec3, [SkinRect; 6]) {
    match part {
        Part::Head => (
            Vec3::new(-4.0, 24.0, -4.0),
            Vec3::new(4.0, 32.0, 4.0),
            [
                SkinRect::new(0.0, 8.0, 8.0, 8.0),
                SkinRect::new(16.0, 8.0, 8.0, 8.0),
                SkinRect::new(8.0, 0.0, 8.0, 8.0),
                SkinRect::new(16.0, 0.0, 8.0, 8.0),
                SkinRect::new(24.0, 8.0, 8.0, 8.0),
                SkinRect::new(8.0, 8.0, 8.0, 8.0),
            ],
        ),
        Part::Body => (
            Vec3::new(-4.0, 12.0, -2.0),
            Vec3::new(4.0, 24.0, 2.0),
            [
                SkinRect::new(0.0, 20.0, 4.0, 12.0),
                SkinRect::new(12.0, 20.0, 4.0, 12.0),
                SkinRect::new(8.0, 16.0, 8.0, 4.0),
                SkinRect::new(16.0, 16.0, 8.0, 4.0),
                SkinRect::new(20.0, 20.0, 8.0, 12.0),
                SkinRect::new(4.0, 20.0, 8.0, 12.0),
            ],
        ),
        Part::RightArm => (
            Vec3::new(4.0, 12.0, -2.0),
            Vec3::new(8.0, 24.0, 2.0),
            [
                SkinRect::new(40.0, 20.0, 4.0, 12.0),
                SkinRect::new(48.0, 20.0, 4.0, 12.0),
                SkinRect::new(44.0, 16.0, 4.0, 4.0),
                SkinRect::new(48.0, 16.0, 4.0, 4.0),
                SkinRect::new(52.0, 20.0, 4.0, 12.0),
                SkinRect::new(44.0, 20.0, 4.0, 12.0),
            ],
        ),
        Part::LeftArm => (
            Vec3::new(-8.0, 12.0, -2.0),
            Vec3::new(-4.0, 24.0, 2.0),
            [
                SkinRect::new(32.0, 52.0, 4.0, 12.0),
                SkinRect::new(40.0, 52.0, 4.0, 12.0),
                SkinRect::new(36.0, 48.0, 4.0, 4.0),
                SkinRect::new(40.0, 48.0, 4.0, 4.0),
                SkinRect::new(44.0, 52.0, 4.0, 12.0),
                SkinRect::new(36.0, 52.0, 4.0, 12.0),
            ],
        ),
        Part::RightLeg => (
            Vec3::new(0.0, 0.0, -2.0),
            Vec3::new(4.0, 12.0, 2.0),
            [
                SkinRect::new(0.0, 20.0, 4.0, 12.0),
                SkinRect::new(8.0, 20.0, 4.0, 12.0),
                SkinRect::new(4.0, 16.0, 4.0, 4.0),
                SkinRect::new(8.0, 16.0, 4.0, 4.0),
                SkinRect::new(12.0, 20.0, 4.0, 12.0),
                SkinRect::new(4.0, 20.0, 4.0, 12.0),
            ],
        ),
        Part::LeftLeg => (
            Vec3::new(-4.0, 0.0, -2.0),
            Vec3::new(0.0, 12.0, 2.0),
            [
                SkinRect::new(16.0, 52.0, 4.0, 12.0),
                SkinRect::new(24.0, 52.0, 4.0, 12.0),
                SkinRect::new(20.0, 48.0, 4.0, 4.0),
                SkinRect::new(24.0, 48.0, 4.0, 4.0),
                SkinRect::new(28.0, 52.0, 4.0, 12.0),
                SkinRect::new(20.0, 52.0, 4.0, 12.0),
            ],
        ),
    }
}

/// Caja de una parte en píxeles de modelo, para las pruebas del ragdoll.
#[cfg(test)]
pub(crate) fn part_box(part: Part) -> (Vec3, Vec3) {
    let (min, max, _) = part_spec(part);
    (min, max)
}

/// Geometría del brazo del viewmodel: el mismo brazo derecho, alargado hacia
/// abajo para que su tapa inferior quede fuera de cámara durante el golpe.
fn viewmodel_arm_spec() -> (Vec3, Vec3, [SkinRect; 6]) {
    let (min, max, rects) = part_spec(Part::RightArm);
    (
        Vec3::new(min.x, min.y - HAND_VIEWMODEL_EXTENSION, min.z),
        max,
        rects,
    )
}

/// Emite las seis caras de una caja. Los vértices siguen el mismo bobinado
/// antihorario visto desde fuera que el mundo, y la primera esquina de cada
/// cara es su inferior izquierda en la textura.
fn push_box(out: &mut Vec<ModelVertex>, min: Vec3, max: Vec3, rects: [SkinRect; 6]) {
    push_face(
        out,
        [
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(max.x, max.y, max.z),
        ],
        rects[0],
        SHADE_X,
    );
    push_face(
        out,
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(min.x, max.y, min.z),
        ],
        rects[1],
        SHADE_X,
    );
    push_face(
        out,
        [
            Vec3::new(min.x, max.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, max.y, min.z),
        ],
        rects[2],
        SHADE_TOP,
    );
    push_face(
        out,
        [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(min.x, min.y, max.z),
        ],
        rects[3],
        SHADE_BOTTOM,
    );
    push_face(
        out,
        [
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(min.x, max.y, max.z),
        ],
        rects[4],
        SHADE_Z,
    );
    push_face(
        out,
        [
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(max.x, max.y, min.z),
        ],
        rects[5],
        SHADE_Z,
    );
}

fn push_face(out: &mut Vec<ModelVertex>, corners: [Vec3; 4], rect: SkinRect, shade: f32) {
    let ([u0, v0], [u1, v1]) = rect.uv();
    let uvs = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    let color = [shade, shade, shade];
    let vertex = |index: usize| ModelVertex {
        pos: corners[index].to_array(),
        uv: uvs[index],
        color,
    };
    out.extend_from_slice(&[
        vertex(0),
        vertex(1),
        vertex(2),
        vertex(0),
        vertex(2),
        vertex(3),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cabeza_y_brazos_quedan_a_ras_del_torso() {
        // En una piel de Minecraft no hay cuello: la cabeza nace en la cara
        // superior del torso y los brazos llegan hasta esa misma altura. Si
        // los brazos bajan o la cabeza sube, queda al descubierto una franja
        // del torso que se ve como un cuello.
        let (_, body_max, _) = part_spec(Part::Body);
        let (head_min, head_max, _) = part_spec(Part::Head);
        let (right_min, right_max, _) = part_spec(Part::RightArm);
        let (left_min, left_max, _) = part_spec(Part::LeftArm);

        assert_eq!(head_min.y, body_max.y);
        assert_eq!(head_max.y, 32.0);
        assert_eq!(right_max.y, body_max.y);
        assert_eq!(left_max.y, body_max.y);

        // Doce píxeles de brazo, la misma proporción que el modelo original.
        assert_eq!(right_max.y - right_min.y, 12.0);
        assert_eq!(left_max.y - left_min.y, 12.0);
    }
}
