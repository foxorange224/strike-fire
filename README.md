# Strike Fire

FPS 3D *pixel art* (arena / tactical sencillo) en Rust, con cliente y servidor
separados. Render OpenGL 2.1 (`GL_NEAREST`, GLSL 120) en escritorio y OpenGL
ES 2.0 (GLSL ES 100) en Android.

## Estado

| Fase | Estado |
|---|---|
| **Paso 0** — workspace, física de constantes, reloj de tick fijo | ✅ |
| **Paso 1** — ventana + OpenGL + crosshair + FPS | ✅ |
| **Paso 2** — cielo degradado, piso cuadriculado, cámara, mapa de prueba | ✅ |
| **Paso 3** — física estilo Minecraft, colisiones, sneak, deslizamiento | ✅ |
| **Paso 4** — modelo con skin 64×64, mano en 1ª persona, cámara F5 | ✅ |
| **Paso 5** — servidor autoritativo UDP, snapshots, melee, granadas, respawn | ✅ |
| **Paso 6** — LAN, ajustes/rebindings, AO, sombras blob, build Windows | ✅ |
| **Paso 7** — nombres, flags de movimiento, HUD responsivo, TAB, menú 3D, cine, minimapa/mapa, muerte | ✅ |
| **Chat estilo Minecraft** (T, historial con desvanecimiento, scroll, TAB, comandos, avisos de conexión) | ✅ |
| **Texto enriquecido** (cursor parpadeante, selección, portapapeles, Ctrl+A/C/V/X) en todos los campos | ✅ |
| **Ajustes/Controles** (dos columnas, panel desplazable, sliders arrastrables) | ✅ |
| **Chat de voz** (captura, remuestreo, PTT/umbral/mic abierto, reproducción posicional) | ✅ |
| **Scripts Lua** (intérprete `mlua`, puente `print`/`sf.log`, errores en rojo) | ✅ |
| **Combate por zonas** (cabeza/torso/brazos/piernas, cooldown y ragdoll visual) | ✅ |
| **TDM y servidor dedicado** (equipos equilibrados, sin fuego amigo, `--dedicated`) | ✅ |
| **Mods Lua puros** (manifiesto `mod.lua`, texturas por clave, `SF_MODS_DIR`) | ✅ |
| **Netcode v6** (inputs con `seq`/ack, snapshots a 30 Hz, interpolación, revisión y resync del mundo) | ✅ |
| **Rich Presence de Discord** (pantalla, partida, mapa, grupo, cronómetro) | ✅ |
| **Android** (NativeActivity, ciclo de vida, GLES 2.0, assets internos, entrada táctil, UI ×1,5–2,13) | 🟡 APK armv7/arm64/x86_64 firmado; táctil validado en Redmi 8A (arm64) y Galaxy S4 (armv7), incluido el zoom del mapa; emulador x86_64 hasta el menú |

## Próximo bloque

El APK Android compila (armv7/arm64/x86_64), está firmado y ya se ha probado
en un Redmi 8A (LMODroid 6.2 / API 35, Adreno 505) y en un Galaxy S4
GT-I9505 (Android 11 / API 30, Adreno 320, solo armeabi-v7a): arrancan,
extraen los assets, dibujan el menú con GLES, sobreviven a Home → volver y
la entrada táctil está validada (joystick, mirada, botones, menús con
clic/arrastre, editor de controles, carga por etapas, servidor embebido y
permisos). El bloque del teclado en pantalla y los botones CHAT y VOZ
también está validado en el Galaxy S4: escribir «hola» y ENVIAR en el chat,
teclado con LISTO en los campos del menú y VOZ mantenido (azul). También en
el Galaxy S4 está validado el zoom del mapa (pinch de dos dedos, comprobado
por el usuario, y botones «Acercar/Alejar»), junto a un fix de escala: la UI
se redondeaba a escalones enteros y en 1080p salía tan pequeña como en 720p
(ahora escala continua en Android, +42 % de botones, y el mapa llena la
pantalla; escritorio y Redmi intactos). El emulador
x86_64 (API 35, GL software) también instala y arranca el APK con
`primaryCpuAbi=x86_64` y dibuja el menú; la partida en el emulador no llega
a probarse porque la máquina de desarrollo (3,7 GiB) se queda sin RAM. En
escritorio, este bloque reencuadra la tabla de `Tab` (cabeceras y valores en
sus columnas y, sin equipos, sin columna Equipo: desaparece «FFA») y manda
los avisos de conexión/desconexión al chat, dejando la esquina superior
izquierda solo con los FPS y la latencia; validado con dos clientes en
displays Xvfb: «Jugador2 se ha conectado» y «se ha desconectado» aparecen en
el chat y la esquina de los FPS queda limpia, además de los tests
`las_columnas_del_marcador_estan_encuadradas` y
`sin_equipos_desaparece_la_columna_ffa`. También en escritorio se arregla la
cintura del boykisser: en vista trasera el sombreado horneado por cara local
pintaba de casi negro la tapa rotada de las nalgas y el cuerpo parecía
partirse entre torso y piernas; ahora el brillo sigue la orientación real de
cada cara (validado en Xvfb de pie, caminando y agachado, con el test
`el_sombreado_de_formas_rotadas_sigue_su_normal_real`). Al morir el ragdoll
también se desarmaba: cada pieza del modelo custom se anclaba por su pivote y
la cintura se abría 11 px (un tercio del cuerpo), como si el personaje se
partiera en dos al caer; ahora cada pieza se ancla por su costura —la base del
torso, la cadera y el hombro— con las cajas por articulación que calcula
`generate_geometry` (test `el_ragdoll_del_boykisser_no_separa_la_cintura`,
costura exacta a 12,00 px, y verificación visual en Xvfb muriendo con
granadas: el cadáver reposa entero en el suelo). Quedan
la keystore definitiva y repetir la validación en la Redmi 8A con el APK
nuevo (firma cambiada), siguiendo la
[guía Android](docs/android.md). El netcode v6 conserva su
[documento de diseño](docs/v6-red.md) como referencia.

## Requisitos

