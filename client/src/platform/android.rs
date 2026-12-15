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
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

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

// ---------------------------------------------------------------------------
// JNI: modo inmersivo, permisos y almacenamiento compartido
// ---------------------------------------------------------------------------

/// Referencia a la actividad para el resto de la app. Se guarda en
/// `android_main` antes de cederla al bucle de eventos; el resto de la lógica
/// (y el render) necesita el mismo `AndroidApp` para hacer llamadas JNI.
static APP: Mutex<Option<AndroidApp>> = Mutex::new(None);

pub fn set_app(app: AndroidApp) {
    *APP.lock().unwrap() = Some(app);
}

fn app_handle() -> Option<AndroidApp> {
    APP.lock().unwrap().clone()
}

/// Une un `AndroidApp` al JVM y ejecuta `f` con el `Env` y la actividad.
///
/// Las consultas (comprobar permisos, leer la raíz de almacenamiento) se
/// pueden hacer desde cualquier hilo: no tocan `View`. Las acciones que
/// requieren el hilo UI (pedir permisos, abrir ajustes, modo inmersivo) usan
/// [`AndroidApp::run_on_java_main_thread`] en su lugar.
fn with_activity<R>(
    f: impl FnOnce(&mut jni::Env, &jni::objects::JObject) -> jni::errors::Result<R>,
) -> Option<R> {
    let app = app_handle()?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) };
    // Referencia global poseída por NativeActivity: no se libera aquí.
    let activity_raw = app.activity_as_ptr() as jni::sys::jobject;
    vm.attach_current_thread(|env| {
        // `as_cast_raw` presta solo el puntero crudo, no `env`, así que la
        // referencia no bloquea las llamadas mutables siguientes.
        let activity = unsafe { env.as_cast_raw::<jni::objects::JObject>(&activity_raw) }?;
        f(env, &*activity)
    })
    .ok()
}

/// Ejecuta `f` en el hilo UI con el `Env` y la actividad. Asíncrono: encola la
/// tarea y vuelve de inmediato, por lo que no sirve para leer resultados.
fn run_on_ui(
    f: impl FnOnce(&mut jni::Env, &jni::objects::JObject) -> jni::errors::Result<()> + Send + 'static,
) {
    let Some(app) = app_handle() else {
        return;
    };
    let app_for_task = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        let app = app_for_task;
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) };
        let activity_raw = app.activity_as_ptr() as jni::sys::jobject;
        if let Err(err) = vm.attach_current_thread(|env| {
            let activity = unsafe { env.as_cast_raw::<jni::objects::JObject>(&activity_raw) }?;
            f(env, &*activity)
        }) {
            log::error!("JNI (hilo UI): {err:?}");
        }
    }));
}

