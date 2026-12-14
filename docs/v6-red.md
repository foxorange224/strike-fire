# Netcode v6 — diseño

Estado: **implementado**. El protocolo v6 está activo en cliente y servidor:
inputs secuenciados, snapshots a 30 Hz con interpolación, revisión del mundo y
resincronización por `WorldState`. Este documento queda como referencia del
diseño y de los criterios de aceptación.

## Objetivos

1. Inputs con número de secuencia y acuse del servidor, para descartar
   duplicados y paquetes viejos sin heurísticas.
2. Snapshots a 20-30 Hz (se propone **30 Hz**) e interpolación real en el
   cliente, en vez de enviar 60 Hz y perseguir el último estado con suavizado
   exponencial.
3. Revisión del mundo y resincronización explícita: un `BlockChanged` perdido
   deja de ser un problema permanente y desaparece el reenvío periódico.
4. Limpiar los mensajes duplicados y el código muerto que quedaron de la v5.
5. Mantener el transporte UDP actual y `postcard`; no hay canal fiable ni TCP.

No entra en esta fase: cuantización de posiciones, rollback completo con
re-simulación de todos los efectos del servidor, ni delta-compression de
snapshots. La predicción local actual (corregir cuando el error supera un
umbral) se conserva; el historial de inputs para replay queda como v6.1.

## Constantes

En `common/src/consts.rs`:

```rust
pub const PROTOCOL_VERSION: u8 = 6;

/// Snapshots por segundo. Debe dividir TICK_HZ para no mezclar fases.
pub const SNAPSHOT_HZ: u32 = 30;
pub const SNAPSHOT_EVERY_TICKS: u64 = (TICK_HZ / SNAPSHOT_HZ) as u64; // 2

/// Historial de inputs del cliente para medir RTT y detectar huecos.
pub const INPUT_HISTORY: usize = 128;
/// Snapshots que guarda el cliente para interpolar.
pub const SNAPSHOT_BUFFER: usize = 6;
/// Retraso de render respecto al reloj del servidor.
pub const INTERPOLATION_DELAY: f32 = 0.100; // segundos
pub const MAX_EXTRAPOLATION: f32 = 0.100;
```

`SNAPSHOT_HZ` puede ser 20 o 30, pero el valor debe ser divisor de `TICK_HZ`
(60) para que el servidor no tenga que acumular restos. 30 Hz reduce la latencia
frente a 20 Hz y sigue ahorrando la mitad del ancho de banda actual.

## Formato de mensajes

Los cambios son incompatibles con v5; cliente y servidor deben actualizarse a
la vez. Las variantes nuevas o modificadas son:

```rust
pub struct Hello {
    pub name: String,
    pub version: u8,
    /// Identifica esta instancia del cliente. Un puerto UDP reutilizado por
    /// otro proceso no debe heredar la secuencia de inputs de la sesión vieja.
    pub session: u64,
}

pub enum ClientMsg {
    Hello(Hello),
    /// `seq` empieza en 1 y no se repite mientras viva la sesión.
    Input { seq: u32, command: InputCommand },
    /// El cliente detectó un hueco en la revisión del mundo.
    RequestWorld { known_revision: u32 },
    // Ping, ReportPing, Respawn, Kill, MeleeAttack, Chat, ServerCommand,
    // Disconnect y Voice se mantienen igual.
}

pub struct Snapshot {
    /// Secuencia global del servidor, una por ronda de snapshots.
    pub seq: u32,
    pub tick: u64,
    pub server_time: f64,
    /// Último `Input.seq` aplicado para este destinatario.
    pub acked_input: u32,
    /// Revisión autoritativa del mundo.
    pub world_revision: u32,
    pub players: Vec<PlayerState>,
}

pub enum ServerMsg {
    Welcome {
        id: u32,
        tick: u64,
        name: String,
        world_revision: u32,
    },
    Snapshot(Snapshot),
    /// Cambio incremental, idempotente por `revision`.
    BlockChanged {
        revision: u32,
        min: glam::Vec3,
        max: glam::Vec3,
        material: String,
    },
    /// Resincronización completa, troceada para no superar el MTU práctico.
    WorldState(WorldStateChunk),
    // El resto se mantiene.
}

pub struct WorldStateChunk {
    pub revision: u32,
    /// 0..parts; el fragmento 0 lleva el suelo.
    pub part: u16,
    pub parts: u16,
    pub floor: Option<NetFloor>,
    pub holes: Vec<NetHole>,
    pub blocks: Vec<NetBlock>,
}
```

