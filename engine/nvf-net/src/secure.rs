//! The link's encryption (docs/design/online-server.md §17.1, phase A1): every packet after
//! a handshake is authenticated and encrypted, so nothing a player sends (a password, the
//! session token) can be read or changed on the way.
//!
//! - **The handshake** is the Noise protocol's NX pattern ([`PATTERN`]): the joining game
//!   sends an ephemeral key ([`kind::HELLO`]); the host answers with its own ephemeral key
//!   and its long-lived one, encrypted ([`kind::ANSWER`]). The joining game learns the
//!   host's key from it and checks it against the one it pinned (a game that keeps the
//!   keys of the hosts it joined refuses one whose key changed, as SSH does: the caller's,
//!   [`Links::pin`]).
//! - **A packet** after it is [`kind::SEALED`]: its number (counting up from 0 each way)
//!   and the ciphertext of the plain packet, which carries its own magic and version as
//!   before. The number is the nonce (the transport is stateless, so a lost or late UDP
//!   packet breaks nothing); one already opened, or older than [`WINDOW`] numbers, is
//!   dropped (no replay).
//! - **A host that cannot open a packet** (it started again and forgot the link) answers
//!   [`kind::RESET`] in the clear; the joining game starts a new handshake. A host that hears
//!   the same handshake twice (one resent while the answer was on the way) answers with the
//!   answer it gave, so both sides keep the same keys.
//! - **A flood of handshakes** (online-server.md §26.2) costs the host little: a first
//!   message without a cookie gets only [`kind::COOKIE`], a keyed hash of the sender's
//!   address, its ephemeral key and the time ([`COOKIE_SECS`]), shorter than the message,
//!   and kept nowhere. The joining game sends its first message again with the cookie, and
//!   only then does the host work out keys and keep a link: an address that cannot hear
//!   (a forged one) costs it one hash, and it never sends more than it heard to one. Then
//!   the handshakes an address may make ([`Guard::per_address`]: a burst, then a rate; the
//!   server's own PC, loopback, is not limited unless [`Guard::loopback`]), those of everyone
//!   ([`Guard::all`]), the resets ([`RESETS`]) and the links kept ([`Guard::links`]) are
//!   limited, and a link no player is heard on is forgotten after [`HALF_OPEN`]
//!   ([`Links::prune`]). [`Links::counts`] says what was refused.
//!
//! Wire: the plain packets' magic `NVCO` and version, then one of the kinds below (none of
//! them a message kind of `crate::net`).

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

/// The Noise pattern and its primitives [documented: noiseprotocol.org, "The Noise Protocol
/// Framework", revision 34, §7.4 NX, §12 names].
pub const PATTERN: &str = "Noise_NX_25519_ChaChaPoly_BLAKE2s";

/// The header's length: the magic, the version (two bytes, little-endian) and the kind.
pub const HEADER: usize = 7;

/// Packets of the layer (after the magic and the version).
pub mod kind {
    /// Joining game to host: the handshake's first message.
    pub const HELLO: u8 = 0xF0;
    /// Host to joining game: the handshake's answer.
    pub const ANSWER: u8 = 0xF1;
    /// Either way: a sealed packet (its number, then the ciphertext).
    pub const SEALED: u8 = 0xF2;
    /// Host to joining game, in the clear: no link with this address; handshake again.
    pub const RESET: u8 = 0xF3;
    /// Host to joining game, in the clear: send the first message again with this cookie.
    pub const COOKIE: u8 = 0xF4;
}

/// A first message's ephemeral key (X25519), and the cookie's bytes after it.
pub const EPHEMERAL: usize = 32;
pub const COOKIE_LEN: usize = 16;
/// How long a cookie is good for: the span it was made in and the one after it.
pub const COOKIE_SECS: u64 = 30;
/// How long a host keeps a link no player is heard on.
pub const HALF_OPEN: Duration = Duration::from_secs(15);
/// Resets a host sends (burst, a second): each answers a packet it could not open.
pub const RESETS: (f32, f32) = (100.0, 50.0);