/// Oculta las barras del sistema (estado y navegación/gestos) para que el juego
/// ocupe toda la pantalla. En API 30+ se usa `WindowInsetsController`; por
/// debajo, los flags `SYSTEM_UI_FLAG_*`. Se reaplica al reanudar y recuperar
/// foco porque el sistema puede restaurarlas.
pub fn apply_immersive() {
    run_on_ui(|env, activity| {
        let window = env
            .call_method(
                activity,
                jni::jni_str!("getWindow"),
                jni::jni_sig!("()Landroid/view/Window;"),
                &[],
            )?
            .l()?;
        if AndroidApp::sdk_version() >= 30 {
            // Sin esto el contenido no se extiende bajo las barras ocultas.
            env.call_method(
                &window,
                jni::jni_str!("setDecorFitsSystemWindows"),
                jni::jni_sig!("(Z)V"),
                &[jni::JValue::Bool(false)],
            )?;
            let controller = env
                .call_method(
                    &window,
                    jni::jni_str!("getInsetsController"),
                    jni::jni_sig!("()Landroid/view/WindowInsetsController;"),
                    &[],
                )?
                .l()?;
            let system_bars = env
                .call_static_method(
                    jni::jni_str!("android/view/WindowInsets$Type"),
                    jni::jni_str!("systemBars"),
                    jni::jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            env.call_method(
                &controller,
                jni::jni_str!("hide"),
                jni::jni_sig!("(I)V"),
                &[jni::JValue::Int(system_bars)],
            )?;
            let behavior = env
                .get_static_field(
                    jni::jni_str!("android/view/WindowInsetsController"),
                    jni::jni_str!("BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE"),
                    jni::jni_sig!("I"),
                )?
                .i()?;
            env.call_method(
                &controller,
                jni::jni_str!("setSystemBarsBehavior"),
                jni::jni_sig!("(I)V"),
                &[jni::JValue::Int(behavior)],
            )?;
        } else {
            let decor = env
                .call_method(
                    &window,
                    jni::jni_str!("getDecorView"),
                    jni::jni_sig!("()Landroid/view/View;"),
                    &[],
                )?
                .l()?;
            // Valores públicos y estables de API 26–29.
            const FLAGS: i32 = 0x0000_0002 // SYSTEM_UI_FLAG_HIDE_NAVIGATION
                | 0x0000_0004 // SYSTEM_UI_FLAG_FULLSCREEN
                | 0x0000_0100 // SYSTEM_UI_FLAG_LAYOUT_STABLE
                | 0x0000_0200 // SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                | 0x0000_0400 // SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                | 0x0000_1000; // SYSTEM_UI_FLAG_IMMERSIVE_STICKY
            env.call_method(
                &decor,
                jni::jni_str!("setSystemUiVisibility"),
                jni::jni_sig!("(I)V"),
                &[jni::JValue::Int(FLAGS)],
            )?;
        }
        Ok(())
    });
}

/// Raíz del almacenamiento compartido (`/storage/emulated/0`), o `None` si no
/// está disponible. Se calcula una vez y se cachea.
pub fn external_storage_root() -> Option<PathBuf> {
    static ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);
    if let Some(root) = ROOT.lock().unwrap().clone() {
        return Some(root);
    }
    let path: String = with_activity(|env, _| {
        let dir = env
            .call_static_method(
                jni::jni_str!("android/os/Environment"),
                jni::jni_str!("getExternalStorageDirectory"),
                jni::jni_sig!("()Ljava/io/File;"),
                &[],
            )?
            .l()?;
        let jpath: jni::objects::JString = env.cast_local::<jni::objects::JString>(dir)?;
        Ok::<String, jni::errors::Error>(jpath.mutf8_chars(env)?.into())
    })?;
    let root = PathBuf::from(path);
    *ROOT.lock().unwrap() = Some(root.clone());
    Some(root)
}

/// Carpeta compartida de mods (`<raíz>/Strike Fire/mods`), creándola si hace
/// falta. Devuelve `None` si no hay permiso o no se pudo crear.
pub fn shared_mods_dir() -> Option<PathBuf> {
    let root = external_storage_root()?;
    let dir = root.join("Strike Fire").join("mods");
    if fs::create_dir_all(&dir).is_ok() && dir.is_dir() {
        Some(dir)
    } else {
        log::warn!(
            "no se pudo crear la carpeta de mods compartida: {}",
            dir.display()
        );
        None
    }
}

/// ¿Tiene la app acceso total a los archivos (API 30+)? Por debajo de API 30
/// se usa el permiso de almacenamiento tradicional, que comprueba
/// [`has_legacy_storage`].
pub fn has_all_files_access() -> bool {
    if AndroidApp::sdk_version() < 30 {
        return true;
    }
    with_activity(|env, _| {
        let granted = env
            .call_static_method(
                jni::jni_str!("android/os/Environment"),
                jni::jni_str!("isExternalStorageManager"),
                jni::jni_sig!("()Z"),
                &[],
            )?
            .z()?;
        Ok(granted)
    })
    .unwrap_or(false)
}

/// Comprueba si se concedió el permiso de almacenamiento tradicional
/// (API 26–29). En API 30+ no aplica; se usa [`has_all_files_access`].
#[allow(dead_code)]
fn has_legacy_storage() -> bool {
    check_permission("android.permission.WRITE_EXTERNAL_STORAGE")
}

