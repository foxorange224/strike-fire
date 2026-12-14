//! Texturas 2D de pixel-art y generadores procedurales.
//!
//! Configuración fija: `MAG_FILTER = NEAREST` (nítido de cerca),
//! `MIN_FILTER = NEAREST_MIPMAP_LINEAR` (menos *aliasing* a distancia) y
//! `WRAP = REPEAT`. Las texturas son POT (16×16) para que las mipmaps sean
//! válidas en OpenGL 2.1.

use glow::HasContext;

pub struct Texture {
    pub id: glow::Texture,
}

impl Texture {
    pub fn new_mipmapped(
        gl: &glow::Context,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<Self, String> {
        debug_assert_eq!(rgba.len(), (width * height * 4) as usize);

        unsafe {
            let id = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(id));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST_MIPMAP_LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                // `RGBA8` no existe en GLES 2.0; `RGBA` es el formato interno
                // de 8 bits por canal y también es válido en GL 2.1.
                glow::RGBA as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba)),
            );
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.bind_texture(glow::TEXTURE_2D, None);

            Ok(Self { id })
        }
    }

    /// Textura sin mipmaps y con `NEAREST` en ambos filtros: para texturas de
    /// piel, donde cada texel debe verse exactamente como se pintó.
    pub fn new_nearest(
        gl: &glow::Context,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<Self, String> {
        debug_assert_eq!(rgba.len(), (width * height * 4) as usize);

        unsafe {
            let id = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(id));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width as i32,
                height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba)),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(Self { id })
        }
    }

    pub fn bind(&self, gl: &glow::Context, unit: u32) {
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.id));
        }
    }

    /// Libera la textura. Se usa al cambiar de piel sin reiniciar.
    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_texture(self.id) };
    }
}

/// Lado de las texturas procedurales, en texeles. POT para que las mipmaps
/// sean válidas en OpenGL 2.1.
pub const TILE_SIZE: usize = 16;

const TILE: usize = TILE_SIZE;

/// Textura del piso: baldosa clara con borde oscuro (1 bloque), una
/// subdivisión tenue a media baldosa y un moteado determinista para que no se
/// vea plana. El color real lo pone el tinte de vértice.
pub fn floor_tile() -> Vec<u8> {
    let mut pixels = vec![255u8; TILE * TILE * 4];

    for y in 0..TILE {
        for x in 0..TILE {
            let mut value: u8 = 232;
            if x == 0 || y == 0 {
                value = 148; // línea de rejilla de 1 bloque
            } else if x == TILE / 2 || y == TILE / 2 {
                value = 208; // subdivisión de medio bloque
            } else if (x * 7 + y * 13) % 31 == 0 {
                value = 220;
            }
            set(&mut pixels, x, y, [value, value, value, 255]);
        }
    }

    pixels
}

/// Textura de bloque: bisel de un texel (arriba/izquierda claro, abajo/derecha
/// oscuro), borde marcado en las cuatro aristas y moteado.
pub fn block_tile() -> Vec<u8> {
    let mut pixels = vec![255u8; TILE * TILE * 4];

    for y in 0..TILE {
        for x in 0..TILE {
            let mut value: u8 = 236;
            if x == 0 || y == 0 {
                value = 176;
            } else if x == 1 || y == 1 {
                value = 250;
            } else if x == TILE - 1 || y == TILE - 1 {
                value = 196;
            } else if (x * 5 + y * 11) % 37 == 0 {
                value = 222;
            }
            set(&mut pixels, x, y, [value, value, value, 255]);
        }
    }

    pixels
}

fn set(pixels: &mut [u8], x: usize, y: usize, rgba: [u8; 4]) {
    let index = (y * TILE + x) * 4;
    pixels[index..index + 4].copy_from_slice(&rgba);
}

/// Lado de la piel del jugador, en texeles (formato Minecraft clásico 64×64).
pub const SKIN_SIZE: usize = 64;

/// Piel por defecto: gris con ruido sutil y una cara mínima. El volumen lo
/// aporta el sombreado por cara del modelo, no la textura, así que se mantiene
/// gris de verdad.
pub fn skin_texture() -> Vec<u8> {
    let mut pixels = vec![255u8; SKIN_SIZE * SKIN_SIZE * 4];

    for y in 0..SKIN_SIZE {
        for x in 0..SKIN_SIZE {
            let noise = ((x * 37 + y * 53) % 9) as i32 - 4;
            let value = (198 + noise).clamp(0, 255) as u8;
            set_skin(&mut pixels, x, y, [value, value, value, 255]);
        }
    }

    // "Pelo": tapa y parte trasera de la cabeza un poco más oscuras.
    fill_skin(&mut pixels, 8, 0, 8, 8, [168, 168, 172, 255]);
    fill_skin(&mut pixels, 24, 8, 8, 8, [176, 176, 180, 255]);
    fill_skin(&mut pixels, 0, 8, 8, 8, [186, 186, 190, 255]);
    fill_skin(&mut pixels, 16, 8, 8, 8, [186, 186, 190, 255]);

    // Cara: dos ojos de 2×1 y una boca fina.
    fill_skin(&mut pixels, 9, 12, 2, 1, [46, 48, 52, 255]);
    fill_skin(&mut pixels, 13, 12, 2, 1, [46, 48, 52, 255]);
    fill_skin(&mut pixels, 11, 14, 3, 1, [128, 128, 134, 255]);

    pixels
}

/// Escribe un texel usando coordenadas de editor de skins (y desde arriba).
/// La fila se invierte al guardar porque OpenGL pone `v = 0` en la primera fila
/// del buffer: así el atlas se lee con `SkinRect::uv` tal cual.
fn set_skin(pixels: &mut [u8], x: usize, y: usize, rgba: [u8; 4]) {
    let row = SKIN_SIZE - 1 - y;
    let index = (row * SKIN_SIZE + x) * 4;
    pixels[index..index + 4].copy_from_slice(&rgba);
}

fn fill_skin(pixels: &mut [u8], x: usize, y: usize, w: usize, h: usize, rgba: [u8; 4]) {
    for py in y..y + h {
        for px in x..x + w {
            set_skin(pixels, px, py, rgba);
        }
    }
}
