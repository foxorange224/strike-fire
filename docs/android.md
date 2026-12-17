# Android — spike técnico

Estado: **APK compilado, firmado y probado en un móvil arm64, con entrada
táctil**. El SDK, el NDK, los targets `*-linux-android` y `cargo-apk` están
instalados en el equipo de desarrollo; `cargo check` para Android y
`cargo apk build --release` terminan correctamente para `armeabi-v7a`,
`arm64-v8a` y `x86_64`. Se ha validado en un Redmi 8A (LMODroid 6.2 / API 35,
Adreno 505): arranque, extracción de assets, render del menú con GLES y
Home → volver, y en un Samsung Galaxy S4 GT-I9505 (Android 11 / API 30,
Adreno 320, **solo armeabi-v7a**): menú, partida a 60 FPS con overlay
táctil, chat con teclado en pantalla (escribir, ENVIAR, LISTO), botón VOZ,
zoom del mapa con dos dedos (pinch) y con los botones «Acercar/Alejar»,
y en un emulador x86_64 (API 35, GL software llvmpipe): instalación con
`primaryCpuAbi=x86_64`, arranque, extracción de assets y menú.

El código incluye: entrada `cdylib`/`android_main`, logging a logcat,
GLES 2.0, cabeceras de shader por perfil, ciclo de vida
`suspend`/`resume`, extracción de assets al almacenamiento interno, `arboard`
excluido, metadatos de `cargo-apk`, entrada táctil (joystick, mirada, botones
y menús), interfaz agrandada en táctil (escala continua, sin escalones, para
que un 1080p no quede con los mismos botones que un 720p) y teclado QWERTY
propio en pantalla (winit 0.30 no entrega IME en Android).

Objetivo del spike: demostrar que el cliente actual puede arrancar en Android
con **minSdk 26**, **NativeActivity**, ciclo de vida correcto y **OpenGL ES
2.0**, sin reescribir la lógica de juego ni el renderer. La jugabilidad táctil
completa y el chat de voz quedan fuera del primer corte.

## Resumen de viabilidad

| Área | Estado | Trabajo previsto |
|---|---|---|
| `winit 0.30` | Implementado | Feature `android-native-activity`, `android_main` y `with_android_app`. |
| `glutin 0.32` + EGL | Validado en arm64 | Contexto GLES 2.0 y ventana creada con `finalize_window` tras elegir la configuración; en el Redmi 8A el driver expone GLES 3.2 compatible. |
| Renderer | Implementado | Las fuentes no llevan `#version`; `Shader::new` antepone GLSL 120 de escritorio o GLSL ES 100 con precisión en fragmento. |
| `glow` | Implementado | `RGBA8` sustituido por `RGBA` en texturas y atlas. |
| Red UDP | Implementado | Permiso `INTERNET`; el transporte v6 no cambia. |
| Lua (`mlua`, `vendored`) | Compilado | Lua en C cross-compilado con el NDK r30 para las tres ABIs. |
| Audio (`cpal 0.18`) | Implementado sin validar | Usa **solo AAudio** (no hay backend OpenSL); requiere API 26, que coincide con el minSdk elegido. |
| Música (`rodio`) | Implementado sin validar | Va sobre cpal; los assets se extraen del APK. |
| Ajustes y mods | Implementado | `internal_data_path`, `set_current_dir` y extracción de `assets/` y `mods/` con manifiesto. |
| Portapapeles (`arboard`) | Excluido en Android | Queda detrás de `cfg(not(target_os = "android"))`; la UI de texto usa un stub sin portapapeles. |
| Diálogos nativos (`rfd`) | No aplica | `rfd` solo se enlaza en Linux/Windows; el fallback registra el error y cierra. |
| `sysinfo` / F3 | Implementado | En Android se usa `System::new()` y solo se refrescan CPU y memoria; `System::new_all()` escanea procesos con `kcmp`, que seccomp bloquea en Android (SIGSYS). |
| Entrada | **Implementado y validado en dispositivo** | `client/src/touch.rs` traduce `WindowEvent::Touch` a joystick, mirada, botones virtuales y puntero de menú; el overlay se dibuja en el HUD. Validado en Redmi y Galaxy S4 (incluido el pinch del mapa). |
| Empaquetado | **APK compilado y probado** | `strike-fire.apk` armv7/arm64/x86_64, firmado con clave de prueba; instalado en el Galaxy S4 (armv7), en el Redmi (arm64) y en el emulador (x86_64). |

## Decisiones

- **minSdk 26** (Android 8.0). Es el mínimo de `cpal` con AAudio y evita
  compatibilidad hacia atrás innecesaria.
- **NativeActivity**, sin Java ni Kotlin. Es lo que pide el plan y lo que
  `cargo-apk` soporta de forma nativa. GameActivity queda para más adelante si
  hace falta IME, texto o integración con Google Play Games.