/// A host's limits on handshakes (module notes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guard {
    /// One address's handshakes: at once, then a second.
    pub per_address: (f32, f32),
    /// Everyone's handshakes: at once, then a second.
    pub all: (f32, f32),
    /// The most links a host keeps.
    pub links: usize,
    /// Whether the server's own PC (loopback) is limited as any address is (a test aid's).
    pub loopback: bool,
}

impl Default for Guard {
    fn default() -> Self {
        // [design] A player's game makes one handshake a join, a few more if the server
        // starts again; the bursts take a room of players joining at once.
        Guard { per_address: (8.0, 1.0), all: (200.0, 100.0), links: 4 * crate::net::MAX_GUESTS + 256, loopback: false }
    }
}

/// What a host's guard refused or answered since it began (module notes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// First messages answered with a cookie (none kept).
    pub cookies: u64,
    /// Handshakes refused: too many from one address, from everyone, links full.
    pub per_address: u64,
    pub all: u64,
    pub full: u64,
    /// Links forgotten with no player heard on them.
    pub half_open: u64,
    /// Resets not sent (too many).
    pub resets: u64,
}

/// A token bucket: `burst` at once, then `rate` a second.
#[derive(Clone, Copy)]
struct Bucket {
    tokens: f32,
    at: Instant,
}

impl Bucket {
    fn take(slot: &mut Option<Bucket>, (burst, rate): (f32, f32), now: Instant) -> bool {
        let b = slot.get_or_insert(Bucket { tokens: burst, at: now });
        b.tokens = (b.tokens + now.saturating_duration_since(b.at).as_secs_f32() * rate).min(burst);
        b.at = now;
        if b.tokens < 1.0 {
            return false;
        }
        b.tokens -= 1.0;
        true
    }
}

/// How far behind the newest a packet's number may be and still be opened.
pub const WINDOW: u64 = 1024;

/// The bytes a sealed packet adds: header (4 + 1 + 1), number (8) and the tag (16).
pub const OVERHEAD: usize = 6 + 8 + 16;

/// A long-lived key pair (X25519): a host's, kept in its home.
#[derive(Clone)]
pub struct Identity {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

impl Identity {
    /// A new key pair.
    pub fn generate() -> Identity {
        let k = snow::Builder::new(PATTERN.parse().expect("the pattern is valid")).generate_keypair().expect("a key pair is made");
        Identity { private: k.private, public: k.public }
    }

    /// The key pair of a private key kept before (32 bytes).
    pub fn from_private(private: &[u8]) -> Option<Identity> {
        if private.len() != 32 {
            return None;
        }
        let mut k = [0u8; 32];
        k.copy_from_slice(private);
        let public = x25519_public(&k);
        Some(Identity { private: private.to_vec(), public })
    }

