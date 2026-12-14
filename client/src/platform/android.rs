//! Preparación del almacenamiento interno en Android.
//!
//! Android no permite escribir en el directorio de trabajo del APK. Antes de
//! crear la app se cambia el directorio actual a `internal_data_path()` y se
//! extraen allí los assets empaquetados (`assets/` y `mods/`). A partir de ese
//! momento el resto del cliente sigue usando rutas relativas como en
//! escritorio.
//!
//! La lista de archivos viaja en `manifest.txt`, generado por
//! `scripts/package-android-assets.sh`. Se usa un manifiesto en vez de recorrer
//! `AAssetDir` porque esa API no enumera subdirectorios.

use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use ndk::asset::AssetManager;
use winit::platform::android::activity::AndroidApp;

/// Nombre del archivo que enumera los assets extraíbles.
const MANIFEST: &str = "manifest.txt";
/// Marca con la versión y el hash del manifiesto ya extraído.
const MARKER: &str = ".assets-version";
/// Carpetas que se pueden extraer. Evita que un manifiesto manipulado escriba
/// ajustes u otros archivos fuera del árbol de assets/mods.
const ROOTS: [&str; 2] = ["assets/", "mods/"];

pub fn init(app: &AndroidApp) -> Result<(), String> {
    let data = app
        .internal_data_path()
        .ok_or_else(|| "Android no expuso internal_data_path".to_string())?;
    fs::create_dir_all(&data).map_err(|err| {
        format!(
            "no se pudo crear el almacenamiento interno {}: {err}",
            data.display()
        )
    })?;
    std::env::set_current_dir(&data).map_err(|err| {
        format!(
            "no se pudo entrar en el almacenamiento interno {}: {err}",
            data.display()
        )
    })?;
    extract_assets(&app.asset_manager(), &data)?;
    log::info!("almacenamiento interno: {}", data.display());
    Ok(())
}

fn extract_assets(manager: &AssetManager, data: &Path) -> Result<(), String> {
    let manifest = read_manifest(manager)?;
    let expected = format!(
        "{}:{:016x}\n",
        env!("CARGO_PKG_VERSION"),
        manifest_hash(&manifest)
    );
    let marker = data.join(MARKER);
    if fs::read_to_string(&marker)
        .ok()
        .is_some_and(|current| current == expected)
    {
        log::info!(
            "assets ya extraídos ({} entradas)",
            manifest.lines().count()
        );
        return Ok(());
    }

    let mut copied = 0usize;
    for relative in manifest
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if !ROOTS.iter().any(|root| relative.starts_with(root)) {
            return Err(format!(
                "ruta de asset fuera de assets/ o mods/: {relative}"
            ));
        }
        sf_common::lua::validate_relative_path(relative)?;

        let name =
            CString::new(relative).map_err(|_| format!("ruta de asset con NUL: {relative}"))?;
        let mut asset = manager
            .open(&name)
            .ok_or_else(|| format!("asset empaquetado no encontrado: {relative}"))?;
        let target = data.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("no se pudo crear {}: {err}", parent.display()))?;
        }
        let mut file = fs::File::create(&target)
            .map_err(|err| format!("no se pudo crear {}: {err}", target.display()))?;
        std::io::copy(&mut asset, &mut file)
            .map_err(|err| format!("no se pudo extraer {relative}: {err}"))?;
        file.flush()
            .map_err(|err| format!("no se pudo cerrar {relative}: {err}"))?;
        copied += 1;
    }

    fs::write(&marker, expected.as_bytes())
        .map_err(|err| format!("no se pudo escribir {}: {err}", marker.display()))?;
    log::info!("assets extraídos: {copied} archivos");
    Ok(())
}

fn read_manifest(manager: &AssetManager) -> Result<String, String> {
    let name = CString::new(MANIFEST).expect("el nombre del manifiesto no tiene NUL");
    let mut asset = manager
        .open(&name)
        .ok_or_else(|| format!("falta {MANIFEST} en los assets del APK"))?;
    let mut bytes = Vec::new();
    asset
        .read_to_end(&mut bytes)
        .map_err(|err| format!("no se pudo leer {MANIFEST}: {err}"))?;
    String::from_utf8(bytes).map_err(|err| format!("{MANIFEST} no es UTF-8: {err}"))
}

/// FNV-1a de 64 bits. Es estable entre versiones de Rust y basta para detectar
/// cambios en el manifiesto; no se usa como firma de seguridad.
fn manifest_hash(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_hash_del_manifiesto_es_estable() {
        assert_eq!(manifest_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(manifest_hash("assets/a.png\n"), 0x170e_5bd5_3a35_bf79);
    }

    #[test]
    fn el_manifiesto_solo_admite_assets_y_mods() {
        for path in [
            "assets/music/base.ogg",
            "mods/boykisser/mod.lua",
            "mods/boykisser/texture128.png",
        ] {
            assert!(ROOTS.iter().any(|root| path.starts_with(root)));
            assert!(sf_common::lua::validate_relative_path(path).is_ok());
        }
        for path in ["settings.json", "../assets/a", "assets/../settings.json"] {
            let inside = ROOTS.iter().any(|root| path.starts_with(root));
            let valid = sf_common::lua::validate_relative_path(path).is_ok();
            assert!(!inside || !valid, "{path} debería rechazarse");
        }
    }
}