`NetBlock` usa `min`, `max` y `material` como nombre estable (`"stone"`, etc.),
igual que `BlockChanged`, para no obligar a serializar el enum `Material`.

### Secuencias con wrap

Los `u32` pueden dar la vuelta en una sesión muy larga. Todas las
comparaciones usan la misma función, probada aparte:

```rust
/// `true` si `candidate` es posterior a `current` en aritmética de u32.
fn is_newer(candidate: u32, current: u32) -> bool {
    candidate != current && candidate.wrapping_sub(current) < u32::MAX / 2
}
```

No se usa `>` directo en ningún sitio (inputs, snapshots, revisiones).

## Inputs

- El cliente envía como máximo **un input por tick de simulación** (60 Hz),
  no uno por frame de render. En un frame con varios ticks de catch-up se
  envía la última intención, que es la que el servidor aplicaría igualmente.
- `Session` guarda `input_seq: Option<u32>` y `last_input: InputCommand`.
  Un `Input` se acepta solo si `is_newer(seq, último)`. El resto se descarta
  antes de tocar el estado, sin consumir el token bucket.
- El rate limit de input se puede bajar de 240/s a 120/s porque ya no llegan
  paquetes a la frecuencia del render.
- Al recibir un `Hello` con un `session` distinto para la misma dirección, se
  reinicia `input_seq = None` y se responde con un `Welcome` nuevo. Un `Hello`
  repetido con el mismo `session` no reinicia nada: es el caso normal de un
  `Welcome` perdido.
- El cliente guarda `(seq, Instant)` en un ring de `INPUT_HISTORY` entradas.
  Cuando llega un snapshot con `acked_input`, descarta las entradas confirmadas
  y calcula el RTT con la más reciente. El RTT se suaviza con una media
  exponencial y alimenta el ping local; `ReportPing` sigue existiendo para que
  la tabla de TAB muestre el ping de todos.
- No se añade redundancia de inputs en v6. Un salto perdido en un paquete UDP
  puede perder la pulsación; el cliente mantiene la tecla y el siguiente input
  la vuelve a enviar. Si en pruebas se nota, v6.1 puede enviar los últimos 3
  inputs y consumirlos en una cola por tick.

## Snapshots a 30 Hz

En `server/src/sim.rs`:

- Se conserva un solo snapshot por frame, después de todos los ticks de
  catch-up, como ahora.
- Se envía cuando `tick - last_snapshot_tick >= SNAPSHOT_EVERY_TICKS` y
  `info.steps > 0`. `last_snapshot_tick` se actualiza al enviar.
- `snapshot_seq` es global: se incrementa una vez por ronda aunque haya varios
  destinatarios. Todos reciben el mismo `seq`, pero cada uno su `acked_input`.
- Como `acked_input` es distinto por cliente, el snapshot deja de ser un
  `broadcast` con una sola serialización. Se construye el vector de
  `PlayerState` una vez y se clona por destinatario. Con el máximo actual de 10
  jugadores son 10 serializaciones y 300 paquetes/s; el coste es despreciable.
  Si el máximo subiera a decenas, habría que volver a un snapshot común más un
  `Ack` compacto por cliente.
- `server_time` sigue siendo `tick / TICK_HZ`; el cliente lo usa para
  interpolar, no para simular.