- **GLES 2.0**, no GLES 3.x. El renderer ya evita VAOs, FBOs y
  `layout(location=)`; pedir GLES 2.0 maximiza compatibilidad y mantiene el
  mismo camino que OpenGL 2.1 de escritorio.
- **ABIs**: `armv7` (32 bits, móviles antiguos), `arm64-v8a` para dispositivo
  real y `x86_64` para emulador. La tercera ABI solo añade tiempo de build;
  no cambia el código.
- **cargo-apk** para el spike (menos piezas, sin Gradle). Si el proyecto crece
  o hace falta firmar releases con un flujo propio, se migra a Gradle +
  `cargo-ndk` sin tocar el código Rust.
- **Voz con permisos**: `RECORD_AUDIO` se declara en el manifiesto y se pide
  en runtime la primera vez que se activa la voz (`platform::android::
  ensure_record_audio`, con bandera para no repetir el diálogo). La
  comprobación forma parte de la clave de `VoiceChat::apply`, así que al
  conceder el permiso los streams se reconstruyen sin reiniciar. El audio de
  salida (música) no necesita permiso.
- **Almacenamiento compartido**: `MANAGE_EXTERNAL_STORAGE` (API 30+) o el
  permiso de almacenamiento tradicional (API 26–29). La app lee la raíz con
  JNI (`Environment.getExternalStorageDirectory`), crea `Strike Fire/mods` y
  la escanea junto a la carpeta interna. La pantalla MODS muestra un botón
  **Permisos** que abre el ajuste de Android cuando falta el acceso.
- **Modo inmersivo**: las barras de sistema se ocultan con
  `WindowInsetsController` (API 30+) o con los flags `SYSTEM_UI_FLAG_*`
  (API 26–29), y se reaplican al reanudar y al recuperar el foco. En Android
  la opción "Pantalla completa" de Ajustes no aparece.
- **Rich Presence de Discord**: solo en escritorio (`client/src/discord.rs`,
  con `discord-rich-presence` tras `cfg(not(target_os = "android"))`). La app
  de Discord en Android no expone IPC, así que en móvil `Presence` es un
  marcador de posición sin efectos; el resto del código compila igual.

## Estructura de build

`client/Cargo.toml` ya declara la biblioteca compartida además del binario de
escritorio:

```toml
[lib]
name = "sf_client"
crate-type = ["cdylib", "rlib"]

[target.'cfg(target_os = "android")'.dependencies]
android_logger = "0.15"
ndk = { version = "0.9", features = ["api-level-26"] }
```

`winit` activa `android-native-activity` desde el workspace. La feature es
global para el paquete, pero en escritorio no añade dependencias nativas porque
las de Android son target-specific.

Los metadatos de `cargo-apk` están en `client/Cargo.toml` (los nombres exactos
pueden variar entre versiones; verificar con `cargo apk build --help` y el
README de la versión instalada):

```toml
[package.metadata.android]
package = "com.strikefire.game"
apk_name = "strike-fire"
build_targets = [
    "aarch64-linux-android",
    "armv7-linux-androideabi",
    "x86_64-linux-android",
]
assets = "android-assets"
strip = "strip"

[package.metadata.android.sdk]
min_sdk_version = 26
target_sdk_version = 37

[package.metadata.android.application]
label = "Strike Fire"
has_code = false
theme = "@android:style/Theme.DeviceDefault.NoActionBar.Fullscreen"

[package.metadata.android.application.activity]
orientation = "landscape"
launch_mode = "singleTop"
config_changes = "orientation|keyboardHidden|screenSize|screenLayout|smallestScreenSize|uiMode"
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

`scripts/package-android-assets.sh` crea `client/android-assets/{assets,mods}`
copiando los árboles del repo y genera `manifest.txt` con las rutas relativas.
El cliente extrae esa carpeta al almacenamiento interno conservando las rutas
(ver abajo). Si `assets/music` está vacío, la música simplemente no suena; no
es un error de empaquetado.

### Entrada compartida

`client/src/lib.rs` contiene los módulos y `run`, común a escritorio y Android:

```rust
pub fn run(
    event_loop: winit::event_loop::EventLoop<()>,
    connect: Option<SocketAddr>,
) -> Result<(), winit::error::EventLoopError> {
    // App, connect_to y run_app
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    // android_logger + platform::android::init + EventLoopBuilder
    // .with_android_app(app) + run(event_loop, None)
}
```

`client/src/main.rs` queda como envoltorio de escritorio: interpreta
`--connect`, inicializa `env_logger` y llama a `sf_client::run`. En Android el
directorio interno y los assets se preparan **antes** de `App::new`, que ya
escanea `mods/` y carga `settings.json`.

La firma exacta de `android_main` la define `android-activity` 0.6; en Rust
2024 el atributo es `#[unsafe(no_mangle)]`. No se depende directamente de
`android-activity`: winit lo reexporta y así se evita el conflicto de versiones.

## Ciclo de vida

Implementado en `App::suspended`/`App::resumed`:

