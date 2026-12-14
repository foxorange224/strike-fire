# Android — spike técnico

Estado: **diseño, no ejecutado**. En este equipo no hay SDK ni NDK de Android
(`ANDROID_HOME`, `ANDROID_NDK_HOME` y los targets `*-linux-android` no están
instalados), así que el spike no se puede compilar ni probar aquí todavía. `adb`
sí está disponible, pero no hay dispositivos conectados.

Objetivo del spike: demostrar que el cliente actual puede arrancar en Android
con **minSdk 26**, **NativeActivity**, ciclo de vida correcto y **OpenGL ES
2.0**, sin reescribir la lógica de juego ni el renderer. La jugabilidad táctil
completa y el chat de voz quedan fuera del primer corte.

## Resumen de viabilidad

| Área | Estado | Trabajo previsto |
|---|---|---|
| `winit 0.30` | Compatible | Feature `android-native-activity`, `android_main` y `with_android_app`. |
| `glutin 0.32` + EGL | Compatible | Contexto GLES 2.0; ya existen las rutas `RawWindowHandle::AndroidNdk` y `RawDisplayHandle::Android` en glutin. |
| Renderer | Compatible en su mayoría | Los shaders usan el subconjunto GLSL 1.20/ES 1.00, pero hay que separar la cabecera `#version 120` y declarar precisión float. |
| `glow` | Compatible | Todas las funciones usadas existen en GLES 2.0 salvo el formato interno `RGBA8`, que hay que cambiar a `RGBA`. |
| Red UDP | Compatible | Permiso `INTERNET`; el transporte no cambia. |
| Lua (`mlua`, `vendored`) | Compatible con NDK | Compila Lua en C con el NDK; hay que verificar el cross-build y mantener los límites actuales. |
| Audio (`cpal 0.18`) | Compatible | Usa **solo AAudio** (no hay backend OpenSL); requiere API 26, que coincide con el minSdk elegido. |
| Música (`rodio`) | Compatible | Va sobre cpal; los assets hay que extraerlos del APK. |
| Ajustes y mods | **No compatible tal cual** | Android no permite escribir en el directorio de trabajo; usar `internal_data_path` y extraer assets. |
| Portapapeles (`arboard`) | Excluido en Android | Queda detrás de `cfg(not(target_os = "android"))`; la UI de texto usa un stub sin portapapeles. |
| Diálogos nativos (`rfd`) | **No aplica** | `rfd` solo se enlaza en Linux/Windows; el fallback actual ya registra el error y cierra. |
| `sysinfo` / F3 | Compatible | `sysinfo 0.40` tiene backend Android; la GPU puede salir N/D. No es bloqueante. |
| Entrada | **Pendiente** | No hay teclado/ratón; hace falta una capa táctil (joystick, look, botones). |
| Empaquetado | **Bloqueado** | Instalar SDK/NDK y `cargo-apk`; no hay toolchain local. |

## Decisiones

- **minSdk 26** (Android 8.0). Es el mínimo de `cpal` con AAudio y evita
  compatibilidad hacia atrás innecesaria.
- **NativeActivity**, sin Java ni Kotlin. Es lo que pide el plan y lo que
  `cargo-apk` soporta de forma nativa. GameActivity queda para más adelante si
  hace falta IME, texto o integración con Google Play Games.
- **GLES 2.0**, no GLES 3.x. El renderer ya evita VAOs, FBOs y
  `layout(location=)`; pedir GLES 2.0 maximiza compatibilidad y mantiene el
  mismo camino que OpenGL 2.1 de escritorio.
- **ABIs del primer corte**: `arm64-v8a` para dispositivo real y `x86_64` para
  emulador. `armeabi-v7a` se puede añadir después; no cambia el código.
- **cargo-apk** para el spike (menos piezas, sin Gradle). Si el proyecto crece
  o hace falta firmar releases con un flujo propio, se migra a Gradle +
  `cargo-ndk` sin tocar el código Rust.
- **Voz desactivada** en el primer APK. `RECORD_AUDIO` es un permiso peligroso
  que exige solicitud en runtime; se añadirá con una pantalla de permisos. El
  audio de salida (música) sí puede funcionar sin permiso.

## Estructura de build

`client/Cargo.toml` necesita un `cdylib` además del binario de escritorio:

```toml
[lib]
name = "sf_client"
crate-type = ["cdylib"]

[[bin]]
name = "sf-client"
path = "src/main.rs"

[target.'cfg(target_os = "android")'.dependencies]
android_logger = "0.15"
ndk = { version = "0.9", features = ["audio", "api-level-26"] }
```

`winit` debe activar `android-native-activity`. Como la feature es global para
el paquete, se puede poner en el workspace o en el `Cargo.toml` del cliente; en
escritorio no añade dependencias nativas porque las de Android son
target-specific.