    /// The private key as hex, to keep.
    pub fn private_hex(&self) -> String {
        hex(&self.private)
    }
}

/// The public key of an X25519 private key: the handshake of a throwaway initiator that
/// uses it as its static key gives it back [design: snow has no call for it].
fn x25519_public(private: &[u8; 32]) -> Vec<u8> {
    // Noise's XN lets the initiator send its static key in the handshake's last message;
    // the responder reads it back.
    let params: snow::params::NoiseParams = "Noise_XN_25519_ChaChaPoly_BLAKE2s".parse().expect("valid");
    let mut i = snow::Builder::new(params.clone()).local_private_key(private).expect("key").build_initiator().expect("initiator");
    let mut r = snow::Builder::new(params).build_responder().expect("responder");
    let (mut a, mut b) = ([0u8; 256], [0u8; 256]);
    let n = i.write_message(&[], &mut a).expect("1");
    r.read_message(&a[..n], &mut b).expect("1");
    let n = r.write_message(&[], &mut a).expect("2");
    i.read_message(&a[..n], &mut b).expect("2");
    let n = i.write_message(&[], &mut a).expect("3");
    r.read_message(&a[..n], &mut b).expect("3");
    r.get_remote_static().expect("sent").to_vec()
}

/// Bytes as lower-case hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Hex as bytes.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// A key's short fingerprint, for logs and the address card: its first 8 bytes in hex.
pub fn fingerprint(key: &[u8]) -> String {
    hex(&key[..key.len().min(8)])
}

/// Numbers already opened: the newest, and a bit for each of the [`WINDOW`] below it.
#[derive(Default)]
struct Replay {
    newest: Option<u64>,
    seen: std::collections::VecDeque<u64>,
}

impl Replay {
    /// Whether `n` is new (and is now seen).
    fn take(&mut self, n: u64) -> bool {
        if let Some(top) = self.newest {
            if n + WINDOW <= top || self.seen.contains(&n) {
                return false;
            }
        }
        self.newest = Some(self.newest.map_or(n, |t| t.max(n)));
        self.seen.push_back(n);
        let top = self.newest.unwrap_or(n);
        while self.seen.front().is_some_and(|&f| f + WINDOW <= top) {
            self.seen.pop_front();
        }
        while self.seen.len() > WINDOW as usize {
            self.seen.pop_front();
        }
        true
    }
}

enum State {
    /// This game asked (its handshake's first message, kept to send again).
    Asking { hs: Box<snow::HandshakeState>, hello: Vec<u8> },
    /// Ready: each way's next number, the numbers heard; the host keeps the handshake's
    /// first message (its ephemeral key) and its answer, to answer a resent one the same,
    /// and when it was made.
    Ready { t: Box<snow::StatelessTransportState>, next: u64, heard: Replay, answered: Option<(Vec<u8>, Vec<u8>)>, remote: Vec<u8>, made: Instant },
}

/// What [`Links::open`] made of a packet.
#[derive(Debug, PartialEq)]
pub enum Opened {
    /// A plain packet to read (from inside a sealed one).
    Plain(Vec<u8>),
    /// A packet of the layer's own to send back to the sender, in the clear.
    Reply(Vec<u8>),
    /// The handshake with the sender is done: its long-lived key (a host's).
    Ready(Vec<u8>),
    /// The sender's key is not the one pinned for it: nothing is taken from it.
    KeyChanged { pinned: Vec<u8>, heard: Vec<u8> },
    /// The host forgot the link: handshake again.
    Reset,
    /// An answer from an address this game asked nothing of (a host on its network that
    /// heard a broadcast): handshake with it on its own.
    Unasked,
    /// Nothing to do (a packet not for the layer, not opened, or a repeat).
    Nothing,
}

/// This game's encrypted links, by address (module notes).
pub struct Links {
    identity: Identity,
    links: HashMap<SocketAddr, State>,
    pins: HashMap<SocketAddr, Vec<u8>>,
    /// A host's guard (module notes): its limits, the cookies' two keys (random each run,
    /// never sent), the buckets and what it refused.
    guard: Guard,
    cookie_keys: (std::hash::RandomState, std::hash::RandomState),
    began: Instant,
    shakes_from: HashMap<IpAddr, Option<Bucket>>,
    shakes: Option<Bucket>,
    resets: Option<Bucket>,
    counts: Counts,
}

fn header(version: u16, kind: u8) -> Vec<u8> {
    let mut b = crate::net::MAGIC.to_vec();
    b.extend_from_slice(&version.to_le_bytes());
    b.push(kind);
    b
}

impl Links {
    pub fn new(identity: Identity) -> Links {
        let cookie_keys = (std::hash::RandomState::new(), std::hash::RandomState::new());
        Links { identity, links: HashMap::new(), pins: HashMap::new(), guard: Guard::default(), cookie_keys, began: Instant::now(), shakes_from: HashMap::new(), shakes: None, resets: None, counts: Counts::default() }
    }

    /// A host's limits on handshakes.
    pub fn set_guard(&mut self, guard: Guard) {
        self.guard = guard;
    }

