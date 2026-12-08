//! The wire under the transport (online-server.md §26.52, the Online architecture's stage
//! 7): what carries the sealed packets between addresses.
//!
//! - **A UDP socket** ([`Wire::Udp`]), as a game and a server use.
//! - **The same socket through noise** ([`Wire::Noisy`], netbot's `NVF_NETBOT_NOISE`): each
//!   packet either way may be lost, doubled, held back (a delay and a jitter, which also
//!   reorders) and, coming in, squeezed through a narrow pipe ([`Noise::rate`]: a slow
//!   client), with a seeded generator so a run can be told again.
//! - **A simulated network** ([`SimNet`], tests): ports on one hub with its own clock that
//!   the test moves on ([`SimNet::advance`]); a packet arrives when its time has come, so a
//!   delay, a loss, a reordering or a slow client is played out without real seconds and
//!   without the local network's chances. The noise is set for all and for each
//!   destination ([`SimNet::set_noise`]).

use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashMap};
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most a narrow pipe ([`Noise::rate`]) holds back before it drops what comes [design:
/// a home router's buffer, a quarter of a second at its rate].
pub const PIPE_HOLD: Duration = Duration::from_millis(250);

/// What a wire does to the packets on it (none of it by default).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Noise {
    /// The share of packets lost (0 to 1).
    pub loss: f32,
    /// The share of packets that arrive twice.
    pub dup: f32,
    /// How long every packet takes, and up to how much longer one may (which reorders).
    pub delay: Duration,
    pub jitter: Duration,
    /// Bytes a second the pipe takes (`None`: no limit); past [`PIPE_HOLD`] of waiting, a
    /// packet is dropped.
    pub rate: Option<u32>,
    /// The generator's seed.
    pub seed: u64,
}

impl Noise {
    /// `loss=5,dup=2,delay=80,jitter=60,rate=20,seed=7`: percents, milliseconds, KB a
    /// second (netbot's `NVF_NETBOT_NOISE`). A part left out is none.
    pub fn parse(text: &str) -> Result<Noise, String> {
        let mut n = Noise { seed: 1, ..Noise::default() };
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = part.split_once('=').ok_or_else(|| format!("{part:?}: expected name=value"))?;
            let num: f64 = v.trim().parse().map_err(|_| format!("{part:?}: not a number"))?;
            if num < 0.0 {
                return Err(format!("{part:?}: below 0"));
            }
            match k.trim() {
                "loss" => n.loss = (num / 100.0).min(1.0) as f32,
                "dup" => n.dup = (num / 100.0).min(1.0) as f32,
                "delay" => n.delay = Duration::from_secs_f64(num / 1000.0),
                "jitter" => n.jitter = Duration::from_secs_f64(num / 1000.0),
                "rate" => n.rate = Some((num * 1024.0).max(1.0) as u32),
                "seed" => n.seed = num as u64,
                other => return Err(format!("{other:?}: not one of loss, dup, delay, jitter, rate, seed")),
            }
        }
        Ok(n)
    }

    /// Whether it does nothing.
    pub fn is_none(&self) -> bool {
        self.loss == 0.0 && self.dup == 0.0 && self.delay.is_zero() && self.jitter.is_zero() && self.rate.is_none()
    }
}

/// A small seeded generator (xorshift64*): the same seed, the same run.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// From 0 up to (not with) 1.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// A packet on its way: when it arrives, and its place in the order sent (ties).
struct Held {
    due: Instant,
    order: u64,
    bytes: Vec<u8>,
    from: SocketAddr,
}

impl PartialEq for Held {
    fn eq(&self, o: &Self) -> bool {
        (self.due, self.order) == (o.due, o.order)
    }
}
impl Eq for Held {}
impl PartialOrd for Held {
    fn partial_cmp(&self, o: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(o))
    }
}
impl Ord for Held {
    // The soonest first out of a max-heap.
    fn cmp(&self, o: &Self) -> CmpOrdering {
        (o.due, o.order).cmp(&(self.due, self.order))
    }
}

