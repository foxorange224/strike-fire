use crossbeam_channel::{Receiver, bounded};
use sf_common::protocol::ClientMsg;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub enum NetEvent {
    Packet { from: SocketAddr, msg: ClientMsg },
}

pub struct NetHandle {
    pub socket: UdpSocket,
    pub rx: Receiver<NetEvent>,
    /// Apagado del hilo receptor. En escritorio el proceso termina entero y
    /// no hace falta; con el servidor embebido en un hilo del cliente hay
    /// que liberar el puerto para poder volver a vincular después.
    stop: Arc<AtomicBool>,
}

impl Drop for NetHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn bind(addr: SocketAddr) -> std::io::Result<NetHandle> {
    let socket = UdpSocket::bind(addr)?;
    socket.set_nonblocking(true)?;
    let _ = socket.set_broadcast(true);
    let (tx, rx) = bounded(4096);
    let sock = socket.try_clone()?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        while !thread_stop.load(Ordering::Relaxed) {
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
    Ok(NetHandle { socket, rx, stop })
}

pub fn send_bytes(socket: &UdpSocket, to: SocketAddr, bytes: &[u8]) {
    let _ = socket.send_to(bytes, to);
}

pub fn send_msg(socket: &UdpSocket, to: SocketAddr, msg: &sf_common::protocol::ServerMsg) {
    if let Ok(bytes) = postcard::to_allocvec(msg) {
        send_bytes(socket, to, &bytes);
    }
}