- Un snapshot incluye a todos los jugadores, también a los muertos, para que
  TAB y el ragdoll no dependan de eventos.

## Interpolación en el cliente

Se añade `client/src/net/snapshot.rs`, un módulo sin OpenGL ni winit, con
pruebas propias:

```rust
pub struct SnapshotBuffer {
    entries: VecDeque<Snapshot>,
    latest_seq: u32,
    offset: f64,       // server_time - reloj local, estimado
}

impl SnapshotBuffer {
    /// Rechaza duplicados y paquetes viejos; conserva SNAPSHOT_BUFFER.
    pub fn push(&mut self, snapshot: Snapshot) -> bool;
    /// Estado interpolado en el instante de render (segundos del servidor).
    pub fn sample(&self, render_time: f64) -> Option<SnapshotSample>;
    /// Limpia todo al recibir un Welcome nuevo (reinicio/reconexión).
    pub fn reset(&mut self);
}
```

- El reloj local es monotónico (`Instant` desde que se creó `NetClient`).
  Para cada snapshot se calcula `server_time - local_time`; el offset es el
  **máximo** de los últimos 2 s, porque un paquete retrasado llega con más
  reloj local y hace más pequeño ese valor. Así un pico de latencia no
  retrasa el render de forma permanente.
- `render_time = local_time + offset - INTERPOLATION_DELAY`. Con 30 Hz y
  100 ms se interpola entre 3 snapshots, suficiente para perder uno sin
  congelar.
- `sample` busca el par de snapshots que rodea `render_time`:
  - posición lineal;
  - yaw con interpolación por el camino corto (`wrap_yaw`);
  - pitch, flags de movimiento, vida, equipo, nombre y `move_dir` del snapshot
    más reciente;
  - si `render_time` cae antes del más viejo, se usa el más viejo;
  - si cae después del más nuevo, se extrapola con la velocidad hasta
    `MAX_EXTRAPOLATION` y luego se congela.
- Si la distancia entre dos snapshots del mismo jugador supera 6 bloques
  (respawn o teleport), no se interpola a través del mapa: se salta al nuevo.
- `smooth_remotes` deja de perseguir `p.pos` con un factor exponencial. Pasa a
  usar la posición interpolada y conserva el suavizado actual solo para
  `walk_amount`, `move_forward`, `move_side`, `body_yaw`, `crouch`, `slide` y
  `death`. La vida y la muerte siguen siendo autoritativas y sin interpolar.
- El audio posicional debe usar la pose renderizada, no `PlayerState.pos`
  directo, para que la voz no se adelante al modelo.
- En `sync_net`, al cambiar `generation` se llama a `buffer.reset()`, se
  reinicia el offset y se reconstruye el mundo base (ver más abajo).

La interpolación local (entre los dos últimos estados simulados del jugador
propio) es opcional en v6. El movimiento local se sigue simulando a 60 Hz y se
dibuja con el último estado; si se nota judder en monitores de 144 Hz, se puede
añadir después sin tocar el protocolo.

## Revisión del mundo y resync

Hoy `BlockChanged` se reenvía cada 5 s porque UDP puede perderlo. En v6:

- El servidor mantiene `world_revision: u32` en `run()`, empieza en 0 y sube
  **una vez por cada `SetBlock` aceptado** por un mod. La acción y el evento
  usan la misma revisión.
- `Snapshot.world_revision` y `Welcome.world_revision` llevan la revisión
  actual.
- El cliente mantiene `world_revision` local. Solo sube al aplicar un
  `BlockChanged` contiguo o un `WorldState` completo; un snapshot nunca
  adelanta la revisión local.
- Con cada snapshot:
  - si `snapshot.world_revision == local`, no hay nada pendiente;
  - si es mayor, marca `world_gap`; si el salto supera `local + 1`, pide
    `RequestWorld { known_revision }` de inmediato; si es exactamente
    `local + 1`, espera el `BlockChanged` y, si no llega en 250 ms, también
    pide resync. La petición se limita a una por segundo y no bloquea el render
    ni la simulación;
  - si es menor, es un snapshot reordenado: no cambia la revisión local.
