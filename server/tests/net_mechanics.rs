//! Prueba de integración de las mecánicas autoritativas del servidor.
//!
//! Lanza el binario real y habla UDP/postcard como dos clientes. Comprueba
//! que el origen que manda el cliente se ignora, el cooldown de melee, la
//! muerte, el respawn manual/automático y el daño en radio de la granada.

use std::net::{SocketAddr, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use glam::Vec3;
use sf_common::consts::PROTOCOL_VERSION;
use sf_common::physics::InputCommand;
use sf_common::physics::movement::MovementFlags;
use sf_common::protocol::{ClientMsg, PlayerState, ServerMsg, Snapshot};

struct ServerGuard(Child);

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
    let server = Command::new(env!("CARGO_BIN_EXE_sf-server"))
        .args(["--bind", &format!("127.0.0.1:{port}"), "--name", "Probe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("lanzar sf-server");
    let _guard = ServerGuard(server);
    std::thread::sleep(Duration::from_millis(700));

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
