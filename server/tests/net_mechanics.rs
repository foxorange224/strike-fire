//! Prueba de integración de las mecánicas autoritativas del servidor.
//!
//! Lanza el binario real y habla UDP/postcard como dos clientes. Comprueba
//! que el origen que manda el cliente se ignora, el cooldown de melee, la
//! muerte, el respawn manual/automático y el daño en radio de la granada.

use std::net::{SocketAddr, UdpSocket};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use glam::Vec3;
use sf_common::chat::ServerAction;
use sf_common::consts::PROTOCOL_VERSION;
use sf_common::physics::InputCommand;
use sf_common::physics::movement::MovementFlags;
use sf_common::protocol::{ClientMsg, PlayerState, ServerMsg, Snapshot, Team};

struct ServerGuard(Child);

impl ServerGuard {
    /// `true` si el proceso terminó dentro del plazo. Se consulta sin esperar
    /// al `Drop` para distinguir un apagado limpio de un cuelgue.
    fn exited_within(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn is_running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Probe {
    port: u16,
    sock: UdpSocket,
    id: Option<u32>,
    latest: Option<Snapshot>,
    spawn_events: u32,
    explosion_events: u32,
    swings: u32,
    shutdown: bool,
    block_changes: Vec<(Vec3, String)>,
    chats: Vec<String>,
}

impl Probe {
    fn new(port: u16) -> Self {
        let sock = UdpSocket::bind("127.0.0.1:0").expect("bind cliente");
        sock.set_nonblocking(true).unwrap();
        Self {
            port,
            sock,
            id: None,
            latest: None,
            spawn_events: 0,
            explosion_events: 0,
            swings: 0,
            shutdown: false,
            block_changes: Vec::new(),
            chats: Vec::new(),
        }
    }

    fn addr(&self) -> SocketAddr {
        format!("127.0.0.1:{}", self.port).parse().unwrap()
    }

    fn send(&self, msg: &ClientMsg) {
        let bytes = postcard::to_allocvec(msg).unwrap();
        self.sock.send_to(&bytes, self.addr()).unwrap();
    }

    fn pump(&mut self) {
        let mut buf = [0u8; 65535];
        loop {
            match self.sock.recv_from(&mut buf) {
                Ok((n, _)) => match postcard::from_bytes::<ServerMsg>(&buf[..n]) {
                    Ok(ServerMsg::Welcome { id, .. }) => self.id = Some(id),
                    Ok(ServerMsg::Snapshot(s)) => self.latest = Some(s),
                    Ok(ServerMsg::GrenadeSpawn { .. }) => self.spawn_events += 1,
                    Ok(ServerMsg::GrenadeExplode { .. })
                    | Ok(ServerMsg::GrenadeExplosion { .. }) => self.explosion_events += 1,
                    Ok(ServerMsg::MeleeSwing { .. }) => self.swings += 1,
                    Ok(ServerMsg::ServerShutdown { .. }) => self.shutdown = true,
                    Ok(ServerMsg::BlockChanged { min, material, .. }) => {
                        self.block_changes.push((min, material))
                    }
                    Ok(ServerMsg::Chat { line }) => self.chats.push(line.text),
                    _ => {}
                },
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("recv: {e}"),
            }
        }
    }

    fn handshake(&mut self) {
        let hello = ClientMsg::Hello {
            name: "probe".into(),
            version: PROTOCOL_VERSION,
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            self.send(&hello);
            for _ in 0..10 {
                self.pump();
                if self.id.is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        panic!("sin Welcome");
    }

    fn me(&self) -> &PlayerState {
        let id = self.id.expect("id");
        self.latest
            .as_ref()
            .expect("snapshot")
            .players
            .iter()
            .find(|p| p.id == id)
            .expect("jugador propio en snapshot")
    }

    fn health(&self) -> f32 {
        self.me().health
    }
}

fn keepalive(a: &Probe, b: &Probe) {
    let neutral = InputCommand::default();
    a.send(&ClientMsg::Input(neutral));
    b.send(&ClientMsg::Input(neutral));
}

fn pump_both(a: &mut Probe, b: &mut Probe) {
    a.pump();
    b.pump();
}

fn wait_until(
    a: &mut Probe,
    b: &mut Probe,
    timeout: Duration,
    mut check: impl FnMut(&Probe, &Probe) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    let mut last_keepalive = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        pump_both(a, b);
        if last_keepalive.elapsed() >= Duration::from_millis(250) {
            keepalive(a, b);
            last_keepalive = Instant::now();
        }
        if check(a, b) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    false
}

fn keepalive3(a: &Probe, b: &Probe, c: &Probe) {
    let neutral = InputCommand::default();
    a.send(&ClientMsg::Input(neutral));
    b.send(&ClientMsg::Input(neutral));
    c.send(&ClientMsg::Input(neutral));
}

fn pump3(a: &mut Probe, b: &mut Probe, c: &mut Probe) {
    a.pump();
    b.pump();
    c.pump();
}

fn wait_until3(
    a: &mut Probe,
    b: &mut Probe,
    c: &mut Probe,
    timeout: Duration,
    mut check: impl FnMut(&Probe, &Probe, &Probe) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    let mut last_keepalive = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        pump3(a, b, c);
        if last_keepalive.elapsed() >= Duration::from_millis(250) {
            keepalive3(a, b, c);
            last_keepalive = Instant::now();
        }
        if check(a, b, c) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    false
}

/// Lanza el binario del servidor en un puerto aislado por proceso.
fn spawn_server(port: u16, extra: &[&str]) -> ServerGuard {
    spawn_server_in(port, extra, None)
}

/// Variante con directorio de trabajo: el servidor busca `mods/` junto al
/// ejecutable y, si no existe, en el directorio de trabajo.
fn spawn_server_in(port: u16, extra: &[&str], cwd: Option<&Path>) -> ServerGuard {
    let bind = format!("127.0.0.1:{port}");
    let mut args = vec!["--bind", bind.as_str(), "--name", "Probe"];
    args.extend_from_slice(extra);
    let mut command = Command::new(env!("CARGO_BIN_EXE_sf-server"));
    command
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command
            .current_dir(cwd)
            .env("SF_MODS_DIR", cwd.join("mods"));
    }
    let server = command.spawn().expect("lanzar sf-server");
    std::thread::sleep(Duration::from_millis(700));
    ServerGuard(server)
}

/// Yaw/pitch que apuntan del ojo de A al centro del torso de B. El servidor
/// usa esta orientación, no el campo `dir` del ataque.
fn aim_input(a: &Probe, b: &Probe) -> InputCommand {
    let me = a.me();
    let target = b.me();
    let origin = me.pos + Vec3::Y * me.eye_height;
    let delta = target.pos + Vec3::Y * 0.9 - origin;
    let len = delta.length().max(1e-6);
    InputCommand {
        yaw: (-delta.x).atan2(-delta.z).to_degrees(),
        pitch: (delta.y / len).asin().to_degrees(),
        ..Default::default()
    }
}

fn melee(a: &Probe, b: &Probe) {
    // El servidor solo acepta la dirección que coincide con su input. Se manda
    // primero la mirada y se deja un frame para que la procese.
    a.send(&ClientMsg::Input(aim_input(a, b)));
    std::thread::sleep(Duration::from_millis(15));
    // Origen y dirección absurdos a propósito: el servidor debe ignorarlos.
    a.send(&ClientMsg::MeleeAttack {
        origin: Vec3::splat(9999.0),
        dir: Vec3::NEG_Z,
    });
}

#[test]
fn mecanicas_autoritativas_por_udp() {
    // Un puerto distinto por proceso evita choques entre ejecuciones.
    let port = 27200 + (std::process::id() % 300) as u16;
    let _guard = spawn_server(port, &[]);

    let mut a = Probe::new(port);
    let mut b = Probe::new(port);
    a.handshake();
    b.handshake();

    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(2), |a, b| {
            a.latest
                .as_ref()
                .map(|s| s.players.len() >= 2)
                .unwrap_or(false)
                && b.latest
                    .as_ref()
                    .map(|s| s.players.len() >= 2)
                    .unwrap_or(false)
        }),
        "los dos jugadores no aparecen en los snapshots"
    );
    // A nace 0,05 por encima del suelo: hay que dejar que aterrice antes de
    // medir el daño normal. Si aún estuviera cayendo, el golpe sería de 20.
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(2), |a, b| {
            a.me().movement.has(MovementFlags::ON_GROUND)
                && b.me().movement.has(MovementFlags::ON_GROUND)
        }),
        "los jugadores no aterrizaron en el spawn"
    );
    let spawn_b = b.me().pos;

    // 1) El origen del cliente se ignora, el golpe hace 10 y empuja ~1 bloque.
    melee(&a, &b);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(700), |_, b| {
            (b.health() - 90.0).abs() < 0.01
        }),
        "el melee con origen falso no dañó al objetivo: {}",
        b.health()
    );
    // El retroceso es una velocidad que decae: la posición final tarda unos
    // 350 ms en llegar, no es un teletransporte de un bloque en un tick.
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(700), |_, b| {
            let pushed = b.me().pos - spawn_b;
            (pushed.x * pushed.x + pushed.z * pushed.z).sqrt() > 0.7
        }),
        "el golpe no empujó al objetivo lo suficiente"
    );
    let pushed = b.me().pos - spawn_b;
    let pushed_distance = (pushed.x * pushed.x + pushed.z * pushed.z).sqrt();
    assert!(
        (0.7..1.3).contains(&pushed_distance),
        "el retroceso se salió de rango: {pushed_distance:.3}"
    );
    assert!(b.swings > 0, "el ataque no se replicó a los demás clientes");

    // 2) Ráfaga inmediata: el cooldown del servidor la descarta.
    melee(&a, &b);
    std::thread::sleep(Duration::from_millis(120));
    pump_both(&mut a, &mut b);
    assert!(
        (b.health() - 90.0).abs() < 0.01,
        "el cooldown permitió dos golpes seguidos: {}",
        b.health()
    );

    // 3) Golpe en salto: el atacante está en el aire, así que hace 20.
    // Hay que respetar el cooldown del servidor y mantener el salto en cada
    // paquete: `wait_until` manda entradas neutras cada 250 ms y lo pisaría.
    std::thread::sleep(Duration::from_millis(380));
    let mut airborne = false;
    let jump_deadline = Instant::now() + Duration::from_millis(700);
    while Instant::now() < jump_deadline {
        pump_both(&mut a, &mut b);
        if !a.me().movement.has(MovementFlags::ON_GROUND) {
            airborne = true;
            break;
        }
        a.send(&ClientMsg::Input(InputCommand {
            jump: true,
            ..Default::default()
        }));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        airborne,
        "A no llegó a estar en el aire para probar el golpe en salto"
    );
    melee(&a, &b);
    a.send(&ClientMsg::Input(InputCommand::default()));
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(700), |_, b| {
            (b.health() - 70.0).abs() < 0.01
        }),
        "el golpe en salto no hizo 20 de daño: {}",
        b.health()
    );

    // 4) Muerte autoritativa y respawn manual tras el margen anti-teleport.
    // El servidor exige 500 ms desde la muerte para aceptar `Respawn`.
    b.send(&ClientMsg::Kill);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(700), |_, b| {
            b.health() <= 0.0
        }),
        "B no murió para probar el respawn manual"
    );
    std::thread::sleep(Duration::from_millis(550));
    b.send(&ClientMsg::Respawn);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(600), |_, b| {
            b.health() > 99.0
        }),
        "el respawn manual no revivió a B: {}",
        b.health()
    );
    assert!(
        (b.me().pos - spawn_b).length() < 0.35,
        "B no reapareció en su spawn: {:?} vs {:?}",
        b.me().pos,
        spawn_b
    );

    // 5) Granada autoritativa: cae a los pies de A y daña en radio. El `dir`
    // del paquete apunta a +X, pero la mirada del input apunta al suelo: si el
    // servidor usara el paquete, la granada no caería donde se espera.
    let before_a = a.health();
    let before_b = b.health();
    a.send(&ClientMsg::Input(InputCommand {
        pitch: -90.0,
        ..Default::default()
    }));
    std::thread::sleep(Duration::from_millis(15));
    a.send(&ClientMsg::ThrowGrenade {
        origin: Vec3::splat(-9999.0),
        dir: Vec3::X,
    });
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(5), |a, b| {
            a.health() < before_a - 20.0 && b.health() < before_b - 10.0
        }),
        "la granada no dañó a ambos: A {}→{}, B {}→{}",
        before_a,
        a.health(),
        before_b,
        b.health()
    );
    assert!(
        a.spawn_events > 0 && a.explosion_events >= 2,
        "faltan eventos de granada para A: spawn={} expl={}",
        a.spawn_events,
        a.explosion_events
    );
    assert!(
        b.spawn_events > 0 && b.explosion_events >= 2,
        "faltan eventos de granada para B: spawn={} expl={}",
        b.spawn_events,
        b.explosion_events
    );

    // 6) Auto-respawn del servidor a los 3 s.
    assert!(b.health() > 1.0, "B ya estaba muerto antes de la prueba");
    b.send(&ClientMsg::Kill);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(1000), |_, b| {
            b.health() <= 0.0
        }),
        "B no murió para probar el auto-respawn"
    );
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(5), |_, b| {
            b.health() > 99.0 && (b.me().pos - spawn_b).length() < 0.35
        }),
        "el auto-respawn no devolvió a B vivo a su spawn"
    );

    // 7) K autoritativo: el servidor mata y luego revive en el spawn.
    b.send(&ClientMsg::Kill);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_millis(700), |_, b| {
            b.health() <= 0.0
        }),
        "el suicidio autoritativo no mató a B: {}",
        b.health()
    );
    // Repetir K no debe acumular muertes ni reiniciar el respawn.
    b.send(&ClientMsg::Kill);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(5), |_, b| {
            b.health() > 99.0 && (b.me().pos - spawn_b).length() < 0.35
        }),
        "el auto-respawn tras K no devolvió a B a su spawn"
    );
}