- Rust 1.95+ (edición 2024). Es la MSRV real: `sysinfo 0.40` exige 1.95,
  `mlua 0.12` exige 1.88 y el código usa `let` chains de 1.88.
- Linux/Windows con OpenGL 2.1+ y GLSL 1.20 (Mesa sirve). En Linux:
  `libxkbcommon`, `libwayland` o X11 y driver GL instalados por el sistema.
- Para compilar el cliente en Linux, GTK3 (`libgtk-3-dev`) y ALSA
  (`libasound2-dev`): se usan para el diálogo nativo de requisitos gráficos y
  el audio. En Windows no hacen falta: el diálogo usa la API nativa y el audio
  va por WASAPI.

Si el driver no cumple el mínimo, el cliente muestra un diálogo nativo con
las opciones **Ejecutar por Software** y **Cerrar**. La primera relanza el
juego forzando el renderizador software del sistema (Mesa llvmpipe en Linux);
la segunda cierra el proceso limpiamente. El modo software se marca con
`SF_SOFTWARE_RENDER=1`, de modo que si también falla se muestra un último
aviso solo con **Cerrar** y no se entra en un bucle de relanzamientos.

## Ejecutar

```bash
cargo run -p sf-client              # cliente (modo offline)
cargo run -p sf-client -- --connect 127.0.0.1:27015   # conectar a un servidor
cargo run -p sf-server              # host & play: se apaga al salir el host
cargo run -p sf-server -- --dedicated   # servidor dedicado: sigue activo
cargo test --workspace              # tests de física, tick, red y ajustes
```

El servidor acepta `--bind`, `--name`, `--map`, `--mode ffa|teams`,
`--max-players` y `--dedicated`. Sin `--dedicated` funciona como host & play:
el primer jugador es el host, puede usar `/server restart` y `/server
shutdown`, y el proceso se apaga cuando ese host se desconecta. Con
`--dedicated` no hay host de partida: nadie apaga el servidor desde el juego y
el proceso se detiene desde la consola o el gestor de servicios. El cliente
puede crear un servidor local desde el menú; en Windows lo lanza sin ventana
de consola. La búsqueda LAN escucha anuncios UDP en el puerto 27016 y el juego
usa el 27015.

Antes de conectar, escribe tu nombre directamente en el menú principal
(campo **Nombre**). Se guarda en `settings.json` y viaja en el handshake. El
servidor lo limpia, limita a 16 caracteres y, si está ocupado, añade un sufijo
(`Jugador2`); el nombre final se usa en el chat y en la lista de `Tab`, que se
actualiza en vivo con el
nombre, ping, bajas, muertes, estado y equipo de cada uno.

### Build Windows

Windows 8.1 es el mínimo soportado, en 64 y 32 bits. Se publican dos paquetes;
ambos incluyen chat de voz y música:

| Paquete | Sistema | Chat de voz | Música |
|---|---|---|---|
| `strike-fire-windows-x86_64.zip` | Windows 8.1/10/11 de 64 bits | Sí | Sí |
| `strike-fire-windows-x86.zip` | Windows 8.1/10 de 32 bits | Sí | Sí |

Build (Windows 8.1+; con voz y música):

```bash
rustup target add i686-pc-windows-gnu   # solo para el build de 32 bits
cargo build --release --target x86_64-pc-windows-gnu -p sf-client -p sf-server
cargo build --release --target i686-pc-windows-gnu -p sf-client -p sf-server
```

El cliente es un ejecutable GUI con icono propio y guarda sus logs en
`sf-client.log`. Los binarios quedan en `target/<target>/release/` y los
paquetes en `target/windows-dist/`.

El build usa el `std` de Rust estable y enlaza APIs de Windows 8+; no arranca
en Windows 7, que ya no se distribuye. Windows 8.1 necesita el Universal C
Runtime (KB2999226), disponible por Windows Update. El build de 32 bits se
limita a Windows 8.1/10 porque Windows 11 no tiene edición de 32 bits.

### Build Android

El cliente Android usa **NativeActivity**, `minSdk 26`, ABIs `armeabi-v7a`,
`arm64-v8a` y `x86_64`, y contexto **GLES 2.0**. Necesita SDK/NDK, los
targets de Rust y `cargo-apk`:

```bash
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.2.12479018"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-apk

scripts/package-android-assets.sh
cargo apk build --release --lib -p sf-client
cargo apk run --release --lib -p sf-client   # dispositivo o emulador conectado
```

`--lib` es obligatorio: el paquete tiene a la vez binario de escritorio y
`cdylib`, y sin esa opción `cargo-apk` intenta empaquetar el binario y falla.
El perfil release necesita una keystore; se configura en
`[package.metadata.android.signing.release]` o con
`CARGO_APK_RELEASE_KEYSTORE` y `CARGO_APK_RELEASE_KEYSTORE_PASSWORD`.

El primer arranque copia los assets y mods empaquetados al almacenamiento
interno de la app y cambia ahí el directorio de trabajo; `settings.json` y los
mods añadidos por el usuario persisten entre reinicios. Los logs van a
`adb logcat -s sf-client`. El APK de este repositorio se ha compilado,
verificado (minSdk 26, target 37, GLES 2.0, armv7/arm64/x86_64) y probado en un
móvil arm64 API 35; el emulador x86_64 sigue pendiente.

### Gráficos y DirectX 9.0c

El renderer usa **OpenGL 2.1 + GLSL 1.20** a través de `glutin`/`glow`; no hay
backend Direct3D. En Windows 8.1 el driver de una GPU DirectX 9.0c suele
exponer OpenGL 2.1, y ese es el camino soportado. Para equipos sin un driver
OpenGL utilizable se incluye el fallback de Mesa3D llvmpipe descrito abajo.

Se descarta ANGLE como ruta DirectX 9: su backend D3D9 fue retirado y el
backend actual (D3D11 con feature level 9.3) exige drivers WDDM/D3D11, que no
existen en hardware DX9.0c puro. Si en el futuro hace falta garantizar el
funcionamiento en esas GPUs sin OpenGL 2.1, la solución sería un backend D3D9
nativo en `client/src/render`, no ANGLE. Por ahora la decisión es mantener
OpenGL 2.1 como API gráfica y usar Mesa llvmpipe como red de seguridad.

