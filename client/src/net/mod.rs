use crossbeam_channel::{bounded, Receiver, Sender};
use sf_common::protocol::{ClientMsg, ServerMsg};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};

pub struct NetClient {
    pub socket: UdpSocket,
    pub server: SocketAddr,
    pub latest: Arc<Mutex<Option<sf_common::protocol::Snapshot>>>,
    pub rx: Receiver<ServerMsg>,
    pub id: Arc<Mutex<Option<u32>>>,
}

impl NetClient {
    pub fn connect(server: SocketAddr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        let (tx, rx) = bounded(1024);
        let latest = Arc::new(Mutex::new(None));
        let id = Arc::new(Mutex::new(None));
        let sock = socket.try_clone()?;
        let latest2 = latest.clone();
        let id2 = id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 65535];
            loop {
                match sock.recv_from(&mut buf) {
                    Ok((n, _)) => {
                        if let Ok(msg) = postcard::from_bytes::<ServerMsg>(&buf[..n]) {
                            match &msg {
                                ServerMsg::Welcome { id: wid, .. } => {
                                    *id2.lock().unwrap() = Some(*wid);
                                }
                                ServerMsg::Snapshot(s) => {
                                    *latest2.lock().unwrap() = Some(s.clone());
                                }
                                _ => {}
                            }
                            let _ = tx.send(msg);
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Err(_) => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }
        });
        // send hello
        let hello = ClientMsg::Hello { name: "player".into(), version: 1u8 };
        if let Ok(b) = postcard::to_allocvec(&hello) {
            let _ = socket.send_to(&b, server);
        }
        Ok(Self { socket, server, latest, rx, id })
    }

    pub fn send_input(&self, cmd: &sf_common::physics::input::InputCommand) {
        let msg = ClientMsg::Input(cmd.clone());
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    pub fn send_melee(&self, origin: glam::Vec3, dir: glam::Vec3) {
        let msg = ClientMsg::MeleeAttack { origin, dir };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    pub fn send_grenade(&self, origin: glam::Vec3, dir: glam::Vec3) {
        let msg = ClientMsg::ThrowGrenade { origin, dir };
        if let Ok(b) = postcard::to_allocvec(&msg) {
            let _ = self.socket.send_to(&b, self.server);
        }
    }

    pub fn latest_snapshot(&self) -> Option<sf_common::protocol::Snapshot> {
        self.latest.lock().unwrap().clone()
    }

    pub fn id(&self) -> Option<u32> {
        *self.id.lock().unwrap()
    }
}

pub const DISCOVERY_PORT: u16 = 27016;

pub fn discover_lan(timeout_ms: u64) -> Vec<(String, std::net::SocketAddr)> {
    let mut out: Vec<(String, std::net::SocketAddr)> = Vec::new();
    let sock = match std::net::UdpSocket::bind(format!("0.0.0.0:{}", DISCOVERY_PORT)) {
        Ok(s) => s,
        Err(_) => return out,
    };
    let _ = sock.set_read_timeout(Some(std::time::Duration::from_millis(timeout_ms)));
    let mut buf = [0u8; 1024];
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(timeout_ms) {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                let parts: Vec<&str> = text.split_whitespace().collect();
                if parts.len() >= 3 && parts[0] == "STRIKEFIRE_SERVER" {
                    if let Ok(port) = parts[parts.len() - 1].parse::<u16>() {
                        let name = parts[1..parts.len() - 1].join(" ");
                        let addr = std::net::SocketAddr::new(from.ip(), port);
                        if !out.iter().any(|(_, a)| *a == addr) {
                            out.push((name, addr));
                        }
                    }
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {
                break;
            }
            Err(_) => break,
        }
    }
    out
}