#[test]
fn equipos_equilibrados_y_sin_fuego_amigo() {
    let port = 27600 + (std::process::id() % 200) as u16;
    let _guard = spawn_server(port, &["--mode", "teams"]);
    let mut a = Probe::new(port);
    let mut b = Probe::new(port);
    let mut c = Probe::new(port);
    a.handshake();
    b.handshake();
    c.handshake();

    assert!(
        wait_until3(&mut a, &mut b, &mut c, Duration::from_secs(3), |a, b, c| {
            a.latest.as_ref().is_some_and(|s| s.players.len() >= 3)
                && b.latest.as_ref().is_some_and(|s| s.players.len() >= 3)
                && c.latest.as_ref().is_some_and(|s| s.players.len() >= 3)
        }),
        "los tres jugadores no aparecen en los snapshots"
    );
    assert!(
        wait_until3(&mut a, &mut b, &mut c, Duration::from_secs(3), |a, b, c| {
            a.me().movement.has(MovementFlags::ON_GROUND)
                && b.me().movement.has(MovementFlags::ON_GROUND)
                && c.me().movement.has(MovementFlags::ON_GROUND)
        }),
        "los jugadores no aterrizaron"
    );

    // Primer servidor limpio: ids 1, 2 y 3. El reparto equilibrado deja a A y
    // C en el mismo equipo y a B en el contrario.
    assert_eq!(a.me().team, Team::Blue, "id 1 debería ser Azul");
    assert_eq!(b.me().team, Team::Red, "id 2 debería ser Rojo");
    assert_eq!(c.me().team, Team::Blue, "id 3 debería ser Azul");

    // Melee contra un enemigo: sigue haciendo daño normal.
    let before_b = b.health();
    melee(&a, &b);
    assert!(
        wait_until3(
            &mut a,
            &mut b,
            &mut c,
            Duration::from_millis(700),
            |_, b, _| { (b.health() - (before_b - 10.0)).abs() < 0.01 }
        ),
        "el melee contra un enemigo no hizo daño: {} → {}",
        before_b,
        b.health()
    );

    // Melee contra el compañero: debe descartarse antes de calcular el golpe.
    // Se espera el cooldown del servidor para que el ataque no se ignore por
    // cadencia y la prueba mida de verdad el filtro de equipo.
    std::thread::sleep(Duration::from_millis(400));
    let before_c = c.health();
    melee(&a, &c);
    std::thread::sleep(Duration::from_millis(400));
    pump3(&mut a, &mut b, &mut c);
    assert!(
        (c.health() - before_c).abs() < 0.01,
        "el melee dañó al compañero de equipo: {} → {}",
        before_c,
        c.health()
    );

    let before_a = a.health();
    let before_b = b.health();

    // Granada a los pies de A: debe dañarse a sí mismo y al enemigo B, pero
    // dejar intacto al compañero C.
    a.send(&ClientMsg::Input(InputCommand {
        pitch: -90.0,
        ..Default::default()
    }));
    std::thread::sleep(Duration::from_millis(15));
    a.send(&ClientMsg::ThrowGrenade {
        origin: Vec3::splat(-9999.0),
        dir: Vec3::X,
    });
    assert!(
        wait_until3(&mut a, &mut b, &mut c, Duration::from_secs(5), |a, b, _| {
            a.health() < before_a - 20.0 && b.health() < before_b - 10.0
        }),
        "la granada no dañó al lanzador o al enemigo: A {}→{}, B {}→{}, C {}",
        before_a,
        a.health(),
        before_b,
        b.health(),
        c.health()
    );
    pump3(&mut a, &mut b, &mut c);
    assert!(
        (c.health() - before_c).abs() < 0.01,
        "el compañero de equipo recibió fuego amigo: {} → {}",
        before_c,
        c.health()
    );
}