Metadatos de `cargo-apk` (los nombres exactos pueden variar entre versiones;
verificar con `cargo apk build --help` y el README de la versión instalada):

```toml
[package.metadata.android]
package = "com.strikefire.game"
apk_name = "strike-fire"
build_targets = ["aarch64-linux-android", "x86_64-linux-android"]
assets = "android-assets"

[package.metadata.android.sdk]
min_sdk_version = 26
target_sdk_version = 34

[package.metadata.android.application]
label = "Strike Fire"
has_code = false
theme = "@android:style/Theme.DeviceDefault.NoActionBar.Fullscreen"

[package.metadata.android.application.activity]
orientation = "landscape"
launch_mode = "singleTop"
config_changes = "orientation|keyboardHidden|screenSize"
exported = true

[[package.metadata.android.uses_feature]]
opengles_version = [2, 0]
required = true

[[package.metadata.android.uses_permission]]
name = "android.permission.INTERNET"
```

`cargo-apk` toma el nombre del target `cdylib` (`sf_client`) para
`android.app.lib_name`; no hace falta llamar al `.so` `libmain.so`. El
manifiesto generado se puede comprobar con `aapt dump xmltree`.

`assets` acepta una sola carpeta. `aapt -A` copia su **contenido** a la raíz
de assets del APK, así que el árbol de staging debe reflejar las rutas de
ejecución:

```text
client/android-assets/
  assets/music/...     -> APK assets/assets/music/...
  mods/<mod>/...       -> APK assets/mods/<mod>/...
```

Un script de empaquetado crea `client/android-assets/{assets,mods}` copiando
`assets/` y `mods/` del repo. El cliente extrae esa carpeta al almacenamiento
interno conservando las rutas relativas (ver abajo). Si `assets/music` está
vacío, la música simplemente no suena; no es un error de empaquetado.

### Refactor mínimo de entrada

Hoy `client/src/main.rs` declara todos los módulos y crea el `EventLoop`. Para
Android hace falta un `lib.rs`:

```rust
// client/src/lib.rs
mod app;
mod chat;
// ... el resto de módulos

pub fn run(event_loop: winit::event_loop::EventLoop<()>, connect: Option<String>) {
    // creación de App, connect_to y event_loop.run_app
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let event_loop = winit::event_loop::EventLoop::builder()
        .with_android_app(app)
        .build()
        .expect("event loop de Android");
    run(event_loop, None);
}
```

`client/src/main.rs` queda como envoltorio de escritorio:

```rust
fn main() {
    init_logging();
    let event_loop = winit::event_loop::EventLoop::new().expect("event loop");
    sf_client::run(event_loop, parse_connect_arg());
}
```

La firma exacta de `android_main` la define `android-activity` 0.6; en Rust
2024 el atributo es `#[unsafe(no_mangle)]`. No se debe depender directamente de
`android-activity`: winit lo reexporta y así se evita el conflicto de versiones.

## Ciclo de vida

`winit` llama a `resumed` y `suspended` en Android. El código actual crea
`GlWindow` en `resumed` y no lo destruye al suspender, así que hay que cambiar:

- En `suspended`:
  - soltar `renderer`, `gl_window`, texturas y cualquier recurso GL;
  - pausar música y streams de voz;
  - guardar `settings.json`;
  - dejar de pedir `request_redraw`.
- En `resumed`:
  - volver a crear `GlWindow` y `Renderer` (los recursos GL no sobreviven a la
    pérdida de superficie);
  - recargar el mundo y la piel activa;
  - reanudar el audio y pedir un redraw.
- `resumed` ya no puede salir antes de tiempo solo porque `gl_window` exista:
  debe comprobar si el estado es válido o si se acaba de recuperar.
- `GlWindow` debe destruir la superficie **antes** que la ventana y el
  contexto. Hoy el orden de campos es `window, gl, context, surface`, y Rust
  los suelta en ese orden. En Android eso puede destruir la ventana nativa con
  la superficie EGL aún viva. Solución: reordenar los campos
  (`surface, context, gl, window`) o implementar `Drop` explícito.
- `WindowEvent::Resized` con tamaño 0 (minimizado/rotación) no debe redimensionar
  la superficie; el código ya lo ignora.
- En Android conviene `ControlFlow::Wait` con `request_redraw` en
  `about_to_wait`, igual que ahora; si el compositor no entrega redraws,
  cambiar a `Poll` solo en Android.
- La actividad debe ser `singleTop`, `exported=true`, orientación landscape y
  `configChanges` para rotación/teclado; el manifiesto de arriba ya lo declara.

## OpenGL ES 2.0

### Contexto

En `client/src/platform/gl_window.rs`:

- En Android, pedir `ContextApi::Gles(Some(Version::new(2, 0)))`; en escritorio
  se mantiene `OpenGl(Some(Version::new(2, 1)))`. El fallback sin API explícita
  se conserva.
