use crossbeam_channel::{bounded, Receiver, Sender};
use sf_common::protocol::ClientMsg;
use std::net::{SocketAddr, UdpSocket};

pub enum NetEvent {
    Packet { from: SocketAddr, msg: ClientMsg },
}

pub struct NetHandle {
    pub socket: UdpSocket,
    pub rx: Receiver<NetEvent>,
    pub tx_in: Sender<NetEvent>,
}

pub fn bind(addr: SocketAddr) -> std::io::Result<NetHandle> {
    let socket = UdpSocket::bind(addr)?;
    socket.set_nonblocking(true)?;
    let _ = socket.set_broadcast(true);
    let (tx, rx) = bounded(4096);
    let sock = socket.try_clone()?;
    std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        loop {
            match sock.recv_from(&mut buf) {
                Ok((n, from)) => {
                    if let Ok(msg) = postcard::from_bytes::<ClientMsg>(&buf[..n]) {
                        let _ = tx.send(NetEvent::Packet { from, msg });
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
    Ok(NetHandle {
        socket,
        rx,
        tx_in: bounded(1).0,
    })
}

pub fn send_msg(socket: &UdpSocket, to: SocketAddr, msg: &sf_common::protocol::ServerMsg) {
    if let Ok(bytes) = postcard::to_allocvec(msg) {
        let _ = socket.send_to(&bytes, to);
    }
}