/// What a pipe did, for the tests' and netbot's lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipeCounts {
    pub put: u64,
    pub delivered: u64,
    pub lost: u64,
    pub doubled: u64,
    /// Dropped by a narrow pipe that was full.
    pub squeezed: u64,
}

/// One direction's noise and the packets held on it.
pub struct Pipe {
    noise: Noise,
    rng: Rng,
    order: u64,
    held: BinaryHeap<Held>,
    /// When a narrow pipe is free again.
    free_at: Option<Instant>,
    pub counts: PipeCounts,
}

impl Pipe {
    pub fn new(noise: Noise) -> Pipe {
        Pipe { rng: Rng::new(noise.seed), noise, order: 0, held: BinaryHeap::new(), free_at: None, counts: PipeCounts::default() }
    }

    pub fn set_noise(&mut self, noise: Noise) {
        self.noise = noise;
    }

    /// Packets held now.
    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// A packet put on the pipe at `now`.
    pub fn put(&mut self, now: Instant, bytes: &[u8], from: SocketAddr) {
        self.counts.put += 1;
        if self.noise.loss > 0.0 && self.rng.unit() < self.noise.loss {
            self.counts.lost += 1;
            return;
        }
        let copies = if self.noise.dup > 0.0 && self.rng.unit() < self.noise.dup { 2 } else { 1 };
        self.counts.doubled += copies - 1;
        for _ in 0..copies {
            let mut due = now + self.noise.delay;
            if !self.noise.jitter.is_zero() {
                due += self.noise.jitter.mul_f32(self.rng.unit());
            }
            if let Some(rate) = self.noise.rate {
                let start = self.free_at.map_or(due, |f| f.max(due));
                if start.saturating_duration_since(due) > PIPE_HOLD {
                    self.counts.squeezed += 1;
                    continue;
                }
                let takes = Duration::from_secs_f64(bytes.len() as f64 / rate as f64);
                self.free_at = Some(start + takes);
                due = start + takes;
            }
            self.order += 1;
            self.held.push(Held { due, order: self.order, bytes: bytes.to_vec(), from });
        }
    }

    /// The next packet due by `now`, soonest first.
    pub fn take(&mut self, now: Instant) -> Option<(Vec<u8>, SocketAddr)> {
        if self.held.peek().is_some_and(|h| h.due <= now) {
            let h = self.held.pop()?;
            self.counts.delivered += 1;
            return Some((h.bytes, h.from));
        }
        None
    }
}

/// The simulated network's hub: its clock, its ports and a pipe to each address.
struct Hub {
    now: Instant,
    next: u32,
    noise: Noise,
    each: HashMap<SocketAddr, Noise>,
    pipes: HashMap<SocketAddr, Pipe>,
}

/// A simulated network for the tests (module notes). Cheap to clone: every clone is the
/// same network.
#[derive(Clone)]
pub struct SimNet(Arc<Mutex<Hub>>);

impl SimNet {
    /// A quiet network whose clock starts now.
    pub fn new() -> SimNet {
        SimNet(Arc::new(Mutex::new(Hub { now: Instant::now(), next: 0, noise: Noise::default(), each: HashMap::new(), pipes: HashMap::new() })))
    }

    fn hub(&self) -> std::sync::MutexGuard<'_, Hub> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The network's clock.
    pub fn now(&self) -> Instant {
        self.hub().now
    }

    /// Move the clock on; the new time.
    pub fn advance(&self, by: Duration) -> Instant {
        let mut h = self.hub();
        h.now += by;
        h.now
    }

    /// A new port of its own (10.0.0.n:47960; `n` from 1).
    pub fn port(&self) -> SimPort {
        let mut h = self.hub();
        h.next += 1;
        let n = h.next;
        SimPort { net: self.clone(), addr: SocketAddr::from(([10, (n >> 16) as u8, (n >> 8) as u8, n as u8], 47960)) }
    }

    /// The noise of every packet to `to` (`None`: to every address without its own).
    pub fn set_noise(&self, to: Option<SocketAddr>, noise: Noise) {
        let mut h = self.hub();
        match to {
            Some(a) => {
                h.each.insert(a, noise);
                if let Some(p) = h.pipes.get_mut(&a) {
                    p.set_noise(noise);
                }
            }
            None => {
                h.noise = noise;
                let each = h.each.clone();
                for (a, p) in h.pipes.iter_mut() {
                    if !each.contains_key(a) {
                        p.set_noise(noise);
                    }
                }
            }
        }
    }