- En `suspended`:
  - se suelta `renderer` y después `gl_window`, que a su vez libera la
    superficie antes que el contexto y la ventana nativa;
  - música y voz cierran sus streams; `VoiceChat::suspend` olvida la
    configuración aplicada para reconstruirlos al volver;
  - se guarda `settings.json`;
  - se limpia `pending_resize`, la caché de vista previa y el último frame.
- En `resumed`:
  - se vuelve a crear `GlWindow` y `Renderer`, y se recarga la piel activa;
  - `music.play_base` reabre el audio de forma perezosa y `voice.apply`
    reconstruye los streams en el siguiente frame;
  - se pide redraw y se restaura el estado de pantalla completa/VSync de
    escritorio (en Android ambas llamadas son inocuas).
- Los campos de `GlWindow` están ordenados `surface, context, gl, window` para
  que EGL se destruya antes que la ventana nativa.
- `WindowEvent::Resized` con tamaño 0 se ignora.
- En Android el bucle usa `ControlFlow::Poll`; en escritorio se mantiene
  `Wait` con `request_redraw` en `about_to_wait`.
- La actividad es `singleTop`, `exported=true`, landscape y declara
  `configChanges` para rotación/teclado.

## OpenGL ES 2.0

### Contexto

Implementado en `client/src/platform/gl_window.rs`:

- En Android se pide `ContextApi::Gles(Some(Version::new(2, 0)))`; en
  escritorio se mantiene `OpenGl(Some(Version::new(2, 1)))`. El fallback sin
  API explícita se conserva.
- En Android `DisplayBuilder` busca la `Config` sin `WindowAttributes` y la
  ventana se crea después con `finalize_window`. En escritorio se mantiene la
  ruta que necesita WGL.
- `Window::inner_size()` puede ser 0 hasta el primer `Resized`; el renderer
  ignora esos eventos y no divide por el tamaño.
- El diálogo de fallback software solo existe en Linux/Windows. En Android un
  fallo de GLES se registra y cierra la actividad.

### Shaders

Las fuentes ya no llevan `#version`. `render::gl::Shader::new` detecta
`GL_VERSION` y antepone:

- escritorio: `#version 120\n`;
- GLES: `#version 100\n` y, solo en fragment shaders,
  `precision mediump float;\n`.

La detección es por contexto, no por `cfg!`: el mismo código puede usar el
perfil que exponga el driver. Los shaders usan solo `attribute`, `varying`,
`texture2D`, `gl_FragColor`, `pow`, `mix` y `vec*`; todo existe en GLSL ES
1.00 y no hay arrays, bucles dinámicos ni derivadas.

`graphics::check` acepta `OpenGL ES 2.0` o superior y compila un shader de
prueba ES (`#version 100` + precisión). En escritorio mantiene la comprobación
de GL 2.1/GLSL 1.20. `MIN_GLES = (2, 0)` y `MIN_GLSL_ES = (1, 0)`; hay tests
para el parser de ambos perfiles.

### Texturas y estado

- `glTexImage2D` usa `internalformat = RGBA` en `client/src/render/texture.rs`
  y `client/src/render/skin/atlas.rs`. `RGBA8` no es GLES 2.0; `RGBA` es
  válido en ambos perfiles y sigue dando 8 bits por canal.
- `generate_mipmap`, `NEAREST`, `CLAMP_TO_EDGE`, `REPEAT`, `scissor`,
  `depth_test`, `cull_face`, `blend_func` y `draw_arrays` son parte de GLES
  2.0.
- No hay `glPolygonMode` ni VAOs en el renderer actual.
- El framebuffer por defecto y el viewport se ajustan con el tamaño físico de
  la ventana; en Android usar `window.inner_size()` (píxeles) y no la densidad
  lógica.

### Escalado de UI

`ui_scale` (y `Hud::begin`, que debe coincidir) se deriva del alto y ancho en
píxeles: base de 1× a 3× —entera en escritorio, **continua en Android**
(`ui_scale_base`)— y en Android se multiplica por `hud::TOUCH_UI_MUL = 1,5`.

El redondeo a escalón entero era un problema real en móvil: 1080×1920 da
1,42 y 720×1520 da 0,95, y al redondear **ambos caían en 1×**. Un botón de
108 px son ~10 mm en el Redmi (6,2") pero ~6,4 mm en el Galaxy S4 (5,1"), el
mismo número de píxeles sobre muchos más píxeles por pulgada: el usuario lo
reportó como controles «pequeñísimos». Con la base continua el S4 pasa a
2,13× (botones ~40 % mayores) y el Redmi se queda en 1,5×, sin cambios. En
escritorio nada cambia: la escala sigue siendo un entero con
`cfg!(target_os = "android")`, para no alterar el aspecto ya validado.

El texto no usa esa escala directamente: `hud::text_scale_from` devuelve un
tamaño entero de glifo (2 px en escritorio; 3 px en táctil a 1.5×, tope 3),
de modo que la fuente pixel-art no se dibuja a medios píxeles. Todo lo demás
(barra de vida, minimapa, botones, paneles) usa la escala de layout y se
redondea al dibujar.