- `DisplayBuilder` no debe recibir `WindowAttributes` en Android antes de
  tiempo (la superficie aún no existe). Hay que usar la ruta de glutin-winit
  que crea la ventana después de encontrar la `Config`, o crear la ventana y
  llamar a `finalize_window`. El comentario de `glutin-winit` lo documenta
  explícitamente.
- El tamaño inicial de la superficie debe ser al menos 1×1; en Android
  `inner_size()` puede ser 0 hasta el primer `Resized`.
- No mostrar el diálogo de fallback software en Android: si GLES 2.0 no está,
  se registra el error y se cierra. El diálogo GTK/Win32 no existe allí.

### Shaders

Los shaders actuales empiezan por `#version 120`. GLSL ES 1.00 no acepta esa
versión y exige una precisión para `float` en el fragment shader. La solución
es no escribir la cabecera en cada constante:

- Quitar `#version 120` de `render/mod.rs`, `hud.rs`, `world.rs`, `player.rs`,
  `sky.rs`, `post.rs` y `platform/graphics.rs`.
- `Shader::new` antepone la cabecera según el perfil detectado una sola vez:
  - escritorio: `#version 120\n`;
  - GLES: `#version 100\n` y, solo en fragment shaders,
    `precision mediump float;\n`.
- Detectar el perfil con `GL_SHADING_LANGUAGE_VERSION` o `GL_VERSION` al crear
  el renderer. No hace falta un `cfg!` de compilación: el mismo binario puede
  usar el perfil que exponga el driver.
- Revisar que ningún shader use algo exclusivo de GLSL 1.20 que no esté en ES
  1.00. Hoy son `attribute`, `varying`, `texture2D`, `gl_FragColor`, `pow`,
  `mix` y `vec*`; todo existe en ES 1.00. No hay arrays, bucles dinámicos ni
  funciones de derivadas.
- `graphics::check` debe aceptar `OpenGL ES 2.0` o superior y compilar un shader
  de prueba ES (`#version 100` + precisión). En escritorio se mantiene la
  comprobación de GL 2.1/GLSL 1.20. `MIN_GLES = (2, 0)` y `MIN_GLSL_ES =
  (1, 0)`.

### Texturas y estado

- `glTexImage2D` con `internalformat = RGBA8` no es GLES 2.0. Cambiar
  `glow::RGBA8` por `glow::RGBA` en `client/src/render/texture.rs` y
  `client/src/render/skin/atlas.rs`. En OpenGL 2.1 también es válido y sigue
  dando 8 bits por canal.
- `generate_mipmap`, `NEAREST`, `CLAMP_TO_EDGE`, `REPEAT`, `scissor`,
  `depth_test`, `cull_face`, `blend_func` y `draw_arrays` son parte de GLES
  2.0.
- No hay `glPolygonMode` ni VAOs en el renderer actual.
- El framebuffer por defecto y el viewport se ajustan con el tamaño físico de
  la ventana; en Android usar `window.inner_size()` (píxeles) y no la densidad
  lógica.

### Escalado de UI

`ui_scale` se deriva del alto y ancho en píxeles. En un móvil de 2400×1080
dará 2× o más; hay que probar que el HUD, la tabla de TAB y los menús caben en
pantalla. El objetivo del spike es que el menú sea usable; los controles
táctiles llegan después.

## Sistema de archivos, assets y settings

Android no permite escribir en el directorio de trabajo. La solución de spike,
sin refactorizar todos los `Path::new("...")`:

1. Al arrancar, obtener `AndroidApp::internal_data_path()`. En una app normal
   ya apunta a `/data/user/0/<package>/files`, que existe y es escribible.
2. Hacer `set_current_dir` a esa carpeta antes de crear hilos o cargar ajustes.
3. Si es la primera ejecución o cambió la versión del APK, extraer del APK las
   entradas `assets/...` y `mods/...` conservando la ruta relativa. El resultado
   es `files/assets/music/...`, `files/mods/<mod>/...`, etc. Se usa
   `AssetManager` (`ndk`) y un marcador `.assets-version` con
   `CARGO_PKG_VERSION` o el versionCode.
4. A partir de ahí, `settings.json`, `assets/music/...` y `mods/` funcionan con
   las rutas relativas actuales. No se borran mods añadidos por el usuario; la
   extracción solo sobrescribe los archivos empaquetados.

Ventajas: el cambio queda concentrado en `platform` y no toca loader, música ni
ajustes. Limitaciones: los assets se duplican y no se actualizan solos al
actualizar el APK; una fase posterior debería introducir un `PlatformPaths`
con `assets_dir`, `mods_dir`, `settings_path` y lectura directa desde
`AssetManager` para música.