### OpenGL software en Windows

Windows solo garantiza OpenGL 1.1 por GDI, insuficiente para GLSL 120. Para que
**Ejecutar por Software** funcione de verdad, el paquete debe incluir Mesa3D:

1. Descarga un build de Mesa3D para Windows (por ejemplo, *mesa-dist-win* de
   pal1000) y elige la carpeta `x64` o `x86` según el paquete.
2. Copia sus DLLs (como mínimo `opengl32.dll` y sus dependencias) a
   `target/windows-dist/software/`, junto a `sf-client.exe`. No las añadas al
   repositorio: `software/` está ignorado por Git.
3. Al pulsar **Ejecutar por Software**, el cliente se relanza con
   `GLUTIN_WGL_OPENGL_DLL` apuntando a `software/opengl32.dll`, antepone esa
   carpeta al `PATH` para resolver sus dependencias, fuerza
   `GALLIUM_DRIVER=llvmpipe` y marca `SF_SOFTWARE_RENDER=1`.

En Linux el fallback usa el driver software del sistema (Mesa llvmpipe) con
`LIBGL_ALWAYS_SOFTWARE=1`, `GALLIUM_DRIVER=llvmpipe` y
`MESA_LOADER_DRIVER_OVERRIDE=llvmpipe` (cubre GLX y EGL); no hay que empaquetar
nada adicional.

### Validación en displays virtuales (Xvfb)

Para probar dos clientes en la misma máquina sin tocar el escritorio real se
usa Xvfb (paquete `xorg-server-xvfb`):

```bash
Xvfb :1 -screen 0 1280x720x24 -nolisten tcp &
Xvfb :2 -screen 0 1280x720x24 -nolisten tcp &
DISPLAY=:1 ./target/debug/sf-client   # A: crea el servidor
DISPLAY=:2 ./target/release/sf-client # B: se une por 127.0.0.1:27015
DISPLAY=:1 import -window root captura.png   # captura de ese display
```

Sin gestor de ventanas las teclas solo llegan si antes se enfoca la ventana
(`xdotool windowfocus $(xdotool search --name 'Strike Fire' | tail -1)`) y los
clics XTEST funcionan directamente. **Nunca se captura el `root` del display
real (`:0`)**: ahí está el escritorio con aplicaciones propias; las capturas
siempre de `:1`/`:2`. Para cerrar la prueba: `pkill -x sf-client; pkill -x Xvfb`.

## Mapa

El minimapa y el mapa completo (**M**) usan la misma flecha para el jugador.
Con el mapa abierto, arrastra con el botón izquierdo para desplazarte (el
centro queda limitado a los bordes del terreno) y usa la rueda del ratón para
acercar o alejar entre 1× y 4×. Los botones **ACERCAR +**, **ALEJAR -** y
**SALIR (M)** siguen disponibles, y al abrirlo se muestra centrado a 1×.

### Posición del minimapa

En **Ajustes → Video**, la fila **CONFIGURAR POSICIÓN DE MINIMAPA** abre un
editor a pantalla completa con una cuadrícula milimétrica y el origen `(0,0)`
en el centro exacto de la pantalla. Arrastra el minimapa con el ratón: se
limita al área segura y se pega suavemente a las líneas de la cuadrícula.
**Aplicar** guarda la posición y muestra `Posición del minimapa aplicada`;
**Restaurar** vuelve a la esquina predeterminada sin guardar; **Salir** o
`Esc` descarta los cambios y vuelve a Ajustes. La posición se guarda
normalizada (`0.0..=1.0`), así que se mantiene al cambiar de resolución. La
rotación del minimapa no cambia.

## Chat

El chat es estilo Minecraft: se abre con **T** (o con `/` escribiendo el
carácter `/`). El cuadro está abajo a la izquierda, el historial se
desvanece con el tiempo y se desplaza con la rueda del ratón, `PageUp`/
`PageDown` o las flechas del historial. Al abrirlo se enfoca el campo de
entrada; `Enter` envía, `Esc` lo cierra y vuelve a capturar el ratón.