    /// What the pipe to `to` did so far, and the packets it holds now.
    pub fn counts(&self, to: SocketAddr) -> (PipeCounts, usize) {
        let h = self.hub();
        h.pipes.get(&to).map_or((PipeCounts::default(), 0), |p| (p.counts, p.len()))
    }

    fn send(&self, bytes: &[u8], from: SocketAddr, to: SocketAddr) {
        let mut h = self.hub();
        let now = h.now;
        let noise = h.each.get(&to).copied().unwrap_or(h.noise);
        let seed = noise.seed ^ u64::from(u32::from_be_bytes(match to.ip() {
            std::net::IpAddr::V4(v) => v.octets(),
            std::net::IpAddr::V6(_) => [0; 4],
        }));
        h.pipes.entry(to).or_insert_with(|| Pipe::new(Noise { seed, ..noise })).put(now, bytes, from);
    }

    fn receive(&self, at: SocketAddr) -> Option<(Vec<u8>, SocketAddr)> {
        let mut h = self.hub();
        let now = h.now;
        h.pipes.get_mut(&at)?.take(now)
    }
}

impl Default for SimNet {
    fn default() -> Self {
        SimNet::new()
    }
}

/// One address on a [`SimNet`].
#[derive(Clone)]
pub struct SimPort {
    net: SimNet,
    addr: SocketAddr,
}

impl SimPort {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Its network's clock.
    pub fn net_now(&self) -> Instant {
        self.net.now()
    }

    /// Put raw bytes on the network from this port (a test's junk).
    pub fn send_raw(&self, bytes: &[u8], to: SocketAddr) {
        self.net.send(bytes, self.addr, to);
    }
}

/// What carries a transport's packets (module notes).
pub(super) enum Wire {
    Udp(UdpSocket),
    Noisy { sock: UdpSocket, out: Box<Pipe>, inn: Box<Pipe> },
    Sim(SimPort),
}

impl Wire {
    /// Put `noise` on a socket's packets both ways (a simulated port keeps its network's).
    pub(super) fn make_noisy(&mut self, noise: Noise) {
        let sock = match self {
            Wire::Udp(s) | Wire::Noisy { sock: s, .. } => s.try_clone(),
            Wire::Sim(_) => return,
        };
        if let Ok(sock) = sock {
            *self = Wire::Noisy { sock, out: Box::new(Pipe::new(noise)), inn: Box::new(Pipe::new(Noise { seed: noise.seed.wrapping_add(1), ..noise })) };
        }
    }

    pub(super) fn local_addr(&self) -> std::io::Result<SocketAddr> {
        match self {
            Wire::Udp(s) | Wire::Noisy { sock: s, .. } => s.local_addr(),
            Wire::Sim(p) => Ok(p.addr),
        }
    }

    pub(super) fn send_to(&mut self, bytes: &[u8], to: SocketAddr, now: Instant) {
        match self {
            Wire::Udp(s) => {
                let _ = s.send_to(bytes, to);
            }
            // The out pipe keeps each packet's destination where a packet heard keeps its
            // sender.
            Wire::Noisy { sock, out, .. } => {
                out.put(now, bytes, to);
                Self::flush(sock, out, now);
            }
            Wire::Sim(p) => p.net.send(bytes, p.addr, to),
        }
    }

    /// A noisy socket's held packets that are due go out, each to its destination.
    fn flush(sock: &UdpSocket, out: &mut Pipe, now: Instant) {
        while let Some((bytes, to)) = out.take(now) {
            let _ = sock.send_to(&bytes, to);
        }
    }

