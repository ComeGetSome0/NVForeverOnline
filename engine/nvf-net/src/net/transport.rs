//! The link's transport, under the game's messages (`super::msg`): the UDP socket, the
//! encryption of every packet (`crate::secure`: a Noise handshake per address, then every
//! packet sealed) and the bytes counted each way. It knows nothing of players or of what
//! a packet says; `super::Session` keeps the peers, the reliable streams and the messages.
//! The packets go on a [`Wire`]: a UDP socket, one with noise, or a simulated network
//! (`super::wire`, online-server.md §26.52).

use crate::secure::{Links, Opened};
use super::wire::Wire;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// What a UDP packet costs on the wire beyond its payload (IPv4 and UDP headers).
const UDP_OVERHEAD: u64 = 28;

/// An address's counts are forgotten this long after it was last heard or sent to, once
/// no player is on it ([`Transport::prune`]; online-server.md §26.52: they were kept for
/// every address ever seen).
pub(super) const TRAFFIC_KEPT: Duration = Duration::from_secs(60);

/// Sealed packets and where each goes.
type Packets = Vec<(Vec<u8>, SocketAddr)>;

/// The wire, the encrypted links by address and the traffic.
pub(super) struct Transport {
    wire: RefCell<Wire>,
    /// The time of the tick under way (a simulated wire's packets go by it).
    now: Cell<Instant>,
    /// Bytes sent to and heard from each address (the perf lines), and when last.
    sent: RefCell<HashMap<SocketAddr, (u64, Instant)>>,
    heard: HashMap<SocketAddr, (u64, Instant)>,
    /// When this side began (the clock of the actor rounds).
    started: Instant,
    /// The encrypted links, by address.
    secure: RefCell<Links>,
    /// Sealed packets held for the network thread to send outside the session's lock
    /// (`Link`, online-server.md §26.73); `None`: each goes out at once.
    outbox: RefCell<Option<Packets>>,
}

impl Transport {
    /// A non-blocking socket, a new key pair (`set_identity` keeps a long-lived one).
    pub(super) fn new(sock: UdpSocket) -> std::io::Result<Self> {
        sock.set_nonblocking(true)?;
        Ok(Self::on(Wire::Udp(sock)))
    }

    /// On any wire (a simulated one: the tests).
    pub(super) fn on(wire: Wire) -> Self {
        Self { wire: RefCell::new(wire), now: Cell::new(Instant::now()), sent: RefCell::new(HashMap::new()), heard: HashMap::new(), started: Instant::now(), secure: RefCell::new(Links::new(crate::secure::Identity::generate())), outbox: RefCell::new(None) }
    }

    /// A second handle on a plain UDP socket (not a noisy or simulated wire), for sending
    /// [`Transport::take_outbox`]'s packets.
    pub(super) fn udp_clone(&self) -> Option<UdpSocket> {
        match &*self.wire.borrow() {
            Wire::Udp(s) => s.try_clone().ok(),
            _ => None,
        }
    }

    /// Hold the sealed packets for [`Transport::take_outbox`] (`true`), or send each at
    /// once again (`false`, the held ones first).
    pub(super) fn defer_sends(&self, on: bool) {
        if on {
            self.outbox.borrow_mut().get_or_insert_with(Vec::new);
            return;
        }
        let held = self.outbox.borrow_mut().take().unwrap_or_default();
        let now = self.now.get();
        for (bytes, to) in held {
            self.wire.borrow_mut().send_to(&bytes, to, now);
        }
    }

    /// The packets held since the last take, in their order.
    pub(super) fn take_outbox(&self) -> Packets {
        self.outbox.borrow_mut().as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// The tick under way is at `now`.
    pub(super) fn set_now(&self, now: Instant) {
        self.now.set(now);
    }

    /// The time the last tick was given.
    pub(super) fn now(&self) -> Instant {
        self.now.get()
    }

    /// Put noise on this side's packets both ways (netbot's `NVF_NETBOT_NOISE`).
    pub(super) fn set_noise(&mut self, noise: super::wire::Noise) {
        self.wire.get_mut().make_noisy(noise);
    }

    /// A noisy wire's counts (out, in).
    pub(super) fn noise_counts(&self) -> Option<(super::wire::PipeCounts, super::wire::PipeCounts)> {
        self.wire.borrow().noise_counts()
    }

    /// Forget the counts of addresses `keep` does not name that were quiet for
    /// [`TRAFFIC_KEPT`]; how many are kept.
    pub(super) fn prune_traffic(&mut self, keep: impl Fn(SocketAddr) -> bool, now: Instant) -> usize {
        let fresh = |a: &SocketAddr, at: &Instant| keep(*a) || now.saturating_duration_since(*at) < TRAFFIC_KEPT;
        self.sent.get_mut().retain(|a, (_, at)| fresh(a, at));
        self.heard.retain(|a, (_, at)| fresh(a, at));
        self.sent.get_mut().len().max(self.heard.len())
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
        self.wire.borrow().local_addr()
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
        self.wire.borrow_mut().send_to(&hello, to, self.now.get());
    }

    /// `plain` sealed for `to` and sent; nothing goes before the link is ready.
    pub(super) fn send(&self, plain: &[u8], to: SocketAddr, version: u16) {
        let Some(bytes) = self.secure.borrow_mut().seal(to, version, plain) else { return };
        self.send_sealed(bytes, to);
    }

    /// A packet of the encryption layer (sealed, or the handshake's) to `to`.
    pub(super) fn send_sealed(&self, bytes: Vec<u8>, to: SocketAddr) {
        let now = self.now.get();
        let mut sent = self.sent.borrow_mut();
        let e = sent.entry(to).or_insert((0, now));
        *e = (e.0 + bytes.len() as u64 + UDP_OVERHEAD, now);
        drop(sent);
        if let Some(held) = self.outbox.borrow_mut().as_mut() {
            held.push((bytes, to));
            return;
        }
        self.wire.borrow_mut().send_to(&bytes, to, now);
    }

    /// The next packet waiting, counted; `None` when none is.
    pub(super) fn receive(&mut self, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
        let now = self.now.get();
        let (n, from) = self.wire.get_mut().recv_from(buf, now)?;
        let e = self.heard.entry(from).or_insert((0, now));
        *e = (e.0 + n as u64 + UDP_OVERHEAD, now);
        Some((n, from))
    }

    /// A packet from `from` opened (`host`: this side is the host).
    pub(super) fn open(&self, from: SocketAddr, version: u16, bytes: &[u8], host: bool, now: Instant) -> Opened {
        self.secure.borrow_mut().open(from, version, bytes, host, now)
    }

    /// Bytes sent to and heard from `addr` so far.
    pub(super) fn traffic(&self, addr: SocketAddr) -> (u64, u64) {
        (self.sent.borrow().get(&addr).map_or(0, |e| e.0), self.heard.get(&addr).map_or(0, |e| e.0))
    }
}