    pub fn guard(&self) -> Guard {
        self.guard
    }

    /// What the guard refused or answered so far.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// How many links are kept.
    pub fn len(&self) -> usize {
        self.links.len()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    /// A host's: forget each link made [`HALF_OPEN`] ago or more whose address `keep` does
    /// not name (no player is heard there), and the buckets of addresses quiet that long.
    pub fn prune(&mut self, keep: impl Fn(SocketAddr) -> bool, now: Instant) {
        let before = self.links.len();
        self.links.retain(|addr, s| match s {
            State::Ready { made, answered: Some(_), .. } => keep(*addr) || now.saturating_duration_since(*made) < HALF_OPEN,
            _ => true,
        });
        self.counts.half_open += (before - self.links.len()) as u64;
        self.shakes_from.retain(|_, b| b.is_some_and(|b| now.saturating_duration_since(b.at) < HALF_OPEN));
    }

    /// The cookie for a first message with ephemeral key `e` from `from` in time span `span`.
    fn cookie(&self, from: SocketAddr, e: &[u8], span: u64) -> [u8; COOKIE_LEN] {
        let (a, b) = &self.cookie_keys;
        let mut out = [0u8; COOKIE_LEN];
        out[..8].copy_from_slice(&a.hash_one((from, e, span)).to_le_bytes());
        out[8..].copy_from_slice(&b.hash_one((span, e, from)).to_le_bytes());
        out
    }

    /// Whether `cookie` is the one for `e` from `from` now (or in the span before).
    fn cookie_good(&self, from: SocketAddr, e: &[u8], cookie: &[u8], now: Instant) -> bool {
        let span = now.saturating_duration_since(self.began).as_secs() / COOKIE_SECS;
        cookie.len() == COOKIE_LEN && (self.cookie(from, e, span) == cookie || span.checked_sub(1).is_some_and(|s| self.cookie(from, e, s) == cookie))
    }

    /// This game's long-lived public key.
    pub fn public(&self) -> &[u8] {
        &self.identity.public
    }

    /// The key a host at `addr` must have (a joining game's, from what it kept).
    pub fn pin(&mut self, addr: SocketAddr, key: Vec<u8>) {
        self.pins.insert(addr, key);
    }

    /// Whether the link with `addr` is ready.
    pub fn ready(&self, addr: SocketAddr) -> bool {
        matches!(self.links.get(&addr), Some(State::Ready { .. }))
    }

    /// The long-lived key of the game at `addr`, once the link is ready (a host's).
    pub fn remote(&self, addr: SocketAddr) -> Option<&[u8]> {
        match self.links.get(&addr) {
            Some(State::Ready { remote, .. }) => Some(remote),
            _ => None,
        }
    }

    /// Forget the link with `addr` (the peer left, or the host asked for a new one).
    pub fn forget(&mut self, addr: SocketAddr) {
        self.links.remove(&addr);
    }

    /// The handshake's first message for `addr` (a joining game's), the same while it is
    /// not answered (with the host's cookie, once it sent one).
    pub fn hello(&mut self, addr: SocketAddr, version: u16) -> Vec<u8> {
        if let Some(State::Asking { hello, .. }) = self.links.get(&addr) {
            return hello.clone();
        }
        let mut hs = snow::Builder::new(PATTERN.parse().expect("valid")).build_initiator().expect("initiator");
        let mut buf = [0u8; 128];
        let n = hs.write_message(&[], &mut buf).expect("a first message");
        let mut hello = header(version, kind::HELLO);
        hello.extend_from_slice(&buf[..n]);
        self.links.insert(addr, State::Asking { hs: Box::new(hs), hello: hello.clone() });
        hello
    }

    /// `plain` sealed for `addr`, or `None` while the link is not ready.
    pub fn seal(&mut self, addr: SocketAddr, version: u16, plain: &[u8]) -> Option<Vec<u8>> {
        let Some(State::Ready { t, next, .. }) = self.links.get_mut(&addr) else { return None };
        let n = *next;
        *next += 1;
        let mut out = header(version, kind::SEALED);
        out.extend_from_slice(&n.to_le_bytes());
        let start = out.len();
        out.resize(start + plain.len() + 16, 0);
        let len = t.write_message(n, plain, &mut out[start..]).ok()?;
        out.truncate(start + len);
        Some(out)
    }

    /// A packet of the layer from `from` (its kind is one of [`kind`]); `host`: this game
    /// answers handshakes.
    pub fn open(&mut self, from: SocketAddr, version: u16, packet: &[u8], host: bool, now: Instant) -> Opened {
        // Another protocol's packet (an older or newer game) is not this layer's.
        if packet.len() < HEADER || packet[..4] != crate::net::MAGIC || packet[4..6] != version.to_le_bytes() {
            return Opened::Nothing;
        }
        let body = &packet[HEADER..];
        match packet[HEADER - 1] {
            kind::HELLO if host => {
                if body.len() < EPHEMERAL {
                    return Opened::Nothing;
                }
                let (e, cookie) = body.split_at(EPHEMERAL);
                // The same first message again: the same answer.
                if let Some(State::Ready { answered: Some((hello, answer)), .. }) = self.links.get(&from) {
                    if hello.as_slice() == e {
                        return Opened::Reply(answer.clone());
                    }
                }
                // No good cookie: one, and nothing kept (module notes).
                if !self.cookie_good(from, e, cookie, now) {
                    self.counts.cookies += 1;
                    let span = now.saturating_duration_since(self.began).as_secs() / COOKIE_SECS;
                    let mut reply = header(version, kind::COOKIE);
                    reply.extend_from_slice(&self.cookie(from, e, span));
                    return Opened::Reply(reply);
                }
                let limited = self.guard.loopback || !from.ip().is_loopback();
                if limited && !Bucket::take(self.shakes_from.entry(from.ip()).or_default(), self.guard.per_address, now) {
                    self.counts.per_address += 1;
                    return Opened::Nothing;
                }
                if !Bucket::take(&mut self.shakes, self.guard.all, now) {
                    self.counts.all += 1;
                    return Opened::Nothing;
                }
                if !self.links.contains_key(&from) && self.links.len() >= self.guard.links {
                    self.counts.full += 1;
                    return Opened::Nothing;
                }
                let body = e;
                let Ok(mut hs) = snow::Builder::new(PATTERN.parse().expect("valid")).local_private_key(&self.identity.private).and_then(|b| b.build_responder()) else { return Opened::Nothing };
                let mut buf = [0u8; 256];
                if hs.read_message(body, &mut buf).is_err() {
                    return Opened::Nothing;
                }
                let Ok(n) = hs.write_message(&[], &mut buf) else { return Opened::Nothing };
                let mut answer = header(version, kind::ANSWER);
                answer.extend_from_slice(&buf[..n]);
                let Ok(t) = hs.into_stateless_transport_mode() else { return Opened::Nothing };
                self.links.insert(from, State::Ready { t: Box::new(t), next: 0, heard: Replay::default(), answered: Some((body.to_vec(), answer.clone())), remote: Vec::new(), made: now });
                Opened::Reply(answer)
            }
            // The host's cookie: the first message again, with it.
            kind::COOKIE if !host => {
                let Some(State::Asking { hello, .. }) = self.links.get_mut(&from) else { return Opened::Nothing };
                if body.len() != COOKIE_LEN {
                    return Opened::Nothing;
                }
                hello.truncate(HEADER + EPHEMERAL);
                hello.extend_from_slice(body);
                Opened::Reply(hello.clone())
            }
            kind::ANSWER if !host => {
                let Some(State::Asking { mut hs, .. }) = self.links.remove(&from) else {
                    return if self.links.contains_key(&from) { Opened::Nothing } else { Opened::Unasked };
                };
                let mut buf = [0u8; 256];
                if hs.read_message(body, &mut buf).is_err() {
                    return Opened::Nothing;
                }
                let heard = hs.get_remote_static().map(<[u8]>::to_vec).unwrap_or_default();
                if let Some(pinned) = self.pins.get(&from).filter(|p| **p != heard) {
                    return Opened::KeyChanged { pinned: pinned.clone(), heard };
                }
                let Ok(t) = hs.into_stateless_transport_mode() else { return Opened::Nothing };
                self.links.insert(from, State::Ready { t: Box::new(t), next: 0, heard: Replay::default(), answered: None, remote: heard.clone(), made: now });
                Opened::Ready(heard)
            }
            kind::SEALED => {
                if body.len() < 8 + 16 {
                    return Opened::Nothing;
                }
                let n = u64::from_le_bytes(body[..8].try_into().expect("eight bytes"));
                let opened = match self.links.get_mut(&from) {
                    Some(State::Ready { t, heard, .. }) => {
                        let mut out = vec![0u8; body.len() - 8];
                        t.read_message(n, &body[8..], &mut out).ok().map(|len| (out, len, heard))
                    }
                    _ => None,
                };
                // A host that started again on the same address: its link is not this one.
                // Resets are limited: forged packets would make the host send them to others.
                let Some((mut out, len, heard)) = opened else {
                    if !host {
                        return Opened::Nothing;
                    }
                    if !Bucket::take(&mut self.resets, RESETS, now) {
                        self.counts.resets += 1;
                        return Opened::Nothing;
                    }
                    return Opened::Reply(header(version, kind::RESET));
                };
                if !heard.take(n) {
                    return Opened::Nothing;
                }
                out.truncate(len);
                Opened::Plain(out)
            }
            kind::RESET if !host => {
                if matches!(self.links.get(&from), Some(State::Ready { .. })) {
                    self.links.remove(&from);
                    return Opened::Reset;
                }
                Opened::Nothing
            }
            _ => Opened::Nothing,
        }
    }
}

/// Whether `packet` is one of the layer's (sealed, or the handshake's).
pub fn is_layer(packet: &[u8]) -> bool {
    packet.len() >= HEADER && packet[..4] == crate::net::MAGIC && (kind::HELLO..=kind::COOKIE).contains(&packet[HEADER - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(p: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], p))
    }