#[test]
fn el_servidor_dedicado_sigue_tras_irse_el_host() {
    let port = 27850 + (std::process::id() % 100) as u16;
    let mut guard = spawn_server(port, &["--dedicated"]);
    let mut a = Probe::new(port);
    let mut b = Probe::new(port);
    a.handshake();
    b.handshake();
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(2), |a, b| {
            a.latest.as_ref().is_some_and(|s| s.players.len() >= 2)
                && b.latest.as_ref().is_some_and(|s| s.players.len() >= 2)
        }),
        "los dos jugadores no aparecen en los snapshots"
    );

    // A fue el primero en entrar (sería el host en host & play). Al salir, el
    // servidor dedicado debe seguir vivo y dejar a B en partida.
    a.send(&ClientMsg::Disconnect);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(2), |_, b| {
            b.latest.as_ref().is_some_and(|s| s.players.len() == 1)
        }),
        "el servidor dedicado se apagó o no actualizó la lista al irse A"
    );
    assert!(
        guard.is_running(),
        "el proceso dedicado terminó al irse el primer jugador"
    );

    // El comando de apagado solo existe en host & play: en dedicado debe
    // rechazarse y el tick debe seguir avanzando.
    b.send(&ClientMsg::ServerCommand {
        action: ServerAction::Shutdown,
    });
    std::thread::sleep(Duration::from_millis(150));
    b.pump();
    let tick = b.latest.as_ref().expect("snapshot de B").tick;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut advanced = false;
    while Instant::now() < deadline {
        b.send(&ClientMsg::Input(InputCommand::default()));
        b.pump();
        if b.latest
            .as_ref()
            .is_some_and(|snapshot| snapshot.tick > tick)
        {
            advanced = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    assert!(
        advanced,
        "el servidor dedicado se apagó tras un /server shutdown de un cliente"
    );
    assert!(
        guard.is_running(),
        "el proceso dedicado terminó tras un /server shutdown de un cliente"
    );
}

#[test]
fn host_and_play_se_apaga_al_irse_el_host() {
    let port = 28000 + (std::process::id() % 150) as u16;
    let mut guard = spawn_server(port, &[]);
    let mut a = Probe::new(port);
    let mut b = Probe::new(port);
    a.handshake();
    b.handshake();
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(2), |a, b| {
            a.latest.as_ref().is_some_and(|s| s.players.len() >= 2)
                && b.latest.as_ref().is_some_and(|s| s.players.len() >= 2)
        }),
        "los dos jugadores no aparecen en los snapshots"
    );

    // Sin `--dedicated`, A es el host. Al desconectarse, el servidor avisa a
    // los demás y apaga el proceso.
    a.send(&ClientMsg::Disconnect);
    assert!(
        wait_until(&mut a, &mut b, Duration::from_secs(2), |_, b| b.shutdown),
        "B no recibió ServerShutdown al irse el host"
    );
    assert!(
        guard.exited_within(Duration::from_secs(2)),
        "el servidor host & play siguió vivo tras irse el host"
    );
}

