//! The link's transport, under the game's messages (`super::msg`): the UDP socket, the
//! encryption of every packet (`crate::secure`: a Noise handshake per address, then every
//! packet sealed) and the bytes counted each way. It knows nothing of players or of what
//! a packet says; `super::Session` keeps the peers, the reliable streams and the messages.

use crate::secure::{Links, Opened};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::time::Instant;

/// What a UDP packet costs on the wire beyond its payload (IPv4 and UDP headers).
const UDP_OVERHEAD: u64 = 28;

/// The socket, the encrypted links by address and the traffic.
pub(super) struct Transport {
    sock: UdpSocket,
    /// Bytes sent to and heard from each address (the perf lines).
    sent: RefCell<HashMap<SocketAddr, u64>>,
    heard: HashMap<SocketAddr, u64>,
    /// When this side began (the clock of the actor rounds).
    started: Instant,
    /// The encrypted links, by address.
    secure: RefCell<Links>,
}

impl Transport {
    /// A non-blocking socket, a new key pair (`set_identity` keeps a long-lived one).
    pub(super) fn new(sock: UdpSocket) -> std::io::Result<Self> {
        sock.set_nonblocking(true)?;
        Ok(Self { sock, sent: RefCell::new(HashMap::new()), heard: HashMap::new(), started: Instant::now(), secure: RefCell::new(Links::new(crate::secure::Identity::generate())) })
    }

    pub(super) fn set_identity(&mut self, id: crate::secure::Identity) {
        let guard = self.secure.borrow().guard();
        let mut links = Links::new(id);
        links.set_guard(guard);
        self.secure = RefCell::new(links);
    }

    /// A host's limits on handshakes (`crate::secure::Guard`).
    pub(super) fn set_guard(&mut self, guard: crate::secure::Guard) {
        self.secure.borrow_mut().set_guard(guard);
    }

    pub(super) fn guard(&self) -> crate::secure::Guard {
        self.secure.borrow().guard()
    }

    /// What the guard refused so far, and the links kept now.
    pub(super) fn guard_counts(&self) -> (crate::secure::Counts, usize) {
        let s = self.secure.borrow();
        (s.counts(), s.len())
    }

    /// A host's: forget the links no player is heard on (`crate::secure::Links::prune`).
    pub(super) fn prune(&self, keep: impl Fn(SocketAddr) -> bool, now: Instant) {
        self.secure.borrow_mut().prune(keep, now);
    }

    /// The key the peer at `addr` must have.
    pub(super) fn pin(&mut self, addr: SocketAddr, key: Vec<u8>) {
        self.secure.borrow_mut().pin(addr, key);
    }

    pub(super) fn public_key(&self) -> Vec<u8> {
        self.secure.borrow().public().to_vec()
    }

    pub(super) fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.sock.local_addr()
    }

    /// Milliseconds since this side began.
    pub(super) fn millis(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    /// Whether the encrypted link with `to` is ready.
    pub(super) fn ready(&self, to: SocketAddr) -> bool {
        self.secure.borrow().ready(to)
    }

    /// Ask `to` for the handshake (again).
    pub(super) fn ask_handshake(&self, to: SocketAddr, version: u16) {
        let hello = self.secure.borrow_mut().hello(to, version);
        let _ = self.sock.send_to(&hello, to);
    }

    /// `plain` sealed for `to` and sent; nothing goes before the link is ready.
    pub(super) fn send(&self, plain: &[u8], to: SocketAddr, version: u16) {
        let Some(bytes) = self.secure.borrow_mut().seal(to, version, plain) else { return };
        self.send_sealed(bytes, to);
    }

    /// A packet of the encryption layer (sealed, or the handshake's) to `to`.
    pub(super) fn send_sealed(&self, bytes: Vec<u8>, to: SocketAddr) {
        *self.sent.borrow_mut().entry(to).or_default() += bytes.len() as u64 + UDP_OVERHEAD;
        let _ = self.sock.send_to(&bytes, to);
    }

    /// The next packet waiting, counted; `None` when none is.
    pub(super) fn receive(&mut self, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
        loop {
            match self.sock.recv_from(buf) {
                Ok((n, from)) => {
                    *self.heard.entry(from).or_default() += n as u64 + UDP_OVERHEAD;
                    return Some((n, from));
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return None,
                // Windows reports an ICMP "port unreachable" from an earlier send as an error
                // on a later receive (WSAECONNRESET); it says nothing about any packet.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                Err(_) => return None,
            }
        }
    }

    /// A packet from `from` opened (`host`: this side is the host).
    pub(super) fn open(&self, from: SocketAddr, version: u16, bytes: &[u8], host: bool, now: Instant) -> Opened {
        self.secure.borrow_mut().open(from, version, bytes, host, now)
    }

    /// Bytes sent to and heard from `addr` so far.
    pub(super) fn traffic(&self, addr: SocketAddr) -> (u64, u64) {
        (self.sent.borrow().get(&addr).copied().unwrap_or(0), self.heard.get(&addr).copied().unwrap_or(0))
    }
}