Comprobado a 1520×720 (Redmi 8A en horizontal): el menú principal con sus
cinco botones, Ajustes con sus dos columnas, la pausa y el HUD de juego caben
sin solapes. La tabla de TAB usa su propia fuente más pequeña
(`row_px = px * 0.8`) y también cabe. Y a 1920×1080 (Galaxy S4) con la escala
nueva de 2,13×: el menú principal sigue cabiendo sin desbordes y los botones
del HUD y el joystick crecen un ~40 % (test
`la_escala_de_ui_crece_con_la_pantalla`).

## Sistema de archivos, assets y settings

Android no permite escribir en el directorio de trabajo. Implementado en
`client/src/platform/android.rs`, sin refactorizar todos los
`Path::new("...")`:

1. Al arrancar, `AndroidApp::internal_data_path()` apunta a
   `/data/user/0/<package>/files`; se crea si hace falta.
2. Se hace `set_current_dir` a esa carpeta antes de crear hilos o cargar
   ajustes.
3. Si es la primera ejecución o cambió el manifiesto, se lee `manifest.txt` del
   APK y se copian las entradas `assets/...` y `mods/...` conservando la ruta
   relativa. El resultado es `files/assets/music/...`,
   `files/mods/<mod>/...`, etc.
4. `.assets-version` guarda `CARGO_PKG_VERSION` y un hash FNV-1a del
   manifiesto. Si coincide, no se vuelve a extraer.
5. A partir de ahí, `settings.json`, `assets/music/...` y `mods/` funcionan con
   las rutas relativas actuales. No se borran mods añadidos por el usuario; la
   extracción solo sobrescribe los archivos empaquetados.

Ventajas: el cambio queda concentrado en `platform` y no toca loader, música ni
ajustes. Limitaciones: los assets se duplican; una fase posterior debería
introducir un `PlatformPaths` con `assets_dir`, `mods_dir`, `settings_path` y
lectura directa desde `AssetManager` para música.

- `SF_MODS_DIR` puede apuntar a `files/mods` si se prefiere no depender del
  directorio de trabajo, pero con `set_current_dir` no es necesario.
- En Android no se inicializa `env_logger`; los logs van a logcat con
  `adb logcat -s sf-client`.
- Los diálogos de error gráfico no existen; el fallback es log + cierre.
- `arboard` está en `[target.'cfg(not(target_os = "android"))'.dependencies]`;
  el portapapeles de `ui::text` queda como no-op en Android.
- `sysinfo` puede devolver GPU desconocida; F3 debe mostrar N/D sin romper.

## Ajustes y controles

`client/src/settings.rs` es la única fuente de verdad de los ajustes, con
`SettingsCategory::ALL` de seis categorías: General, Vídeo, Audio, Voz,
Controles táctiles y Controles físicos.

- **General**: nombre de jugador y el interruptor del panel F3
  (`Settings.debug_panel`). El estado vive solo ahí: la tecla F3, el menú y
  el botón táctil leen y escriben el mismo campo, y F3 en teclado alterna sin
  tocar el disco (`settings::save` hace `fsync` y no conviene llamarlo por
  frame).
- **Vídeo**: en Android no aparece "Pantalla completa" (la ventana ya es
  inmersiva y edge-to-edge); el resto de filas se generan con `#[cfg]`.
- **Controles físicos**: sensibilidad del ratón más las teclas reasignables
  (`BindAction::ALL`), con el índice desplazado por `base` para que la
  selección por teclado no se salga de las filas. Un pie muestra
  `Mando: <nombre>` o `Mando: no conectado`.
- **Controles táctiles**: la fila "Editor de controles táctiles" abre
  `MenuScreen::TouchEditor`.

### Editor visual de controles táctiles

Mismo patrón que el editor del minimapa (`MinimapEditorState` →
`TouchEditorState`): el borrador se parte de los ajustes guardados al abrir y
solo se escribe en `Settings` al pulsar Aplicar, que además guarda en disco.

- `TouchSettings` (serializado en `settings.json`, con `#[serde(default)]`):
  `size` global (0.6..1.6), `buttons: HashMap<TouchButton, TouchButtonCfg>` y
  `joy`, cada uno con `dx/dy` **normalizados al ancho/alto de pantalla** (así
  sobreviven a cambios de resolución) y `visible`. `validate()` recorta
  valores no finitos al cargar; una entrada idéntica al predeterminado se
  elimina para no ensuciar el JSON.
- `TouchLayout::with_settings` aplica los ajustes; `TouchLayout::new` es la
  geometría por defecto (solo en tests) y la referencia sobre la que el
  editor mide los `dx/dy`. El joystick oculto deja radio 0: su zona deja de
  capturar el dedo y la cámara gira en su lugar.