    fn now() -> Instant {
        Instant::now()
    }

    /// The guest's first message through the host's cookie: the one with it.
    fn cookied(host: &mut Links, guest: &mut Links, hello: &[u8]) -> Vec<u8> {
        let Opened::Reply(cookie) = host.open(addr(2), 9, hello, true, now()) else { panic!("no cookie") };
        assert_eq!(cookie[HEADER - 1], kind::COOKIE);
        assert!(cookie.len() < hello.len(), "the cookie is shorter than what asked for it");
        let Opened::Reply(again) = guest.open(addr(1), 9, &cookie, false, now()) else { panic!("not sent again") };
        assert_eq!(guest.hello(addr(1), 9), again, "kept with the cookie");
        again
    }

    /// A host and a joining game handshake, then seal and open both ways.
    fn pair() -> (Links, Links, Identity) {
        let id = Identity::generate();
        let (mut host, mut guest) = (Links::new(id.clone()), Links::new(Identity::generate()));
        let hello = guest.hello(addr(1), 9);
        let hello = cookied(&mut host, &mut guest, &hello);
        let Opened::Reply(answer) = host.open(addr(2), 9, &hello, true, now()) else { panic!("no answer") };
        assert_eq!(guest.open(addr(1), 9, &answer, false, now()), Opened::Ready(id.public.clone()));
        (host, guest, id)
    }

