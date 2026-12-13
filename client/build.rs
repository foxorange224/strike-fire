//! Genera el icono `.ico` y lo enlaza en los builds de Windows.
//!
//! No usa crates externas: el formato ICO de 32 bits es un BMP DIB con una
//! máscara AND. Se genera el mismo patrón pixel-art que la ventana.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

const PATTERN: [&str; 16] = [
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

fn rgba(size: usize) -> Vec<u8> {
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let i = (y * size + x) * 4;
            let edge = x == 0 || y == 0 || x + 1 == size || y + 1 == size;
            let (r, g, b) = if edge { (18, 22, 34) } else { (28, 34, 52) };
            out[i..i + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    let cell = (size / 16).max(1);
    for (py, row) in PATTERN.iter().enumerate() {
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
                        out[i..i + 4].copy_from_slice(&color);
                    }
                }
            }
        }
    }
    out
}

fn write_ico(path: &PathBuf) -> std::io::Result<()> {
    let size = 32usize;
    let pixels = rgba(size);
    let mask_row = size.div_ceil(32) * 4;
    let mask_len = mask_row * size;
    let image_len = 40 + size * size * 4 + mask_len;
    let mut ico = Vec::with_capacity(22 + image_len);

    // ICONDIR
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    // ICONDIRENTRY
    ico.push(size as u8);
    ico.push(size as u8);
    ico.push(0);
    ico.push(0);
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&(image_len as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());

    // BITMAPINFOHEADER: altura doble por la máscara AND.
    ico.extend_from_slice(&40u32.to_le_bytes());
    ico.extend_from_slice(&(size as i32).to_le_bytes());
    ico.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&32u16.to_le_bytes());
    ico.extend_from_slice(&0u32.to_le_bytes());
    ico.extend_from_slice(&((size * size * 4 + mask_len) as u32).to_le_bytes());
    ico.extend_from_slice(&0i32.to_le_bytes());
    ico.extend_from_slice(&0i32.to_le_bytes());
    ico.extend_from_slice(&0u32.to_le_bytes());
    ico.extend_from_slice(&0u32.to_le_bytes());

    // Píxeles BGRA, de abajo arriba.
    for y in (0..size).rev() {
        for x in 0..size {
            let i = (y * size + x) * 4;
            ico.extend_from_slice(&[pixels[i + 2], pixels[i + 1], pixels[i], pixels[i + 3]]);
        }
    }
    // Máscara AND: todo cero (la transparencia va en el canal alfa).
    ico.extend(std::iter::repeat_n(0u8, mask_len));

    fs::write(path, ico)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let ico = out.join("strike-fire.ico");
    if let Err(err) = write_ico(&ico) {
        println!("cargo:warning=no se pudo generar el icono: {err}");
        return;
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let rc = out.join("strike-fire.rc");
    // Common Controls v6 es necesario para que `TaskDialogIndirect` (los
    // botones con texto personalizado del diálogo gráfico) esté disponible.
    // Windows 8.1 ya incluye esta versión en Side-by-Side.
    let manifest = out.join("strike-fire.manifest");
    let manifest_body = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;
    if let Err(err) = fs::write(&manifest, manifest_body) {
        println!("cargo:warning=no se pudo escribir el manifiesto: {err}");
        return;
    }
    let rc_body = format!(
        "IDI_ICON1 ICON \"{}\"\n1 24 \"{}\"\n",
        ico.display(),
        manifest.display()
    );
    if let Err(err) = fs::write(&rc, rc_body) {
        println!("cargo:warning=no se pudo escribir el .rc: {err}");
        return;
    }

    let obj = out.join("strike-fire-icon.o");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let windres = match arch.as_str() {
        "x86_64" => "x86_64-w64-mingw32-windres",
        "x86" => "i686-w64-mingw32-windres",
        _ => "windres",
    };
    let status = Command::new(windres)
        .arg(&rc)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(&obj)
        .status();
    // En los builds GNU de Windows el icono y el manifiesto son parte del
    // ejecutable. Si `windres` falta, el paquete saldría incompleto: es mejor
    // fallar en el build que publicar un cliente sin icono ni Common Controls.
    let gnu_windows = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", obj.display());
        }
        Ok(s) if gnu_windows => panic!("windres terminó con {s}; revisa mingw-w64"),
        Ok(s) => println!("cargo:warning=windres terminó con {s}"),
        Err(err) if gnu_windows => {
            panic!("no se encontró {windres}: {err}; instala mingw-w64")
        }
        Err(err) => println!("cargo:warning=no se encontró {windres}: {err}"),
    }
}