- `draw_touch_editor` dibuja la pantalla real en miniatura dentro de un
  lienzo, para que la lista y los paneles no tapen los controles de la
  derecha; el arrastre se convierte en desplazamientos normalizados. Lista
  lateral con visibilidad por control, slider de tamaño global y botones
  Aplicar / Restaurar / Salir.
- `TouchButton::Camera` (F5) y `TouchButton::Debug` (F3) comparten acciones
  con el teclado vía `touch_action`; `cycle_view` es el recorrido de la
  vista usado por tecla y por botón.

### Mandos de juego (escritorio)

`client/src/gamepad.rs` con **gilrs**, añadido en
`[target.'cfg(not(target_os = "android"))'.dependencies]`: winit 0.30 no
entrega ejes ni botones de mando a la aplicación en Android, así que allí el
módulo compila vacío y el resto del código no lleva `#[cfg]`.

- Muestreo una vez por frame en `render_frame`, antes de construir la
  intención y de aplicar la mirada: `poll(dt)` drena la cola de eventos de
  gilrs (si no, sus estados no se actualizan), aplica zona muerta con
  reescalado y acumula el delta del stick derecho en píxeles equivalentes de
  ratón, que entra por `Camera::look_delta` con la misma sensibilidad que el
  ratón.
- Stick izquierdo + cruceta → `move_axis`, sumado al teclado y al joystick
  táctil y acotado a ±1 en `build_input`; botones mantendidos (A/B/LB) →
  `is_held`, igual que los táctiles.
- Los bordes de pulsación (golpe, granada, pausa, mapa, vista, panel) se
  convierten en acciones con `touch_action`, así que el mando y los botones
  táctiles no pueden divergir.
- Mapeo estándar documentado en la cabecera del módulo.

## Entrada táctil

Implementada en `client/src/touch.rs` (estado, geometría y tests) y
`client/src/app.rs` (`WindowEvent::Touch`). El módulo no conoce winit ni
OpenGL: recibe píxeles y devuelve ejes, botones y toques clasificados; la app
decide y el renderer dibuja con el mismo `TouchLayout`, así que el hit-test y
lo que se ve nunca se desincronizan.

- **Partida**: el joystick vive en el cuadrante inferior izquierdo (origen
  dinámico donde se apoya el dedo, eje acotado al radio); el resto de la
  pantalla gira la cámara con `Camera::look_delta`, acumulado una vez por
  frame y con `sensibilidad * 1.8`. Los botones virtuales son SALTO,
  AGACHAR, ESGRINT y VOZ (mantenidos) y GOLPE, GRANADA, PAUSA, MAPA, VISTA,
  F3 y CHAT (de un toque). Varios dedos conviven: joystick + mirada + botón
  a la vez.
- **Teclado en pantalla** (`client/src/keyboard.rs`): winit 0.30 en Android
  no entrega el texto del IME del sistema —el backend nativo no implementa
  `InputConnection`, así que `set_ime_allowed` solo mostraría el teclado sin
  que llegue ni `Ime::Commit` ni teclas con carácter—. En su lugar hay un
  QWERTY propio de 5 filas (MAYÚS, acento `´`+vocal → á/é/í/ó/ú/ñ, BORRAR,
  ESPACIO, ENVIAR/LISTO y CERRAR), con geometría pura que el renderer
  dibuja y la app pulsa con el mismo cálculo (patrón `TouchLayout`). El
  teclado se dibuja el último, el chat se apoya sobre su borde superior y
  MAYÚS/acentos se reinician en cuanto se oculta. ENVIAR envía el chat y
  CERRAR lo cierra; en campos de menú ambas solo ocultan el teclado.
- **Zoom con dos dedos**: sobre el mapa, la variación de la distancia entre
  los dos dedos escala `map_zoom` (1x..4x, igual que la rueda) y mientras
  hay dos dedos no se arrastra el mapa.
- **Menús, pausa, mapa y chat**: un solo dedo hace de ratón. El clic se
  resuelve al soltar si el dedo no se movió más de 16 px; por encima es un
  arrastre y desplaza Ajustes/MODS/APARIENCIA/chat con el mismo sentido que
  la rueda. El mapa, el editor del minimapa, los sliders de Ajustes y las
  vistas previas 3D arrancan el arrastre al pulsar (como el ratón) y por eso
  consumen el toque sin volver a pulsar al soltar.
- **Muerte**: un toque limpio revive, igual que cualquier tecla tras la
  protección de 0,5 s.
- **Foco perdido** (`Focused(false)`): se sueltan todos los dedos, igual que
  se limpian las teclas, para que el joystick no siga andando solo.
- **Escritorio intacto**: sin eventos `Touch` nada cambia; el overlay solo se
  dibuja si ha llegado algún toque y se está jugando. `grab_cursor` sigue
  sin hacerse en Android, así que el camino de ratón (`grabbed`) no se toca.
- `MouseMotion` relativo no existe en Android; el delta de cámara sale de
  `Touch::Moved`, como aquí.

Pendiente de esta fase:

- Validado en el Redmi 8A (2026-12): menú, Ajustes con sus seis categorías,
  editor táctil, inicio de partida, joystick + mirada + botones, pausa,
  muerte/respawn y Home → volver (varios ciclos, sin pantalla negra).
- Validado en el Samsung Galaxy S4 armv7 (2026-12, Android 11 / API 30,
  Adreno 320): chat → teclado en pantalla (escribir «hola», ENVIAR publica
  «<Jugador> hola»), campo **Nombre** del menú → teclado con **LISTO** (el
  fix de `render_menu`), botón **VOZ** (se resalta en azul manteniéndolo) y
  overlay completo a 60 FPS.
- Validado en el Samsung (2026-12): **zoom con dos dedos** en el mapa (el
  pinch del usuario cambió `X1.0` al separar y al juntar) y «Acercar +»
  hasta `X1.6`. Con este bloque la escala de UI pasó de 1,5× a 2,13× en
  1080p y el mapa dejó de quedarse en el 58 % de la altura: botones ~40 %
  más grandes y mapa a pantalla completa, sin desbordes en el menú.
  (`adb input` solo mueve un puntero, el gesto tiene que ser real.)

## Servidor embebido

En Android no existe el binario `sf-server`: no hay dónde colocarlo ni cómo
lanzarlo. Por eso `sf-server` es ahora **librería + binario** (`server/src/lib.rs`
publica `net`, `session` y `sim`; `main.rs` solo resuelve los argumentos) y el
cliente lo empaqueta como dependencia de Android, ejecutando
`sim::run_with_control` en un hilo propio desde `start_server`.

- **Parada**: `ServerControl` lleva una bandera `Arc<AtomicBool>` que el bucle
  comprueba en cada tick. `shutdown_server` la levanta y hace `join` del hilo,
  así se libera el puerto 27015 antes de crear otro servidor o de salir.
  `ServerControl::clone` comparte la misma bandera.
- **Reinicio**: el comando `/restart` devuelve `RunOutcome::Restart`, que en
  proceso no puede usar `exec`; el hilo simplemente vuelve a entrar en el bucle
  con los mismos argumentos.
- **Puerto**: `NetHandle` ahora tiene `Drop` que detiene su hilo receptor.
  Sin esto, al reiniciar en el mismo proceso el clonado del `UdpSocket`
  mantendría el puerto ocupado y el nuevo `bind` fallaría.
- **Mods**: el servidor carga los mismos mods que el cliente (carpeta interna
  extraída del APK) más la compartida `Strike Fire/mods`, pasada por
  `ServerControl::with_mods_dir`.
- El arranque sigue siendo idéntico al de escritorio: `Crear servidor` hace
  bind en `0.0.0.0:27015` y el cliente se conecta a `127.0.0.1:27015`.

## Empaquetado y ejecución

Prerrequisitos en la máquina de build:

```bash
# SDK de Android + platform 37 + build-tools
# NDK r27 o superior (probado con r30)
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.2.12479018"

rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-apk

# Emulador o dispositivo
adb devices
```

Emulador x86_64 (probado con la imagen `system-images;android-35;google_apis;x86_64`
y el emulador 37.1.11 descargados a mano, sin `sdkmanager`):

- El AVD se crea a mano si `avdmanager` se niega (exige los `package.xml` de
  un `sdkmanager` intacto): un `.ini` en `~/.android/avd/` y un `config.ini`
  con `image.sysdir.1=system-images/android-35/google_apis/x86_64/`.
- El emulador 37 «trampolina» a un binario legacy inexistente si el SDK no
  está instalado por `sdkmanager`: `AEMU_NO_TRAMPOLINE=1` lo evita.
- `platforms` debe contener un enlace `android-37` → `android-37.2`
  (`cargo-apk` solo entiende números) y `system-images` debe apuntar a la
  imagen; con el SDK montado bajo `/tmp`, esos enlaces se pierden en cada
  reinicio del sistema (la keystore ya vive en `~/.android` y no se toca).
  Reconstruirlos es instantáneo:

  ```bash
  SDK=/tmp/opencode/android-sdk; mkdir -p $SDK/platforms
  for d in add-ons build-tools ndk platform-tools tools; do
    ln -sfn "/opt/android-sdk/$d" "$SDK/$d"
  done
  ln -sfn /opt/android-sdk/platforms/android-37.2 $SDK/platforms/android-37
  ln -sfn ~/.cache/sf-android-sdk/emulator $SDK/emulator
  ln -sfn ~/.cache/sf-android-sdk/system-images $SDK/system-images
  ```
- `screencap` falla con permisos en `/sdcard`: usar `/data/local/tmp/`.
- Con 3,7 GiB de RAM el emulador + swiftshader + el juego no caben: el
  Android interno empieza a matar procesos. Es una limitación de la máquina
  de desarrollo, no del juego.

Build y ejecución:

