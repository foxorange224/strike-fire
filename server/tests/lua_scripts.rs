//! Prueba de integración: los scripts `.lua` del directorio `scripts/` del
//! servidor se cargan al arrancar y sus logs (info/warn/error) viajan al
//! cliente en `ServerMsg::ScriptLog`.

use std::net::UdpSocket;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use sf_common::consts::PROTOCOL_VERSION;
use sf_common::protocol::{ClientMsg, ServerMsg};

struct ServerGuard(Child);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Probe {
    sock: UdpSocket,
    server_addr: std::net::SocketAddr,
    saw_info: bool,
    saw_warn: bool,
    saw_error: bool,
}

impl Probe {
    fn new(server_addr: std::net::SocketAddr) -> Self {
        let sock = UdpSocket::bind("127.0.0.1:0").expect("bind");
        sock.set_nonblocking(true).unwrap();
        Self {
            sock,
            server_addr,
            saw_info: false,
            saw_warn: false,
            saw_error: false,
        }
    }

    fn handshake(&mut self) {
        let hello = ClientMsg::Hello {
            name: "probe".into(),
            version: PROTOCOL_VERSION,
            session: 1,
        };
        let bytes = postcard::to_allocvec(&hello).unwrap();
        self.sock.send_to(&bytes, self.server_addr).unwrap();
    }

    fn pump(&mut self) {
        let mut buf = [0u8; 65535];
        for _ in 0..20 {
            let Ok((n, _)) = self.sock.recv_from(&mut buf) else {
                break;
            };
            if let Ok(ServerMsg::ScriptLog { log }) = postcard::from_bytes::<ServerMsg>(&buf[..n]) {
                match log.level {
                    sf_common::script::ScriptLogLevel::Info => {
                        assert_eq!(log.message, "hola");
                        assert!(log.source.ends_with("a.lua"));
                        self.saw_info = true;
                    }
                    sf_common::script::ScriptLogLevel::Warn => {
                        assert_eq!(log.message, "atención");
                        assert!(log.source.ends_with("a.lua"));
                        self.saw_warn = true;
                    }
                    sf_common::script::ScriptLogLevel::Error => {
                        assert!(log.message.contains("b.lua"));
                        self.saw_error = true;
                    }
                }
            }
        }
    }
}

#[test]
fn los_scripts_lua_llegan_como_script_log() {
    let base = std::env::temp_dir().join(format!("sf_lua_it_{}", std::process::id()));
    let scripts = base.join("scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("a.lua"),
        "print('hola')\nsf.log('warn', 'atención')\n",
    )
    .unwrap();
    std::fs::write(scripts.join("b.lua"), "x = =").unwrap();

    let port = 27300 + (std::process::id() % 400) as u16;
    let server_addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_sf-server"))
        .args(["--bind", &format!("127.0.0.1:{port}")])
        .current_dir(&base)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("lanzar sf-server");
    let _guard = ServerGuard(server);
    std::thread::sleep(Duration::from_millis(700));

    let mut probe = Probe::new(server_addr);
    probe.handshake();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !(probe.saw_info && probe.saw_warn && probe.saw_error) && Instant::now() < deadline {
        probe.pump();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(probe.saw_info, "el script válido produjo un log info");
    assert!(probe.saw_warn, "el script válido produjo un log warn");
    assert!(probe.saw_error, "el script con error produjo un log error");
}