#[test]
fn un_mod_lua_puro_del_servidor_cambia_el_mundo() {
    let root = std::env::temp_dir().join(format!("sf_server_mod_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mods = root.join("mods");
    let server_mod = mods.join("arena");
    let client_mod = mods.join("solo_cliente");
    std::fs::create_dir_all(&server_mod).unwrap();
    std::fs::create_dir_all(&client_mod).unwrap();
    std::fs::write(
        server_mod.join("mod.lua"),
        r#"
mod = {
    id = "arena_lua",
    name = "Arena Lua",
    kind = "addon",
    permissions = { "world.write", "chat" },
    client = false,
    server = true,
}
local announced = false
function mod.on_server_start(state)
    sf.world.set_block(-8, 0, -8, "piedra")
end
function mod.on_server_tick(state)
    if not announced then
        announced = true
        sf.chat("mod de servidor listo")
    end
end
"#,
    )
    .unwrap();
    std::fs::write(
        client_mod.join("mod.lua"),
        r#"
mod = {
    id = "solo_cliente",
    name = "Solo cliente",
    kind = "addon",
    permissions = { "world.write", "chat" },
    client = true,
    server = false,
}
function mod.on_server_start(state)
    sf.world.set_block(-16, 0, -16, "metal")
    sf.chat("no debería ejecutarse")
end
"#,
    )
    .unwrap();

    let port = 28200 + (std::process::id() % 100) as u16;
    let mut guard = spawn_server_in(port, &[], Some(&root));
    let mut a = Probe::new(port);
    a.handshake();

    // El cliente recibe el bloque del mod al conectarse (el servidor reenvía
    // los cambios autoritativos) y el chat del primer tick con jugadores.
    let stone = Vec3::new(-8.0, 0.0, -8.0);
    let metal = Vec3::new(-16.0, 0.0, -16.0);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_block = false;
    let mut saw_chat = false;
    while Instant::now() < deadline && !(saw_block && saw_chat) {
        a.send(&ClientMsg::Input(InputCommand::default()));
        a.pump();
        saw_block |= a
            .block_changes
            .iter()
            .any(|(min, material)| *min == stone && material == "stone");
        saw_chat |= a
            .chats
            .iter()
            .any(|text| text.contains("mod de servidor listo"));
        std::thread::sleep(Duration::from_millis(8));
    }

    assert!(
        saw_block,
        "el bloque del mod de servidor no llegó al cliente: {:?}",
        a.block_changes
    );
    assert!(
        saw_chat,
        "el chat del mod de servidor no llegó al cliente: {:?}",
        a.chats
    );
    assert!(
        a.block_changes.iter().all(|(min, _)| *min != metal),
        "un mod marcado server = false modificó el mundo"
    );
    assert!(
        guard.is_running(),
        "el servidor terminó al ejecutar un mod Lua puro"
    );
    let _ = std::fs::remove_dir_all(&root);
}