```bash
scripts/package-android-assets.sh
cargo apk build --release --lib -p sf-client
cargo apk run --release --lib -p sf-client   # dispositivo o emulador
```

`--lib` es necesario porque el paquete tiene a la vez el binario de escritorio
y la `cdylib`; sin él, `cargo-apk` elige el binario y falla con
`Bin is not compatible with Cdylib`.

El perfil `release` exige una keystore. No se versiona ninguna: se puede
declarar en `[package.metadata.android.signing.release]` o pasar por entorno:

```bash
export CARGO_APK_RELEASE_KEYSTORE="$HOME/.android/strike-fire-release.jks"
export CARGO_APK_RELEASE_KEYSTORE_PASSWORD="..."
cargo apk build --release --lib -p sf-client
```

En Arch/chaotic-aur, `android-platform` instala `platforms/android-37.2`.
`cargo-apk` solo entiende nombres numéricos (`android-37`), así que hay que
crear un enlace `platforms/android-37 -> android-37.2` o apuntar
`ANDROID_HOME` a un SDK con el nombre esperado. El APK resultante queda en
`target/release/apk/strike-fire.apk`.

Si el proyecto no tiene `rustup` en el PATH (como en este equipo), hay que
localizar el toolchain (`~/.cargo/bin/rustup`) e instalar los targets con ese
binario. En este equipo el APK se compiló y verificó con `aapt`/`apksigner`, y
se probó en un Redmi 8A arm64 (API 35).

Estado del código:

- [x] `lib.rs` + `android_main`, logging a logcat y arranque del event loop.
- [x] Contexto GLES 2.0, cabeceras de shader por perfil, `graphics::check` ES
      y texturas `RGBA`.
- [x] `suspended`/`resumed` con recreación de GL, audio y ajustes.
- [x] Extracción de assets/mods al almacenamiento interno y settings relativos.
- [x] `arboard` excluido y metadatos de `cargo-apk` + script de assets.
- [x] `cargo check --target x86_64-linux-android` sin warnings.
- [x] `cargo apk build --release --lib` para armv7, arm64 y x86_64; `aapt`
      confirma minSdk 26, target 37, GLES 2.0, NativeActivity y permiso
      `INTERNET`.
- [x] Arranque y menú renderizado en Redmi 8A arm64 (API 35, Adreno 505).
- [x] Extracción de assets en el primer arranque y persistencia tras `pm clear`.
- [x] Home → volver: se libera el contexto y se recrea GL sin cerrar el proceso.

Checklist del spike en dispositivo:

- [x] El APK instala y arranca en un dispositivo API 26+ arm64.
- [x] Arranca también en emulador x86_64 (API 35, GL software llvmpipe;
      instalado con `primaryCpuAbi=x86_64`). La partida en el emulador no se
      llegó a probar: con 3,7 GiB de RAM el propio Android del emulador
      empezó a matar procesos.
- [x] Contexto GLES 2.0 creado; todos los shaders compilan en el dispositivo.
- [x] El menú se dibuja a tamaño correcto en landscape.
- [x] Home → volver → Home → volver varias veces sin crash, sin superficie
      negra y sin fugas evidentes (varios ciclos durante la validación del
      2026-12, mismo PID de proceso y sin pantalla negra).
- [ ] Rotación o cambio de configuración no rompe el contexto.
- [x] `settings.json` persiste entre reinicios (cambiado el interruptor F3,
      `force-stop`, relaunch y sigue igual).
- [x] Conexión UDP en la LAN: otro cliente (192.168.0.102) se unió al
      servidor embebido del móvil, recibió snapshots y jugó.
- [x] Descubrimiento por broadcast desde el móvil: la lista «LAN» ve el
      servidor de la PC («LAN-Test») y une; `discover_lan` ahora registra
      bind, datagramas y errores en `logcat`.
- [x] Logs visibles en `adb logcat` (tag `sf-client`).
- [x] Build reproducible documentado.

## Riesgos y bloqueos

- **Validación en dos dispositivos y un emulador**: Redmi 8A arm64
  (LMODroid 6.2 / API 35, Adreno 505), Samsung Galaxy S4 armv7 (Android 11 /
  API 30, Adreno 320) y emulador x86_64 (API 35, GL software llvmpipe, hasta
  el menú). Faltan otros drivers GLES reales; el ciclo de vida repetido y la
  rotación tampoco se han estresado.
- **Arranque con la pantalla apagada**: si la actividad se crea estando el
  display en `Dozing` (p. ej. lanzada por `adb` con el móvil bloqueado), el
  juego queda en negro para siempre: no llega el log de GL ni ningún error,
  el hilo `android_main` se queda en el bucle `Poll` al 100 % de CPU y ni
  encender la pantalla ni un ciclo Home → volver lo recuperan (hay que
  `force-stop` y relanzar con la pantalla encendida). Los arranques normales,
  con el display activo, no fallan. Diagnosticarlo de raíz exigiría un
  backtrace nativo (root) o más logs alrededor de `App::new`/`resumed`.