/// Abre la pantalla de Android para conceder el acceso total a los archivos
/// (API 30+). En API 26–29 pide el permiso de almacenamiento en tiempo de
/// ejecución.
pub fn request_storage_access() {
    if AndroidApp::sdk_version() >= 30 {
        run_on_ui(|env, activity| {
            // Cadenas creadas antes de la llamada: `env` no se puede pedir dos
            // veces en la misma expresión.
            let action: String = {
                let field = env
                    .get_static_field(
                        jni::jni_str!("android/provider/Settings"),
                        jni::jni_str!("ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION"),
                        jni::jni_sig!("Ljava/lang/String;"),
                    )?
                    .l()?;
                let field: jni::objects::JString =
                    env.cast_local::<jni::objects::JString>(field)?;
                field.mutf8_chars(env)?.into()
            };
            let pkg: String = {
                let p = env
                    .call_method(
                        activity,
                        jni::jni_str!("getPackageName"),
                        jni::jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                let p: jni::objects::JString = env.cast_local::<jni::objects::JString>(p)?;
                p.mutf8_chars(env)?.into()
            };
            let action_j = env.new_string(&action)?;
            let pkg_j = env.new_string(format!("package:{pkg}"))?;
            let uri = env
                .call_static_method(
                    jni::jni_str!("android/net/Uri"),
                    jni::jni_str!("parse"),
                    jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                    &[jni::JValue::Object(&pkg_j)],
                )?
                .l()?;
            let intent = env.new_object(
                jni::jni_str!("android/content/Intent"),
                jni::jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
                &[jni::JValue::Object(&action_j), jni::JValue::Object(&uri)],
            )?;
            // FLAG_ACTIVITY_NEW_TASK: se abre fuera de la pila de la actividad.
            env.call_method(
                &intent,
                jni::jni_str!("addFlags"),
                jni::jni_sig!("(I)Landroid/content/Intent;"),
                &[jni::JValue::Int(0x1000_0000)],
            )?;
            env.call_method(
                activity,
                jni::jni_str!("startActivity"),
                jni::jni_sig!("(Landroid/content/Intent;)V"),
                &[jni::JValue::Object(&intent)],
            )?;
            Ok(())
        });
    } else {
        request_permission("android.permission.WRITE_EXTERNAL_STORAGE");
    }
}

/// ¿Tiene la app el permiso `permission` concedido?
fn check_permission(permission: &str) -> bool {
    with_activity(|env, activity| {
        let permission_j = env.new_string(permission)?;
        let granted = env
            .call_method(
                activity,
                jni::jni_str!("checkSelfPermission"),
                jni::jni_sig!("(Ljava/lang/String;)I"),
                &[jni::JValue::Object(&permission_j)],
            )?
            .i()?;
        // PackageManager.PERMISSION_GRANTED == 0.
        Ok(granted == 0)
    })
    .unwrap_or(false)
}

/// Pide el permiso `permission` en tiempo de ejecución. Asíncrono: el resultado
/// llega por `onRequestPermissionsResult`, que NativeActivity no reenvía, así
/// que hay que volver a comprobar con [`check_permission`] al reanudar.
fn request_permission(permission: &str) {
    let permission = permission.to_string();
    run_on_ui(move |env, activity| {
        let arr = {
            let str_class = env.find_class(jni::jni_str!("java/lang/String"))?;
            let value = env.new_string(&permission)?;
            env.new_object_array(1, &str_class, &value)?
        };
        env.call_method(
            activity,
            jni::jni_str!("requestPermissions"),
            jni::jni_sig!("([Ljava/lang/String;I)V"),
            &[jni::JValue::Object(arr.as_ref()), jni::JValue::Int(1)],
        )?;
        Ok(())
    });
}

/// Pide el permiso de micrófono si todavía no está concedido. Devuelve `true`
/// si ya lo tiene. El diálogo solo se muestra una vez por proceso: mientras el
/// usuario lo tenga en pantalla, `apply` se repite cada frame y no hay que
/// reenviar la petición.
pub fn ensure_record_audio() -> bool {
    if check_permission("android.permission.RECORD_AUDIO") {
        return true;
    }
    static REQUESTED: AtomicBool = AtomicBool::new(false);
    if !REQUESTED.swap(true, Ordering::Relaxed) {
        request_permission("android.permission.RECORD_AUDIO");
    }
    false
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