    #[test]
    fn a_handshake_seals_both_ways_and_learns_the_hosts_key() {
        let (mut host, mut guest, _) = pair();
        let p = guest.seal(addr(1), 9, b"NVCO\x09\x01hello").unwrap();
        assert!(!p.windows(5).any(|w| w == b"hello"), "nothing readable on the wire");
        assert_eq!(host.open(addr(2), 9, &p, true, now()), Opened::Plain(b"NVCO\x09\x01hello".to_vec()));
        let back = host.seal(addr(2), 9, b"welcome").unwrap();
        assert_eq!(guest.open(addr(1), 9, &back, false, now()), Opened::Plain(b"welcome".to_vec()));
    }

    #[test]
    fn a_repeat_an_old_one_and_a_changed_byte_are_dropped_and_late_ones_open() {
        let (mut host, mut guest, _) = pair();
        let packets: Vec<Vec<u8>> = (0..5).map(|i| guest.seal(addr(1), 9, &[i]).unwrap()).collect();
        // Out of order: late ones still open; each once.
        for i in [4, 0, 2, 1, 3] {
            assert_eq!(host.open(addr(2), 9, &packets[i], true, now()), Opened::Plain(vec![i as u8]));
        }
        assert_eq!(host.open(addr(2), 9, &packets[2], true, now()), Opened::Nothing, "a replay");
        let mut bad = guest.seal(addr(1), 9, b"x").unwrap();
        *bad.last_mut().unwrap() ^= 1;
        assert!(matches!(host.open(addr(2), 9, &bad, true, now()), Opened::Reply(r) if r[HEADER - 1] == kind::RESET), "not opened: the host says so");
    }

