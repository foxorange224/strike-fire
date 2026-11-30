# Strike Fire

FPS 3D *pixel art* (arena / tactical sencillo) en Rust, con cliente y servidor
separados. Render OpenGL 2.1 (`GL_NEAREST`, GLSL 120) para mantener el camino
abierto a OpenGL ES 2.0 / Android.

## Estado

| Fase | Estado |
|---|---|
| **Paso 0** — workspace, física de constantes, reloj de tick fijo | ✅ |
| **Paso 1** — ventana + OpenGL + crosshair + FPS | ✅ |
| **Paso 2** — cielo degradado, piso cuadriculado, cámara, mapa de prueba | ✅ |
| **Paso 3** — física estilo Minecraft, colisiones, sneak, deslizamiento | ✅ |
| **Paso 4** — modelo con skin 64×64, mano en 1ª persona, cámara F5 | ✅ |
| Paso 5 — servidor autoritativo UDP, predicción/interpolación | pendiente |

## Requisitos

- Rust 1.85+ (edición 2024).
- Linux/Windows con OpenGL 2.1+ (Mesa sirve). En Linux: `libxkbcommon`,
  `libwayland` o X11 y driver GL instalados por el sistema.

## Ejecutar

```bash
cargo run -p sf-client              # cliente (modo offline)
cargo run -p sf-client -- --connect 127.0.0.1:27015   # reservado para el Paso 5
cargo run -p sf-server              # servidor (esqueleto; simulación en el Paso 5)
cargo test --workspace              # tests de tick, física y matemáticas
```

## Controles

| Tecla | Acción |
|---|---|
| Ratón | Mirar (el cursor se captura al arrancar; clic para recuperarlo tras perder el foco) |
| `WASD` | Caminar |
| `Espacio` | Saltar |
| `Shift` | Agacharse; en marcha, deslizarse |
| `Ctrl` o `C` | Esprintar (mantener) |
| Doble `W` | Esprintar mientras se mantiene `W` |
| `F5` | Primera / tercera persona |
| `F11` | Pantalla completa / ventana |
| `Esc` | Libera el ratón; si ya está libre, cierra |

La física es la del jugador desde el Paso 3: caminar, esprintar, saltar y
agacharse con colisiones contra el piso y los bloques. Agacharse con impulso
inicia un **deslizamiento**: se conserva la velocidad y el tiempo depende de lo
rápido que se iba (correr se desliza menos que esprintar). Deslizando, el
modelo baja, extiende las piernas al frente y atrasa los brazos, y en primera
persona la cámara baja y se abre un poco el campo de visión. Al moverse de lado
el cuerpo gira hacia la dirección del movimiento y la cabeza sigue mirando a la
cámara, como en Minecraft. `F5` alterna entre la mano en primera persona y el
modelo articulado completo en tercera.

## Estructura

```
common/   sf-common: constantes, tick fijo, tuning y física del jugador, mundo
server/   sf-server: servidor autoritativo (esqueleto hasta el Paso 5)
client/   sf-client: ventana, OpenGL, render, entrada, cámara y HUD
```

Dentro de `client/src`:

- `platform/gl_window.rs` — única capa que conoce `winit`/`glutin` (punto de
  sustitución para Android).
- `render/` — `gl.rs` (shaders), `hud.rs` (batch de quads), `font.rs` (fuente
  bitmap 5×7), `texture.rs` (texturas procedurales), `sky.rs` (degradado),
  `world.rs` (piso + bloques), `mod.rs` (orden del frame).
- `render/player.rs` — modelo articulado (cabeza, torso, brazos, piernas),
  piel 64×64 con UV de caja, animación de marcha/agache y mano en 1ª persona.
- `view/camera.rs` — cámara (look de ratón, matrices, vista invertida para la mano).
- `app.rs` — bucle de `winit`, acumulador de ticks fijos, entrada → `InputCommand`,
  vista (F5), pantalla completa (F11), *bobbing* y estadísticas.

Dentro de `common/src`:

- `physics/` — `aabb.rs` (cajas), `input.rs` (`InputCommand`), `player.rs`
  (`PlayerState::step`: integración exacta y colisiones por ejes).
- `world.rs` — mapa y sólidos; `tuning.rs` — constantes de movimiento;
  `tick.rs` — acumulador de paso fijo.
- `input.rs` — teclado/ratón.

## Notas de diseño

- **Tick fijo a 60 Hz** (`common/src/consts.rs`). Todo el movimiento está en
  unidades por segundo, así que cambiar `TICK_HZ` no cambia la sensación de
  juego. El render interpola con el `alpha` del acumulador.
- **Física estilo Minecraft** (`common/src/tuning.rs` y `common/src/physics`):
  la fricción de Minecraft es multiplicativa por tick, y aquí se aplica como
  exponencial (`e^-k·dt`) integrada en forma **exacta**, no con Euler. Así la
  velocidad terminal, la de crucero y el ápice del salto no dependen del tick
  rate: simular a 20, 60 o 144 Hz da la misma trayectoria (hay test).
  `JUMP_VELOCITY` está calibrado por medición para el ápice de 1.2522 bloques.
- **Colisiones** (`common/src/physics/player.rs`): la caja del jugador se barre
  eje a eje en orden Y→X→Z contra los bloques y las baldosas del piso, con
  `COLLISION_EPSILON` de holgura. Agachado se sondea el suelo antes de moverse
  en horizontal: si el borde se acaba, el paso se cancela (protección de borde).
  El servidor podrá ejecutar exactamente el mismo `step()`.
- **Pixel art**: sin multisampling (se elige la config GL con 0 muestras),
  quads del HUD alineados a píxel entero, texto dibujado píxel a píxel.
- **Mundo** (`common/src/world.rs`): lista de cajas alineadas a ejes + un piso
  con huecos. El cliente hornea la malla en coordenadas de mundo (una pasada de
  dibujo para el piso y otra para los bloques) y el servidor usará los mismos
  datos como *colliders* en el Paso 3. Una baldosa = 1 bloque = 1 unidad.
- **Texturas**: 16×16 procedurales, `MAG = NEAREST` y
  `MIN = NEAREST_MIPMAP_LINEAR` (nítidas de cerca, sin *aliasing* al fondo).
  Una textura por bloque (la rejilla mide 1 bloque y tiene subdivisiones a
  0,5), con el sombreado por cara horneado en el color de vértice y `GL_CULL_FACE`
  con *winding* antihorario.
- **Skin 64×64** (`client/src/render/player.rs`): gris por defecto, generada
  con ruido y una cara mínima. Cada caja muestrea sus seis rectángulos del
  atlas (formato Minecraft clásico), sin mipmaps y con `NEAREST`. El cuerpo son
  seis cajas en un único VBO dibujadas con una matriz por articulación; la
  escala es `1,8 / 32` para que el modelo mida exactamente la caja de colisión.
- **Deslizamiento** (`common/src/tuning.rs`): al agacharse con velocidad ≥ 90 %
  de la de caminar, la fricción de suelo se sustituye por `SLIDE_DAMPING` y no
  se acepta dirección. Dura `SLIDE_MAX_TIME` escalado por la velocidad de
  entrada (con un mínimo), así que esprintar desliza más lejos que caminar. La
  pose (`slide` en `PlayerView`) se mezcla con la de agachado en `player.rs`.