- **Syscalls bloqueadas por seccomp**: `sysinfo::System::new_all()` usa `kcmp`
  para escanear procesos y Android lo mata con SIGSYS; no volver a usarlo en
  Android (ya corregido en `system.rs`).
- **GLES 2.0 en drivers viejos**: algunos móviles antiguos anuncian GLES 2.0
  pero fallan con ciertas combinaciones de texturas; el shader de prueba y los
  logs de `graphics::check` ayudan a detectarlo.
- **Ciclo de vida**: es la parte más propensa a fallos. Un contexto GL creado
  antes de `resumed` o conservado tras `suspended` produce pantalla negra o
  crashes. Hay que probarlo en dispositivo real, no solo emulador.
- **Assets**: extraer es lento; el marcador con versión y hash del manifiesto
  evita repetirlo si el APK no cambió.
- **Audio**: AAudio requiere API 26; el primer stream puede tardar en abrir.
  Si falla, el juego debe seguir sin voz/música.
- **cargo-apk**: herramienta pequeña y con menos mantenimiento que Gradle. Para
  el spike es suficiente; para releases de tienda conviene Gradle.
- **Firma**: el APK validado usa una clave de prueba autofirmada, guardada en
  `$HOME/.android/strike-fire-release.jks` (fuera del repositorio y de
  `/tmp`, que se vacía al reiniciar: una primera clave vivió allí y se perdió
  con un reinicio del sistema). Si la keystore se pierde, el siguiente APK no
  puede sobrescribir el instalado (`INSTALL_FAILED_UPDATE_INCOMPATIBLE`) y hay
  que desinstalar, perdiendo los ajustes del jugador: conviene hacer copia de
  seguridad de esa ruta.
- **Voz**: permiso runtime resuelto y concedido en el Redmi 8A; queda el eco y
  un botón táctil de PTT.

## Orden de implementación

1. ~~Refactor `lib.rs`/`main.rs`, `android_main`, logging y arranque del event
   loop.~~ Hecho.
2. ~~GLES 2.0: contexto, cabeceras de shader, `graphics::check`, `RGBA`,
   menú.~~ Hecho; validado en el Redmi 8A.
3. ~~Ciclo de vida: suspender/reanudar, recrear GL, audio y settings.~~ Hecho
   y probado un ciclo Home → volver.
4. ~~Assets y rutas internas; mods y música.~~ Hecho; la extracción se probó
   desde cero con `pm clear`; el audio queda por validar.
5. ~~Instalar SDK/NDK/targets y ejecutar `scripts/package-android-assets.sh` +
   `cargo apk build`.~~ Hecho y ejecutado en un móvil arm64 y en el
   emulador x86_64.
6. ~~Entrada táctil mínima y HUD adaptable.~~ Hecho: `client/src/touch.rs`
   con joystick, mirada, botones y menús, y UI ×1,5 (Redmi) a ×2,13 (Galaxy
   S4, escala continua) en táctil; validado en los dos.
7. APK release armv7/arm64/x86_64 y documentación de build reproducible. El
   APK release firmado se genera con la keystore de `$HOME/.android` y se ha
   instalado en el Redmi, en el Samsung y en el emulador x86_64; falta la
   keystore definitiva de distribución.
8. ~~Categorías de ajustes, interruptor F3 en General y «Pantalla completa»
   oculta en Android.~~ Hecho.
9. ~~Editor visual de controles táctiles, botones táctiles de cámara (F5) y
   de panel (F3).~~ Hecho y corregido tras probarlo en el dispositivo: la
   lista de visibilidad salía tapada por el fondo y las etiquetas de la
   vista previa desbordaban sus botones.
10. ~~Mandos de juego con gilrs en escritorio.~~ Hecho; en Android el mando
    queda limitado a D-pad y teclas (winit 0.30 no entrega ejes/botones).
11. ~~Pantalla de carga por etapas al arrancar y al unirse.~~ Hecho y
    validado en el Redmi: Mapa → Texturas → Scripts al arrancar, y
    «Conectando…/Cargando mapa…» al unirse.
12. ~~Servidor empaquetado en el APK (librería + hilo propio).~~ Hecho y
    validado: «Crear servidor» arranca en el móvil, escucha en 27015 y otro
    cliente se une por la LAN.
13. ~~Permisos de micrófono y de acceso total a archivos.~~ Hecho y
    concedidos en el dispositivo (el segundo desde Mods → Permisos).
14. ~~Zoom con dos dedos, teclado en pantalla, botones CHAT/VOZ, emulador
    x86_64.~~ Validado en el Samsung armv7 (2026-12): chat con teclado,
    ENVIAR/LISTO y VOZ, y pinch + botones de zoom en el mapa; y en el
    emulador x86_64: instalación, arranque y menú.
15. Pendiente: keystore de producción (la de `~/.android` es de prueba) y
    la Redmi 8A con el APK nuevo (firma cambiada: hay que desinstalar).