    #[test]
    fn a_resent_hello_gets_the_same_answer_and_the_keys_stay() {
        let id = Identity::generate();
        let (mut host, mut guest) = (Links::new(id), Links::new(Identity::generate()));
        let hello = guest.hello(addr(1), 9);
        let hello = cookied(&mut host, &mut guest, &hello);
        assert_eq!(guest.hello(addr(1), 9), hello, "the same while unanswered");
        let Opened::Reply(a1) = host.open(addr(2), 9, &hello, true, now()) else { panic!() };
        let Opened::Reply(a2) = host.open(addr(2), 9, &hello, true, now()) else { panic!() };
        assert_eq!(a1, a2);
        assert!(matches!(guest.open(addr(1), 9, &a2, false, now()), Opened::Ready(_)));
        let p = guest.seal(addr(1), 9, b"still").unwrap();
        assert_eq!(host.open(addr(2), 9, &p, true, now()), Opened::Plain(b"still".to_vec()));
    }

    #[test]
    fn a_changed_host_key_is_refused_and_a_forgotten_link_resets() {
        let id = Identity::generate();
        let (mut host, mut guest) = (Links::new(Identity::generate()), Links::new(Identity::generate()));
        guest.pin(addr(1), id.public.clone());
        let hello = guest.hello(addr(1), 9);
        let hello = cookied(&mut host, &mut guest, &hello);
        let Opened::Reply(answer) = host.open(addr(2), 9, &hello, true, now()) else { panic!() };
        assert!(matches!(guest.open(addr(1), 9, &answer, false, now()), Opened::KeyChanged { .. }));
        assert!(!guest.ready(addr(1)));
        // A host started again: the old link's packets get a reset, and the guest starts over.
        let (_, mut guest, _) = pair();
        let mut fresh = Links::new(Identity::generate());
        let p = guest.seal(addr(1), 9, b"x").unwrap();
        let Opened::Reply(reset) = fresh.open(addr(2), 9, &p, true, now()) else { panic!() };
        assert_eq!(guest.open(addr(1), 9, &reset, false, now()), Opened::Reset);
        assert!(!guest.ready(addr(1)));
    }

    #[test]
    fn a_kept_private_key_gives_the_same_public_key() {
        let id = Identity::generate();
        let back = Identity::from_private(&unhex(&id.private_hex()).unwrap()).unwrap();
        assert_eq!(back.public, id.public);
        assert_eq!(fingerprint(&id.public).len(), 16);
        assert!(Identity::from_private(&[1, 2, 3]).is_none());
    }