- `SF_MODS_DIR` puede apuntar a `files/mods` si se prefiere no depender del
  directorio de trabajo, pero con `set_current_dir` no es necesario.
- `sf-client.log` no es visible en Android; usar `android_logger` y `logcat`.
  El archivo local puede seguir escribiéndose para diagnóstico.
- Los diálogos de error gráfico no existen; el fallback es log + cierre.
- `arboard` no compila en Android. Hay que moverlo a
  `[target.'cfg(not(target_os = "android"))'.dependencies]` y dejar un stub en
  `ui::text` que devuelva `None` o ignore la copia. La UI puede ocultar los
  atajos de portapapeles en Android; el resto de la edición de texto sigue
  igual.
- `sysinfo` puede devolver GPU desconocida; F3 debe mostrar N/D sin romper.

## Entrada táctil (fase posterior al spike)

El spike puede llegar hasta menú y conexión sin controles completos. Para que
sea jugable:

- Mapear `Touch` de winit a un estado propio:
  - mitad izquierda: joystick virtual (adelante/strafe);
  - mitad derecha: arrastre para mirar;
  - botones superpuestos: saltar, agacharse, cuchillo, granada, disparar;
  - toque simple en menús: convertir a `CursorMoved` + `MouseInput` para
    reutilizar el hit-testing actual.
- `MouseMotion` relativo no existe en Android; el delta de cámara sale de
  `Touch::Moved`.
- Añadir una capa `client/src/platform/touch.rs` con la geometría de los
  controles y un test de conversión de coordenadas.
- Ajustar el HUD para botones de tamaño físico mínimo (48 dp) y no dibujar
  teclas de escritorio.
- La voz por PTT necesita un botón y el permiso `RECORD_AUDIO`; se deja para
  después.

## Empaquetado y ejecución

Prerrequisitos en la máquina de build:

```bash
# SDK de Android (cmdline-tools) + platform 34 + build-tools
# NDK r27 o superior
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.2.12479018"

rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-apk

# Emulador o dispositivo
adb devices
```

Build y ejecución:

```bash
cargo apk build --release -p sf-client
cargo apk run --release -p sf-client
```

Si el proyecto no tiene `rustup` en el PATH (como en este equipo), hay que
localizar el toolchain e instalar los targets con el `rustup` correspondiente.

Checklist del spike:

- [ ] El APK instala y arranca en un dispositivo API 26+ arm64.
- [ ] Arranca también en emulador x86_64.
- [ ] Contexto GLES 2.0 creado; todos los shaders compilan en el dispositivo.
- [ ] El menú se dibuja a tamaño correcto en landscape.
- [ ] Home → volver → Home → volver 10 veces sin crash, sin superficie negra
      y sin fugas evidentes.
- [ ] Rotación o cambio de configuración no rompe el contexto.
- [ ] `settings.json` persiste entre reinicios.
- [ ] Conexión UDP a un servidor dedicado en la LAN; el cliente recibe
      snapshots y aparece en TAB.
- [ ] Logs visibles en `adb logcat`.
- [ ] Build reproducible documentado.

## Riesgos y bloqueos

- **Toolchain ausente**: sin SDK/NDK no se puede compilar. Es el bloqueo
  actual; instalar el SDK/NDK ocupa varios GB y requiere aceptar licencias.
- **GLES 2.0 en drivers viejos**: algunos móviles antiguos anuncian GLES 2.0
  pero fallan con ciertas combinaciones de texturas; el shader de prueba y los
  logs de `graphics::check` ayudan a detectarlo.
- **Ciclo de vida**: es la parte más propensa a fallos. Un contexto GL creado
  antes de `resumed` o conservado tras `suspended` produce pantalla negra o
  crashes. Hay que probarlo en dispositivo real, no solo emulador.
- **Assets**: extraer en cada arranque es lento; hacerlo solo si cambia la
  versión del APK.
- **Audio**: AAudio requiere API 26; el primer stream puede tardar en abrir.
  Si falla, el juego debe seguir sin voz/música.
- **cargo-apk**: herramienta pequeña y con menos mantenimiento que Gradle. Para
  el spike es suficiente; para releases de tienda conviene Gradle.
- **Voz**: permiso runtime y posible eco; no forma parte del primer corte.

## Orden de implementación

1. Instalar SDK/NDK/targets y verificar `cargo apk build` con un `hello world`
   nativo; confirmar `adb devices`.
2. Refactor `lib.rs`/`main.rs`, `android_main`, logging y arranque del event
   loop. Objetivo: clear color en pantalla.
3. GLES 2.0: contexto, cabeceras de shader, `graphics::check`, `RGBA`, menú.
4. Ciclo de vida: suspender/reanudar, recrear GL, audio y settings.
5. Assets y rutas internas; mods y música.
6. Entrada táctil mínima y HUD adaptable.
7. APK release arm64/x86_64 y documentación de build.