En táctil no hay tecla T: el botón **CHAT** del overlay abre el mismo
cuadro y se escribe con el [teclado en pantalla](docs/android.md#entrada-táctil)
(QWERTY con MAYÚS y acento `´`+vocal → á/é/í/ó/ú/ñ); **ENVIAR** envía y
**CERRAR** cierra, igual que `Enter` y `Esc`.

- Los mensajes de jugadores se envían al servidor, que los difunde a todos.
- Los avisos de conexión/desconexión van al propio chat, con la misma
  apariencia que los mensajes del sistema (sin etiqueta), y desaparecen con el
  resto del historial. La esquina superior izquierda del HUD se reserva para
  los FPS, la latencia y el panel F3; todo lo demás (avisos, errores de
  scripts Lua, apagado del servidor) se lee en el chat. El chat conserva
  mensajes, resultados de comandos y errores en rojo con `[Error]`.
- La tabla de `Tab` alinea cada cabecera con su valor en las mismas columnas
  (Bajas, Muertes, Ping, Estado) y, cuando el partido no tiene equipos, no
  muestra columna de equipo: no aparece «FFA». En partidas por equipos sí hay
  columna Equipo y los jugadores sin equipo se pintan «—».
- Los errores de comandos y excepciones de scripts Lua aparecen en rojo.

### Autocompletado (TAB)

`TAB` completa según el contexto:

- Tras `/` completa los comandos (`/connect`, `/disconnect`, `/server`,
  `/help`).
- Tras `/server` completa `restart` / `shutdown`.
- Tras `/connect` completa direcciones conocidas.
- En texto normal completa nombres de jugadores.

`TAB` cicla entre las coincidencias y puede combinarse con `Shift` para ir
hacia atrás.

### Comandos

| Comando | Acción |
|---|---|
| `/connect <ip:puerto>` | Conecta (o cambia) a un servidor; valida la dirección |
| `/disconnect` | Desconecta y vuelve al menú principal |
| `/server restart` | Pide reiniciar el servidor (solo el host en host & play) |
| `/server shutdown` | Pide apagar el servidor (solo el host en host & play) |
| `/help` | Muestra la ayuda |

`/server restart` hace que el proceso del servidor se reemplace (`exec` en
Unix conserva el PID) y el cliente reconecta automáticamente. `/server
shutdown` termina el proceso. En un servidor `--dedicated` estos comandos se
rechazan: el proceso se controla desde fuera del juego.

En `--mode teams` el servidor reparte a los jugadores en Rojo y Azul buscando
equipos equilibrados al entrar (los que ya están conservan su equipo). El
fuego amigo está desactivado en melee y explosiones; el lanzador de una
granada sí puede dañarse a sí mismo. La tabla de `Tab` suma las bajas y
muertes del snapshot para mostrar el marcador de cada equipo, sin mensajes
nuevos en el protocolo.

## Texto enriquecido

Todos los campos de texto (chat, apodo, IP, nombre de servidor/mapa) soportan:

- Cursor vertical parpadeante.
- Flechas izquierda/derecha y `Home`/`End`.
- Selección con `Shift` + flechas.
- `Ctrl+A` (todo), `Ctrl+C`/`Ctrl+X`/`Ctrl+V` (portapapeles).
- `Backspace` y `Delete`.
- Clic y arrastre de ratón dentro del campo.

## Ajustes y Controles

Una sola pantalla con dos columnas: a la izquierda las categorías
**General**, **Video**, **Audio**, **Chat de Voz** y **Controles**; a la
derecha el panel con las opciones de la categoría seleccionada. Con el ratón
puedes hacer clic en una categoría o usar las flechas / `Tab` para cambiar de
categoría.

- El fondo es oscuro y opaco, también al abrir Ajustes desde la pausa. El resto
  de pantallas de menú (Multijugador, Crear servidor, Buscar servidor) usan el
  mundo animado del menú principal; durante la partida y la pausa se sigue
  viendo la escena del juego.
- El nombre se edita en su propio campo y las teclas se cambian haciendo clic
  en el valor: esas filas no muestran botones `+`/`-`.
- Los sliders se ajustan arrastrando el track (funciona aunque el puntero se
  salga del eje vertical) o haciendo clic sobre el track.
- Las teclas se pueden reasignar en **Controles** (Avanzar, Retroceder, Izquierda,
  Derecha, Saltar, Agacharse / deslizar, Esprintar, Granada, Cambiar cámara,
  Pulsar para hablar, Mirar arriba / abajo / izquierda / derecha). La mirada
  con teclado usa las flechas por defecto y también se puede reasignar; con
  mando, el stick derecho. Validado en escritorio: manteniendo las flechas en
  partida gira la cámara (yaw y pitch) y en los menús siguen navegando la
  selección; el chat abierto las reserva para su historial.
- Los ajustes (FOV, posición del minimapa, volúmenes, dispositivos de voz,
  umbral, posición de audio, nombre, sensibilidad, pantalla completa y VSync)
  se guardan en `settings.json`.
- **Volumen de música** (Ajustes → Audio) es independiente del volumen
  general y del de voz. El bus de música aplica `volumen general × volumen de
  música` a la música base y a cualquier pista que añadan scripts o mods. Si
  no hay pistas instaladas, el bus queda silencioso y no abre el dispositivo
  de audio.

## Chat de voz

Captura el micrófono con `cpal`, remuestrea a 16 kHz mono y envía paquetes de
20 ms (320 muestras) por UDP; el servidor los reenvía a todos los clientes.

- **Activar chat de voz**: activar/desactivar.
- **Modo de activación**: `Pulsar para hablar` (tecla configurable, por
  defecto `V`) o `Micrófono abierto`.
- **Tecla push-to-talk**, **Umbral del micrófono** y **Volumen del micrófono**
  en Ajustes → Chat de Voz.
- **Volumen de voz recibida** y **Audio posicional** ajustan la mezcla.
- El micrófono de entrada y la salida de audio se eligen en Ajustes → Chat de
  Voz; la barra de nivel se actualiza en tiempo real y hay un indicador de
  volumen en el HUD.

## Música

La música pasa por un bus propio (`client/src/music.rs`) separado del chat de
voz. El dispositivo de salida se abre de forma perezosa, solo cuando hay una
pista que reproducir.

- Pistas base: coloca `assets/music/base.ogg`, `base.wav`, `menu.ogg` o
  `menu.wav` en `assets/music/` (junto al ejecutable si se arranca desde su
  carpeta). Se reproduce en bucle al arrancar y respeta
  `volumen general × volumen de música`.
- API preparada para el futuro puente cliente→scripts/mods:
  `MusicPlayer::play_file(ruta, bucle)` y `MusicPlayer::stop()`. La ganancia se
  aplica en un único punto, así que cualquier pista nueva hereda el ajuste.

## Discord

El cliente publica **Rich Presence** en escritorio (`client/src/discord.rs`):
la pantalla del menú, la etapa de carga, el mapa y el servidor de la partida,
el grupo `n/m jugadores`, matices (pausa, muerte, chat, mapa) y un cronómetro
desde que se entró en la partida. En Android no existe el IPC de Discord, así
que el módulo es un marcador de posición.

- **App ID**: `1582918963527163957` (portal de desarrolladores de Discord).
- **Imágenes**: sube `branding/banner.png` (1024×576) como `banner` y
  `branding/icon.png` (1024×1024) como `icon` en Rich Presence → Art Assets.
- El arte es reproducible: `python3 scripts/make-branding.py` (parsea la
  fuente bitmap de `client/src/render/font.rs`, así que el logotipo es el
  mismo que el del HUD).
- Discord no tiene que estar abierto: si no lo está se reintenta cada 15 s;
  si se cierra en mitad de la partida se reconecta al siguiente cambio.

## Scripts Lua

Los scripts `.lua` del directorio `scripts/` (en el directorio de ejecución)
se cargan al arrancar en el servidor. El runtime usa `mlua` con Lua 5.4
(vendored) y solo abre el subconjunto seguro de las std libs. Los logs se
envían a los clientes con `ServerMsg::ScriptLog` y se pintan en el chat.

Puente disponible en Lua:

- `print(...)` → log de nivel `info`.
- `sf.log("info" | "warn" | "error", mensaje)`.
- `sf.chat(mensaje)` → equivalente a `sf.log("info", mensaje)`.

Los logs se muestran en el chat (vía `ScriptLog`). Un error de sintaxis o una
excepción en un script se convierte en un log de nivel `error` con el nombre
del archivo y se pinta en rojo en el chat.

## Pantalla de carga

Al arrancar y al entrar a partida se usa la misma pantalla: la etapa actual
en texto pequeño arriba a la izquierda («Cargando mapa…», «Cargando
texturas…», «Cargando scripts Lua…») y una barra de progreso a todo ancho al
pie de la pantalla. Las etapas y su progreso viven en `client/src/loading.rs`.

- **Arranque**: el renderer se crea con un mundo vacío y la piel
  procedimental para poder pintar la pantalla enseguida; después, una etapa
  por frame, se construye la malla del mapa, se decodifica la piel guardada
  y se carga el `mod.lua` del mod activo. Cada etapa se muestra como mínimo
  0,4 s para que dé tiempo a leerla; al terminar se entra al menú.
- **Unión a partida**: «Conectando…» hasta el `Welcome` del servidor y
  después «Cargando mapa…», que espera el `WorldState` (los eventos de red
  se procesan durante la carga, así que el mapa se construye antes de
  aparecer en partida). Si el servidor anuncia el mapa base (revisión 0) no
  vendrá ningún `WorldState` y no hay nada que esperar; si el mundo no
  llega en 4 s se entra igualmente para no dejar la pantalla colgada.

## Estructura

```
common/   sf-common: constantes, tick fijo, tuning y física del jugador, mundo
server/   sf-server: servidor autoritativo UDP, sesiones, snapshots y LAN
client/   sf-client: ventana, OpenGL, render, entrada, cámara y HUD
```

Dentro de `client/src`:

- `platform/gl_window.rs` — única capa que conoce `winit`/`glutin`; contexto
  OpenGL 2.1 en escritorio y GLES 2.0 en Android.
- `platform/graphics.rs` — comprobación de OpenGL 2.1/GLSL 1.20 o GLES
  2.0/GLSL ES 1.00 y shader de prueba antes de inicializar el renderer.
- `platform/android.rs` — almacenamiento interno y extracción de assets/mods
  del APK (solo Android).
- `platform/dialog.rs` — diálogo nativo de requisitos y relanzamiento en modo
  software (GTK3 en Linux, TaskDialog en Windows; en Android solo log y cierre).
- `render/` — `gl.rs` (shaders), `hud.rs` (batch de quads), `font.rs` (fuente
  bitmap 5×7), `texture.rs` (texturas procedurales), `sky.rs` (degradado),
  `world.rs` (piso + bloques), `mod.rs` (orden del frame).
- `render/player.rs` — modelo articulado (cabeza, torso, brazos, piernas),
  piel 64×64 con UV de caja, animación de marcha/agache, respiración de brazos
  en reposo y mano en 1ª persona con un brazo alargado solo para el viewmodel.
- `view/camera.rs` — cámara (look de ratón, matrices, vista invertida para la
  mano).
- `app.rs` — bucle de `winit`, acumulador de ticks fijos, entrada → `InputCommand`,
  vista (F5), pantalla completa (F11), modo cine (F1), panel de depuración
  (F3), mapa (M), nombre, estado de conexión, *bobbing* y estadísticas.
- `system.rs` — CPU, memoria y GPU para el panel F3; si el driver no expone el
  uso de la GPU se muestra `GPU: N/D`.
- `ui/text.rs` — campos de texto reutilizables (cursor, selección, portapapeles).
- `touch.rs` — entrada táctil: joystick, mirada, botones virtuales, puntero de
  menús y su editor; geometría y tests sin winit ni GL.
- `gamepad.rs` — mandos con gilrs en escritorio (en Android, D-pad y teclas);
  mapea a los mismos botones que el overlay táctil.
- `keyboard.rs` — teclado en pantalla para el táctil (QWERTY, MAYÚS, acento
  `´`+vocal); la app y el renderer comparten su geometría.
- `chat.rs` — estado del chat (historial, desvanecimiento, scroll, autocompletado).
- `voice.rs` — captura, remuestreo, PTT/umbral y mezcla de audio.
- `loading.rs` — etapas de la pantalla de carga (arranque y unión), sus
  textos y el progreso de la barra.
- `music.rs` — bus de música con salida perezosa, volumen general × música y
  API `play_file`/`stop` para pistas base y futuras pistas de scripts/mods.
- `ragdoll.rs` — simulación Verlet del cuerpo al morir (siete partículas con
  masa, restricciones de distancia, gravedad amortiguada, colisión con el mapa,
  colisión entre las propias partes, límites angulares de cuello/hombros/caderas
  e impulsos radiales para explosiones).

Dentro de `common/src`:

- `physics/` — `aabb.rs` (cajas), `input.rs` (`InputCommand`), `player.rs`
  (`PlayerState::step`: integración exacta y colisiones por ejes).
- `world.rs` — mapa y sólidos; `tuning.rs` — constantes de movimiento;
  `tick.rs` — acumulador de paso fijo.
- `combat.rs` — zonas de impacto (`HitZone`) para el ragdoll, cajas locales
  del jugador y raycast rayo-AABB para melee y explosiones. El daño es fijo:
  10 en el suelo y 20 si el atacante está en el aire.
- `input.rs` — teclado/ratón.
- `chat.rs`, `script.rs`, `voice.rs`, `lua.rs` — chat compartido, puente de
  logs Lua, constantes de voz y runtime Lua.

## Mods: pieles y addons

Un mod es un subdirectorio de `mods/`. Su manifiesto principal y único es
`mod.lua`, que declara metadatos, tipo (`skin`, `addon` o `both`), texturas,
permisos y hooks de comportamiento. El mod activo se elige desde **MODS** o
**APARIENCIA** en el menú principal.

### Formato de un mod

```
mods/<nombre-del-mod>/
  mod.lua            # manifiesto + comportamiento (obligatorio)
  modelo.mimodel     # geometría del modelo (Modelbench, solo pieles)
  textura.png        # textura principal del cuerpo (`body`, obligatoria en pieles)
  ojos.png           # textura de ojos abiertos (opcional, clave `eyes`)
  ojos_cerrado.png   # variante de ojos cerrados (opcional, clave `eyes_closed`)
  boca.png           # textura de boca (opcional)
  nariz.png          # textura de nariz (opcional)
  cejas.png          # textura de cejas (opcional)
```

#### `mod.lua`

```lua
mod = {
    id = "mi_mod",
    name = "Mi mod",
    description = "Piel con respiración y parpadeo.",
    version = "1.0.0",
    author = "tu-nombre",
    license = "MIT",
    kind = "both",              -- "skin" | "addon" | "both"
    model = "modelo.mimodel",
    -- Texturas por clave lógica y ruta relativa a la carpeta del mod.
    -- `body` es obligatoria; el resto son opcionales.
    textures = {
        body = "textura.png",
        eyes = "ojos.png",
        eyes_closed = "ojos_cerrado.png",
    },
    permissions = { "skin.animate", "skin.blink", "camera", "player.read" },
    client = true,
    server = false,
}

function mod.on_animate(state)
    local t = state.time
    return {
        bones = {
            head = { x = math.sin(t * 1.3) * 0.7 },
            left_arm = { x = math.sin(t * 1.1) * 0.8 },
        },
    }
end

function mod.on_blink(state)
    local t = state.time % 4.2
    if t < 0.16 then return math.sin(t / 0.16 * math.pi) end
    return 0.0
end
```

`mod.lua` puede definir la tabla global `mod` o devolver una tabla. Los hooks
disponibles son:

- `on_animate(state)` y `on_camera(state)` → devuelven una tabla con `bones`,
  `offset`, `scale`, `blink` y/o `camera`.
- `on_blink(state)` → número 0..1 (0 = ojos abiertos, 1 = cerrados). El
  renderer alterna entre dos estados discretos, sin deformar la geometría:
  la forma que usa la clave `eyes` se dibuja también con `eyes_closed` cuando
  el parpadeo cruza 0,5. Si el mod no declara `eyes`/`eyes_closed`, los ojos
  simplemente no cambian.
- `on_server_start(state)` y `on_server_tick(state)` → solo se ejecutan en el
  servidor. El estado incluye `player` (id, nombre, posición, velocidad,
  guiñada, pitch, vida) y `world` (tiempo, jugadores y bloques).

Utilidades del puente: `sf.log`, `sf.chat`, `sf.vec3`, `sf.clamp`, `sf.lerp`,
`sf.round` y `sf.math.*`. Para la piel: `sf.skin.bone(nombre, {x,y,z})`,
`sf.skin.offset(vec)`, `sf.skin.scale(n)` y `sf.skin.blink(n)`. Para la cámara:
`sf.camera.set{...}`, `sf.camera.yaw/pitch/roll/fov/dist`. En el servidor,
`sf.world.set_block(x, y, z, material)` y `sf.player.teleport(x, y, z)` solo
funcionan con los permisos `world.write` y `player.write`; el servidor valida
materiales, tamaños y coordenadas antes de difundir el cambio. El cliente
nunca puede modificar el mundo: sus acciones de escritura se descartan.

#### Texturas, rutas y `require`

- Las texturas se registran por **clave lógica** (`body`, `eyes`,
  `eyes_closed`, `mouth`, `nose`, `eyebrows`, ...) y una ruta relativa. Las
  formas del `.mimodel` referencian el archivo (`"texture": "ojos.png"`); el
  renderer traduce esa ruta a la clave del manifiesto.
- `body` es obligatoria en una piel o mod mixto. Si falta una textura opcional
  o no se puede leer, el renderer usa `body` y deja un aviso en el log; el mod
  sigue siendo válido. Solo se invalida el mod si falta `body` o la ruta es
  insegura (absoluta, `..`, `\` o `:`).
- Las rutas de modelo y texturas deben ser relativas a la carpeta del mod.
- `mod.lua` puede dividirse en otros archivos `.lua` con `require("ruta")` o
  `require("ruta.lua")`. Solo se permiten archivos dentro de la carpeta del
  mod, con una profundidad máxima de 32 y 1 MiB por archivo; las rutas
  absolutas y `..` se rechazan. El resultado se cachea y los ciclos no se
  vuelven a ejecutar.
- Cada intérprete de mod tiene **8 MiB** de memoria y **2 000 000** de
  instrucciones por hook. El escaneo del manifiesto tiene un presupuesto menor
  (**200 000**) para que un `mod.lua` abusivo no bloquee el arranque.

### Cómo funciona

1. Al arrancar, el cliente escanea `mods/` y carga la piel guardada en
   `settings.json` (`skin_mod`). Si el campo no existe (ajustes antiguos), se
   mantiene el comportamiento anterior: se carga el primer mod válido.
2. Las pantallas **MODS** y **APARIENCIA** permiten elegir la piel o addon:
   - **MODS** lista solo los mods instalados. La piel predeterminada forma
     parte del motor y no aparece como si fuera un mod.
   - **APARIENCIA** incluye la **PIEL PREDETERMINADA** como primer aspecto,
     además de los mods, y muestra una vista previa 3D grande. La vista previa
     cambia en vivo al seleccionar una fila, antes de pulsar **APLICAR**; así
     se puede comparar sin cambiar la piel del juego. En el menú principal
     también hay una vista previa del jugador.
   - El marco de las vistas previas es fijo. Arrastra dentro del marco para
     girar el modelo 3D: el modelo sigue al ratón, sin invertir el movimiento.
     El menú principal y APARIENCIA tienen órbita propia, y APARIENCIA vuelve a
     la vista de tres cuartos cada vez que se abre.
   - La lista incluye los mods inválidos con el motivo del fallo. Solo los
     válidos se pueden aplicar. La piel activa se marca `ACTIVA`; la fila
     seleccionada se confirma con **APLICAR** o `Enter` (un clic solo
     selecciona).
   - **RECARGAR LISTA** (o `R`) vuelve a escanear `mods/` sin reiniciar.
   - La piel se cambia en caliente: no hace falta reiniciar. Si la carga
     falla, se conserva la piel anterior y se muestra el error. Volver a
     aplicar la piel activa relee sus archivos del disco.
   - Si el mod activo desaparece del disco, la piel ya cargada se mantiene en
     memoria y la pantalla avisa; no se cambia sola.
3. Los mods con el mismo `id` se marcan inválidos a partir del primero en
   orden de carpeta, para que la selección guardada no sea ambigua.
4. Si no hay ningún mod válido, se usa la piel procedimental por defecto
   (piel gris 64×64 generada en código).
5. El modelo `.mimodel` se parsea y sus formas (bloques y planos) se hornean
   en geometría de vértices con UVs mapeados a un atlas combinado.
6. El modelo se anima con el mismo rig de seis articulaciones (cuerpo, cabeza,
   brazos y piernas) que la piel por defecto: marcha, agachado, deslizamiento,
   golpes y muerte funcionan igual. El rig **no tiene cuello**: la cabeza se
   une al cuerpo directamente, y una futura importación de skins PNG de
   Minecraft reutilizará estas seis articulaciones sin geometría de cuello.
   Los hooks de `mod.lua` suman rotaciones y aplican desplazamiento, escala,
   cámara y parpadeo encima de esa animación.
7. Al morir, cualquier piel (procedimental o custom) pasa al ragdoll: cada
   parte sigue su articulación, cae con gravedad y colisiona con el mundo y
   con las demás partes.
8. Las áreas transparentes (orejas, ojos, etc.) se descartan con `alpha test`
   (`discard` si alpha < 0.5). Los planos de un modelo de cartulinas comparten
   el mismo brillo frontal para que las mejillas y el peto blancos no
   destaquen como un halo sobre el cuerpo.
9. El brillo por cara (arriba 1,0 · laterales 0,8–0,9 · abajo 0,48) se
   calcula con la normal **real** de la cara después de rotar la forma, no con
   la local: las nalgas del boykisser van a 46,6°, así que su tapa inferior
   miraba hacia detrás y la cámara trasera veía en la cintura una banda casi
   negra que parecía partir el cuerpo en dos. En formas sin rotación el
   resultado es idéntico al de siempre; lo cubre el test
   `el_sombreado_de_formas_rotadas_sigue_su_normal_real`.
10. Al morir, cada pieza del modelo custom se ancla por su **costura** —la
    base del torso, la cadera y el hombro— y no por su pivote: anclada por el
    pivote, la cintura del boykisser se abría 11 px sobre los 32 px del cuerpo
    y el personaje se desarmaba al caer. Las cajas por articulación (`bounds`)
    las calcula `generate_geometry` y las consume `ragdoll_range_matrix`; lo
    cubre el test `el_ragdoll_del_boykisser_no_separa_la_cintura`.

### Piel incluida: `boykisser`

El repositorio incluye el mod `mods/boykisser/` con el modelo de gato
(boykisser) de Modelbench. Para usarlo, coloca la carpeta `mods/` junto al
ejecutable o en el directorio de trabajo al lanzar el cliente: aparecerá en
la pantalla **MODS**; selecciónalo y pulsa **APLICAR** (o `Enter`). El
parpadeo usa la clave lógica `eyes` (`ojos.png`) para los ojos abiertos y
`eyes_closed` (`ojos_cerrado.png`) para los cerrados; no comprime ni desplaza
los píxeles de la cara. En primera persona el brazo custom usa la misma ancla,
longitud y orientación que la mano predeterminada.

### Carpeta de mods y mods de servidor

Cliente y servidor buscan los mods en este orden: la carpeta indicada por
`SF_MODS_DIR` (si existe), `mods/` junto al ejecutable y `mods/` en el
directorio de trabajo. El servidor ejecuta solo los mods que declaran
`server = true`; los de solo cliente se ignoran sin error. Los cambios
autoritativos de `sf.world.set_block` llevan una revisión: los clientes
aplican los cambios contiguos y, si pierden uno, piden una resincronización
completa del mundo ([Netcode v6](docs/v6-red.md)).

### Empaquetado para distribución

Para distribuir un mod de piel, copia la carpeta `mods/<nombre-del-mod>/`
junto al ejecutable del cliente. No hace falta recompilar: el cliente
descubre mods en tiempo de ejecución.

## Notas de diseño

- **Tick fijo a 60 Hz** (`common/src/consts.rs`). Todo el movimiento está en
  unidades por segundo, así que cambiar `TICK_HZ` no cambia la sensación de
  juego. El render interpola con el `alpha` del acumulador.
- **Física estilo Minecraft** (`common/src/tuning.rs` y `common/src/physics`):
  la fricción de Minecraft es multiplicativa por tick, y aquí se aplica como
  un exponencial (`e^-k·dt`) integrado de forma **exacta**, no con Euler. Así la
  velocidad terminal, la de crucero y el ápice del salto son calibrados por
  medición (test). `JUMP_VELOCITY` está calibrado para el ápice de 1.2522 bloques.
- **Colisiones** (`common/src/physics/player.rs`): la caja del jugador se barre
  eje a eje en orden Y→X→Z contra el piso y los bloques. Agachado se sondea
  un suelo en el que el borde no está agotado (protección de borde).
- **Pixel art**: sin multisampling (se elige la config GL con 0 muestras),
  quads de HUD alineados a píxel entero, texto dibujado píxel a píxel.
- **Mundo** (`common/src/world.rs`): lista de cajas alineadas a ejes + un piso
  con huecos. El cliente hornea la malla en coordenadas de mundo: el piso en
  una pasada y los bloques en chunks de 8×8 con *frustum culling*. El
  servidor usa los mismos datos como *colliders*. Una baldosa = 1 bloque = 1
  unidad.
- **Iluminación barata** (`client/src/render/world.rs`): oclusión ambiental
  horneada a esquina, sombreado por orientación de cara, niebla de distancia
  y sombras blob sobre las granadas. Los jugadores no llevan sombra circular:
  el manchón bajo sus pies se veía pegado al suelo. Todo compatible con
  OpenGL 2.1, sin shadow maps ni FBO.
- **Postprocesado** (`client/src/render/post.rs`): tinte cálido muy suave y
  viñeta radial en un shader de pantalla completa; no necesita framebuffer.
- **Estado de movimiento en red** (`common/src/physics/movement.rs`): cada
  snapshot lleva un byte de flags (en el suelo, moviéndose, agachado, deslizándose,
  en el aire, subiendo, cayendo). El servidor los construye en el tick que simula;
  el cliente no deduce el slide ni el agachado de la velocidad. Los remotos
  suavizan crouch/slide en el render.
- **HUD responsivo** (`client/src/render/hud.rs`): `ui_scale` entero derivado
  del alto y del ancho (1× hasta 1080p, 2× a partir de 1440p). Los paneles usan
  anclajes relativos (esquinas, centro, bordes) y el texto que no cabe se
  reduce con `text_pixel_to_fit`; el minimapa y el mapa completo recortan su
  contenido con `glScissor` para no invadir el resto de la pantalla.
- **Mapa completo** (`client/src/render/mod.rs`): marco rectangular con el
  terreno sin deformar, paneo arrastrando con el botón izquierdo (limitado a
  los bordes del suelo), zoom con la rueda entre 1× y 4× y botones de
  acercar/alejar/salir. La flecha del jugador comparte geometría con la del
  minimapa. En la vista de tercera persona inversa (cara) el terreno gira
  180° —no se refleja— y la flecha apunta hacia abajo, de modo que la
  orientación sigue siendo coherente con lo que se ve.
- **Cámara** (`client/src/view/camera.rs` y `common/src/math.rs`): el pitch
  llega hasta ±90°, sin límite artificial en el rig de la cabeza. En la
  vertical exacta se usa la dirección horizontal del yaw como referencia de
  giro para que la matriz de vista no degenere ni produzca NaN.
- **Vista previa** (`client/src/render/mod.rs`): el marco es fijo y el modelo
  gira con el arrastre; cada pantalla tiene su propia órbita y APARIENCIA la
  reinicia al entrar. La plataforma solo se dibuja si la cámara está por
  encima del plano, así que no se ve desde abajo. En partida los jugadores ya
  no llevan sombra blob; solo las granadas conservan su círculo para indicar
  dónde van a caer.
- **Menú y cine**: el menú dibuja el mundo de prueba en vivo con una cámara que
  orbita y un panel lateral estilo Minecraft; el nombre se edita ahí mismo.
  El mismo fondo animado se usa en Multijugador y en Crear/Buscar servidor,
  mientras que Ajustes mantiene un fondo oscuro opaco. `F1` interpola la mano
  fuera de cámara y oculta HUD, minimapa, crosshair, viñeta y flashes; al
  desactivarlo todo vuelve a su pose base.
- **Muerte cinematográfica**: al morir, la cámara baja hasta el suelo y ladea
  el horizonte durante 1,2 s, la mano se desliza fuera del encuadre y una
  viñeta oscura cierra la pantalla; el HUD normal se oculta y solo queda el
  aviso de respawn. En tercera persona el cuerpo cae como un ragdoll de siete
  partículas (cabeza, pecho, pelvis, manos y pies) con masas y restricciones
  distintas; las partes también colisionan entre sí salvo las unidas por una
  restricción, así que los brazos no se funden con el torso. El impulso de
  muerte nace en la zona impactada y arrastra al resto. La muerte y el respawn
  siguen siendo autoritativos del servidor: esto es solo presentación.
- **Combate cuerpo a cuerpo**: el servidor lanza el rayo contra cajas locales
  de cabeza, torso, brazos y piernas, pero la zona solo decide el impulso del
  ragdoll. El daño es fijo: `10` normal y `20` si el atacante está en el aire.
  Cada golpe imprime al objetivo un retroceso suave que decae en ~0,35 s
  (≈`1` bloque horizontal y `0,2` de elevación) y difunde `MeleeSwing` aunque
  falle, para que el resto vea la animación. Los jugadores también se empujan
  al caminar unos contra otros: solo el que avanza imprime velocidad, sin
  teletransportes, y las posiciones avanzan en ticks posteriores. El cooldown de
  `0,35 s` se valida también en el servidor para que no se pueda golpear a
  400 Hz. Las granadas mantienen su daño por radio; su collider aproxima un
  cilindro orientado y la malla gira y rueda con la velocidad angular.
- **Texturas**: 16×16 procedurales, `MAG = NEAREST` y
  `MIN = NEAREST_MIPMAP_LINEAR` (nítidas de cerca, sin *aliasing*). Una
  textura por bloque (la rejilla mide 1 bloque y tiene subdivisión en 0,5), con
  el sombreado por cara horneado a partir de posición de vértice.
- **Skin 64×64** (`client/src/render/player.rs`): gris por defecto, generada
  con ruido y una cara mínima. Cada caja muestra sus seis rectángulos del
  atlas, sin mipmaps. El cuerpo son seis cajas en un único VBO dibujado con
  una sola matriz de modelo por articulación; la escala es `1,8 / 32`. Los
  brazos de todos los jugadores respiran en reposo con la misma frecuencia que
  la mano en primera persona, y el viewmodel usa un brazo alargado para que la
  tapa inferior no aparezca al golpear.
- **Chat y voz**: el chat comparte tipos, saneado y autocompletado en
  `common/src/chat.rs`; el audio viaja como PCM mono 16 kHz en paquetes de
  20 ms (`common/src/voice.rs`). El servidor retransmite la voz y aplica un
  burst máximo por jugador para no inundar la red.