    /// A first message with no cookie, or a wrong one, keeps nothing on the host: a flood
    /// from forged addresses costs it a hash each.
    #[test]
    fn a_hello_without_its_cookie_keeps_nothing() {
        let mut host = Links::new(Identity::generate());
        for p in 0..100 {
            let hello = Links::new(Identity::generate()).hello(addr(1), 9);
            let Opened::Reply(r) = host.open(addr(1000 + p), 9, &hello, true, now()) else { panic!() };
            assert_eq!(r[HEADER - 1], kind::COOKIE);
            // Another address's cookie is not this one's.
            let mut forged = hello.clone();
            forged.extend_from_slice(&r[HEADER..]);
            assert!(matches!(host.open(addr(5000 + p), 9, &forged, true, now()), Opened::Reply(c) if c[HEADER - 1] == kind::COOKIE));
        }
        assert!(host.is_empty());
        assert_eq!(host.counts().cookies, 200);
    }

    /// One address's handshakes are cut to its rate (loopback too when the guard says so),
    /// everyone's to theirs, and a link no player is heard on is forgotten.
    #[test]
    fn handshakes_are_limited_and_half_open_links_forgotten() {
        let mut host = Links::new(Identity::generate());
        host.set_guard(Guard { per_address: (3.0, 1.0), all: (5.0, 1.0), links: 100, loopback: true });
        let t = now();
        let shake = |host: &mut Links, port: u16, at: Instant| {
            let mut guest = Links::new(Identity::generate());
            let hello = guest.hello(addr(1), 9);
            let Opened::Reply(c) = host.open(addr(port), 9, &hello, true, at) else { panic!() };
            let Opened::Reply(again) = guest.open(addr(1), 9, &c, false, at) else { panic!() };
            matches!(host.open(addr(port), 9, &again, true, at), Opened::Reply(a) if a[HEADER - 1] == kind::ANSWER)
        };
        let made = (0..10).filter(|i| shake(&mut host, 100 + i, t)).count();
        assert_eq!(made, 3, "one address: its burst");
        assert_eq!(host.counts().per_address, 7);
        // Other addresses: everyone's burst is 5, three are spent.
        let other = |p| SocketAddr::from(([10, 0, 0, p as u8], 7000));
        let mut done = 0;
        for i in 0..5u16 {
            let mut guest = Links::new(Identity::generate());
            let hello = guest.hello(addr(1), 9);
            let Opened::Reply(c) = host.open(other(i), 9, &hello, true, t) else { panic!() };
            let Opened::Reply(again) = guest.open(addr(1), 9, &c, false, t) else { panic!() };
            done += matches!(host.open(other(i), 9, &again, true, t), Opened::Reply(_)) as usize;
        }
        assert_eq!(done, 2);
        assert_eq!(host.counts().all, 3);
        assert_eq!(host.len(), 5);
        // The loopback address is not limited by default.
        let mut free = Links::new(Identity::generate());
        assert!((0..20).all(|i| shake(&mut free, 300 + i, t)));
        // Half open: a player heard on one of them keeps it.
        host.prune(|a| a == addr(100), t + HALF_OPEN / 2);
        assert_eq!(host.len(), 5, "too soon");
        host.prune(|a| a == addr(100), t + HALF_OPEN);
        assert_eq!(host.len(), 1);
        assert_eq!(host.counts().half_open, 4);
    }

    /// Packets the host cannot open get resets, at most its rate of them.
    #[test]
    fn resets_are_limited() {
        let mut host = Links::new(Identity::generate());
        let t = now();
        let junk = {
            let mut p = header(9, kind::SEALED);
            p.extend_from_slice(&[0u8; 40]);
            p
        };
        let sent = (0..1000).filter(|i| matches!(host.open(addr(*i), 9, &junk, true, t), Opened::Reply(_))).count();
        assert_eq!(sent, RESETS.0 as usize);
        assert_eq!(host.counts().resets, 900);
    }
}