    /// The next packet for this side at `now`.
    pub(super) fn recv_from(&mut self, buf: &mut [u8], now: Instant) -> Option<(usize, SocketAddr)> {
        match self {
            Wire::Udp(s) => udp_recv(s, buf),
            Wire::Noisy { sock, out, inn } => {
                Self::flush(sock, out, now);
                while let Some((n, from)) = udp_recv(sock, buf) {
                    inn.put(now, &buf[..n], from);
                }
                let (bytes, from) = inn.take(now)?;
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                Some((n, from))
            }
            Wire::Sim(p) => {
                let (bytes, from) = p.net.receive(p.addr)?;
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                Some((n, from))
            }
        }
    }

    /// A noisy socket's two pipes' counts (out, in).
    pub(super) fn noise_counts(&self) -> Option<(PipeCounts, PipeCounts)> {
        match self {
            Wire::Noisy { out, inn, .. } => Some((out.counts, inn.counts)),
            _ => None,
        }
    }
}

fn udp_recv(s: &UdpSocket, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
    loop {
        match s.recv_from(buf) {
            Ok(r) => return Some(r),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return None,
            // Windows reports an ICMP "port unreachable" from an earlier send as an error
            // on a later receive (WSAECONNRESET); it says nothing about any packet.
            Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(n: u8) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, n], 1))
    }

    #[test]
    fn noise_reads_its_parts() {
        let n = Noise::parse("loss=5, dup=2,delay=80,jitter=60,rate=20,seed=9").unwrap();
        assert_eq!((n.loss, n.dup, n.delay, n.jitter, n.rate, n.seed), (0.05, 0.02, Duration::from_millis(80), Duration::from_millis(60), Some(20 * 1024), 9));
        assert!(Noise::parse("lost=5").is_err() && Noise::parse("loss").is_err() && Noise::parse("loss=-1").is_err());
        assert!(Noise::parse("").unwrap().is_none());
    }

    #[test]
    fn a_pipe_delays_reorders_and_is_told_again_by_its_seed() {
        let run = |seed| {
            let t = Instant::now();
            let mut p = Pipe::new(Noise { delay: Duration::from_millis(50), jitter: Duration::from_millis(40), loss: 0.2, dup: 0.1, seed, ..Noise::default() });
            for i in 0..200u8 {
                p.put(t, &[i], a(1));
            }
            assert!(p.take(t + Duration::from_millis(49)).is_none(), "nothing before the delay");
            let mut got = Vec::new();
            while let Some((b, _)) = p.take(t + Duration::from_millis(100)) {
                got.push(b[0]);
            }
            (got, p.counts)
        };
        let (got, counts) = run(3);
        assert_eq!(run(3).0, got, "the same seed, the same run");
        assert!(got.windows(2).any(|w| w[0] > w[1]), "reordered");
        assert!(counts.lost > 10 && counts.doubled > 3 && counts.delivered as usize == got.len());
    }

    #[test]
    fn a_narrow_pipe_delivers_at_its_rate_and_drops_past_its_hold() {
        let t = Instant::now();
        // 10 KB a second: a 1000-byte packet takes 0.1 s; 2.5 of them fill the hold.
        let mut p = Pipe::new(Noise { rate: Some(10_000), ..Noise::default() });
        for _ in 0..10 {
            p.put(t, &[0; 1000], a(1));
        }
        assert!(p.counts.squeezed >= 6, "{:?}", p.counts);
        let mut n = 0;
        while p.take(t + Duration::from_millis(150)).is_some() {
            n += 1;
        }
        assert_eq!(n, 1, "one packet in 0.15 s");
    }

    #[test]
    fn a_simulated_network_delivers_by_its_own_clock() {
        let net = SimNet::new();
        let (x, y) = (net.port(), net.port());
        net.set_noise(Some(y.addr()), Noise { delay: Duration::from_millis(30), ..Noise::default() });
        let (mut wx, mut wy) = (Wire::Sim(x.clone()), Wire::Sim(y.clone()));
        wx.send_to(b"hi", y.addr(), net.now());
        let mut buf = [0u8; 16];
        assert!(wy.recv_from(&mut buf, net.now()).is_none());
        net.advance(Duration::from_millis(30));
        assert_eq!(wy.recv_from(&mut buf, net.now()), Some((2, x.addr())));
        assert_eq!(&buf[..2], b"hi");
    }
}