- `BlockChanged` aplica el bloque solo si su revisión es exactamente
  `local + 1`; si es mayor, lo guarda en una cola acotada (32 entradas) y
  adelanta la petición, y si es menor o igual lo ignora. Así un paquete
  adelantado no deja un hueco permanente aunque el snapshot posterior ya tenga
  una revisión mayor. Es idempotente: aplicar dos veces el mismo bloque no
  duplica geometría.
- Al aceptar un `Hello` nuevo, si la revisión es > 0 el servidor envía el
  `WorldState` completo después del `Welcome`, para que el cliente entre ya
  sincronizado.
- `WorldState` se envía en fragmentos cuyo `ServerMsg` serializado no supera
  ~1200 bytes (objetivo 1000, con margen para IP/UDP). El fragmento 0 lleva el
  suelo; huecos y bloques se reparten en orden sin partir una entrada. Con los
  límites actuales de 4096 bloques y 256 huecos salen menos de 400 fragmentos,
  y un material de nombre corto deja muchos bloques por fragmento.
- El cliente acumula por revisión; solo aplica cuando tiene `parts` fragmentos.
  Si llega una revisión nueva antes de completar, descarta los trozos viejos y
  vuelve a pedir.
- Límites de validación en el cliente, alineados con los del servidor:
  `parts <= 1024`, `blocks <= 4096` en total, `holes <= 256`, coordenadas
  finitas, caja positiva, lado máximo 32 y centro dentro de ±512. Un
  `WorldState` inválido se rechaza y se registra; no se reconstruye la malla.
- Aplicar un `WorldState` sustituye `World` entero (suelo, huecos y bloques) y
  llama a `Renderer::replace_world`. El mapa base deja de ser una suposición
  permanente del cliente.
- Al cambiar de generación (servidor reiniciado), el cliente vuelve a
  `World::test_map()`, revisión 0, y espera el `WorldState` si hace falta.
  Esto evita que bloques de mods de la sesión anterior queden pegados.
- Se elimina `WORLD_SYNC_INTERVAL` y el reenvío periódico de bloques.

## Limpieza de duplicados

En v6 se eliminan:

- `ClientMsg::GrenadeThrow`: solo queda `ThrowGrenade`.
- `ServerMsg::GrenadeExplosion`: solo queda `GrenadeExplode`. Hoy el servidor
  manda las dos variantes del mismo evento y el cliente las une; es
  duplicación pura.
- El enum `Msg` de `common/src/protocol.rs`, que no se usa.
- El manejo doble en `client/src/app.rs` del evento de explosión.

Los eventos que no son estado (melee, granadas, chat, logs) siguen siendo
best-effort. La regla es que cada handler sea idempotente por id de entidad:
una explosión repetida no enciende dos flashes, un `GrenadeSpawn` repetido no
crea dos granadas. Lo que deba ser exacto (vida, posición, mundo) va en el
snapshot o en `WorldState`.

## Cambios por archivo

| Archivo | Cambio |
|---|---|
| `common/src/consts.rs` | `PROTOCOL_VERSION = 6`, `SNAPSHOT_HZ`, `SNAPSHOT_EVERY_TICKS`, límites de buffer. |
| `common/src/protocol.rs` | `Hello.session`, `Snapshot.seq/acked_input/world_revision`, `RequestWorld`, `WorldStateChunk`, limpieza de variantes y de `Msg`. |
| `server/src/session.rs` | `session: u64`, `input_seq: Option<u32>`, tests de `is_newer` y dedup. |
| `server/src/sim.rs` | Aceptar inputs secuenciados, `world_revision`, snapshots a 30 Hz por destinatario, `RequestWorld`, `WorldState`, quitar reenvío periódico. |
| `client/src/net/mod.rs` | Mandar `session`, asignar `seq`, ring de tiempos, procesar `acked_input`, `WorldState`, reset por generación. |
| `client/src/net/snapshot.rs` | Nuevo: buffer, offset de reloj, interpolación y pruebas. |
| `client/src/app.rs` | `smooth_remotes` con pose interpolada; sustituir mundo al recibir `WorldState`; reset de mundo en generación nueva; quitar el caso duplicado de explosión. |
| `server/tests/net_mechanics.rs` | Frecuencia de snapshots, ack, resync de mundo y regresión de TDM/dedicado. |
| `README.md` | Documentar v6 y el nuevo flujo de resync. |

## Pruebas y criterios de aceptación

Unitarias:

- `is_newer` con valores normales, wrap y diferencia de medio rango.
- `SnapshotBuffer`: rechaza duplicado y viejo, conserva el orden, interpola a
  mitad de dos snapshots, extrapola como máximo 100 ms, salta en teleport.
- Offset de reloj: un pico de latencia no desplaza el render de forma
  permanente.
- `input_seq`: aceptar 1, 2, 5; rechazar 4, 2 y 1; aceptar el wrap.
- `WorldState`: revisión vieja, fragmentos incompletos, bloque fuera de rango y
  material desconocido.
- `BlockChanged`: aplicar en orden 4→5, buffear 5→4, ignorar duplicados y
  detectar el hueco cuando el snapshot ya está en 5 y la local en 3.

Integración UDP:

- Dos clientes conectados: el servidor produce ~30 snapshots/s (contar en 1 s,
  tolerancia ±2).
- `acked_input` avanza y el cliente calcula un RTT parecido al de `Ping`.
- Un input duplicado o viejo no cambia el `InputCommand` aplicado.
- Un cliente que entra después de que un mod cree bloques recibe `WorldState`
  y ve la misma geometría; no depende de `BlockChanged`.
- Tras forzar un hueco de revisión (test con un mod de fixture), el cliente
  pide `RequestWorld`, recibe los fragmentos y converge; no hay duplicados.
- TDM y `--dedicated` siguen pasando los 4 tests actuales.

Manual:

- Dos clientes durante 5 minutos: los remotos se mueven suaves a 30 Hz, sin
  rubber-banding ni saltos en respawn.
- TAB muestra el ping medido por ack. El panel F3 conserva las métricas de
  sistema; los contadores de snapshots/pérdida/correcciones quedan para v6.1.
- Un bloque de mod aparece también tras reconectar y tras un reinicio de
  servidor.

## Riesgos

- **Latencia visual**: 30 Hz + 100 ms de interpolación retrasa a los remotos
  ~100 ms. El combate sigue siendo autoritativo y no debería notarse en LAN;
  si molesta, bajar el retraso a 66 ms o subir a 60 Hz solo en modo LAN.
- **Coste O(n²)**: snapshots por cliente escalan con jugadores × paquetes. Con
  el máximo de 10 no es problema; si se sube el aforo, volver a broadcast +
  ack compacto.
- **Mundo grande**: `WorldState` troceado evita datagramas gigantes, pero un
  cliente con pérdida alta puede tardar en reunir todos los fragmentos. El
  límite de 4096 bloques y la petición con backoff acotan el daño.
- **Replay**: no se implementa en v6. La corrección por umbral actual puede
  seguir dando tirones con latencia alta; v6.1 debería añadir historial por
  tick y re-simulación de los inputs no confirmados.

## Orden de implementación

1. Tipos, constantes y pruebas de secuencias/interpolación (sin tocar el bucle).
2. Servidor: inputs secuenciados, snapshots a 30 Hz y `acked_input`.
3. Cliente: buffer, offset, interpolación y RTT por ack.
4. Mundo: `world_revision`, `BlockChanged` con revisión, `RequestWorld` y
   `WorldState` troceado.
5. Limpieza de variantes duplicadas y documentación.
6. Pruebas de integración y prueba manual con dos clientes.
