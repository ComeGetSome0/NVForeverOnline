//! A small reliable, ordered stream over the online socket (docs/design/online-replication.md
//! §6.2): each side numbers the items it sends, the other says how far it has them all
//! (`ack`: the next number it waits for), and anything not acknowledged after [`RESEND`]
//! goes again. Go-back-N: a packet carries a run of consecutive items; a receiver hands
//! on only the item it waits for and keeps a bounded few that came ahead of it
//! ([`AHEAD_MAX`]), so items arrive once and in order. One stream per host-guest pair, both ways ([`crate::net`]).
//!
//! An item is the replication layer's own bytes (`crate::repl`) and must fit a packet
//! ([`ITEM_MAX`]). Nothing is dropped from a queue once taken; a stream is only started
//! again (`epoch`, kept by `net`) when a guest says Hello again, and then the layer
//! above sends its whole state again.
//!
//! **Lanes** (online-server.md §26.52, stage 7): a pair has three streams ([`Lanes`]), each
//! ordered in itself and bounded ([`Limit`]): [`Lane::State`] the object state, the
//! snapshot and what is ordered with them; [`Lane::Ops`] the answers and requests that
//! touch no object's state (chat, notices, barter, stakes, containers' views, accounts);
//! [`Lane::Bulk`] the large transfers (a server's plugin list and files). Each tick the
//! operations go first, so a snapshot's lost packet or a long download holds no answer
//! back. A push past a lane's limit is refused ([`Pushed::Over`]); what then happens is
//! the link's choice (`net`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Unacknowledged items go again after this long (a LAN round trip is far shorter; a
/// home connection's is under 100 ms).
pub const RESEND: Duration = Duration::from_millis(150);
/// The most one item takes.
pub const ITEM_MAX: usize = 1100;
/// The most item bytes one packet carries.
pub const PACKET_BUDGET: usize = 1150;
/// An acknowledgement alone goes at most this often when there is nothing to send.
pub const ACK_EVERY: Duration = Duration::from_millis(30);
/// A stream whose items have waited this long for an acknowledgement while the other side
/// is heard has stopped (online-server.md §26.50: live pings, no changes): `net` starts it
/// again as a new generation. Far past [`RESEND`]: forty resends and more.
pub const STALL: Duration = Duration::from_secs(6);
/// Items a receiver keeps that came ahead of the one it waits for (a packet lost or
/// overtaken), so the lost one's resend brings them all at once: at most this many
/// numbers ahead, and [`AHEAD_BYTES`] of them [design, online-server.md §26.52: a lossy or
/// reordering link otherwise threw away every run after a gap and waited a resend for
/// each].
pub const AHEAD_MAX: u32 = 1024;
pub const AHEAD_BYTES: usize = 128 << 10;

#[derive(Default)]
pub struct Reliable {
    /// The number of the next item queued.
    next_seq: u32,
    /// Items not yet acknowledged, oldest first: number, bytes, when last sent.
    unacked: VecDeque<(u32, Vec<u8>, Option<Instant>)>,
    /// Their bytes.
    queued_bytes: usize,
    /// The next item number this side waits for.
    expected: u32,
    /// Items heard ahead of it, by number, and their bytes ([`AHEAD_MAX`]).
    ahead: HashMap<u32, Vec<u8>>,
    ahead_bytes: usize,
    /// Something came since the last acknowledgement went.
    ack_due: bool,
    last_ack: Option<Instant>,
    /// Since when the items waiting have waited without the acknowledgement moving on
    /// (None: nothing waits, or the wait counts from the next frames).
    waiting_since: Option<Instant>,
    /// Items sent again, for the perf line.
    pub resent: u64,
}

/// What one packet of the stream carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub ack: u32,
    pub first: u32,
    pub items: Vec<Vec<u8>>,
}

impl Reliable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue an item (cut to [`ITEM_MAX`]: the layer above keeps under it).
    pub fn push(&mut self, mut item: Vec<u8>) {
        item.truncate(ITEM_MAX);
        self.queued_bytes += item.len();
        self.unacked.push_back((self.next_seq, item, None));
        self.next_seq = self.next_seq.wrapping_add(1);
    }

    /// How many items wait for an acknowledgement.
    pub fn pending(&self) -> usize {
        self.unacked.len()
    }

    /// Their bytes.
    pub fn pending_bytes(&self) -> usize {
        self.queued_bytes
    }

    /// How long the oldest item has waited since it first went (None: nothing waits).
    pub fn oldest(&self, now: Instant) -> Option<Duration> {
        self.unacked.front().and_then(|u| u.2).map(|t| now.saturating_duration_since(t))
    }

    /// The other side has every item before `ack`.
    pub fn acked(&mut self, ack: u32) {
        // An acknowledgement of items never sent is from an older stream: ignored.
        let ahead = ack.wrapping_sub(self.unacked.front().map_or(self.next_seq, |u| u.0));
        if ahead > self.unacked.len() as u32 {
            return;
        }
        while self.unacked.front().is_some_and(|u| u.0.wrapping_sub(ack) > u32::MAX / 2) {
            if let Some(u) = self.unacked.pop_front() {
                self.queued_bytes -= u.1.len();
            }
            // The other side moved on: what is left waits from now.
            self.waiting_since = None;
        }
    }

    /// How long items have waited with no acknowledgement moving on (None: nothing waits).
    /// The wait counts only while frames go ([`Reliable::frames`]), and from [`Reliable::fresh`].
    pub fn stalled_for(&self, now: Instant) -> Option<Duration> {
        self.waiting_since.filter(|_| !self.unacked.is_empty()).map(|t| now.saturating_duration_since(t))
    }

    /// The wait counts from now (the other side was away, and is back).
    pub fn fresh(&mut self) {
        self.waiting_since = None;
    }

    /// A frame came: its acknowledgement, and the items new to this side, in order.
    pub fn receive(&mut self, frame: Frame) -> Vec<Vec<u8>> {
        self.acked(frame.ack);
        if frame.items.is_empty() {
            return Vec::new();
        }
        self.ack_due = true;
        let mut new = Vec::new();
        for (j, item) in frame.items.into_iter().enumerate() {
            let seq = frame.first.wrapping_add(j as u32);
            let ahead = seq.wrapping_sub(self.expected);
            if ahead == 0 {
                if let Some(old) = self.ahead.remove(&seq) {
                    self.ahead_bytes -= old.len();
                }
                new.push(item);
                self.expected = self.expected.wrapping_add(1);
                self.drain_ahead(&mut new);
            } else if ahead < AHEAD_MAX && !self.ahead.contains_key(&seq) && self.ahead_bytes + item.len() <= AHEAD_BYTES {
                // Ahead of a gap: kept for when the gap is filled.
                self.ahead_bytes += item.len();
                self.ahead.insert(seq, item);
            }
        }
        new
    }

    /// The items kept ahead that now follow on, in order.
    fn drain_ahead(&mut self, new: &mut Vec<Vec<u8>>) {
        while let Some(item) = self.ahead.remove(&self.expected) {
            self.ahead_bytes -= item.len();
            new.push(item);
            self.expected = self.expected.wrapping_add(1);
        }
    }

    /// Bytes kept ahead of a gap.
    pub fn ahead_bytes(&self) -> usize {
        self.ahead_bytes
    }

    /// The frames to send now: items never sent or not acknowledged after [`RESEND`],
    /// as runs of at most [`PACKET_BUDGET`] bytes (at most `max_packets`); or an
    /// acknowledgement alone when one is due.
    pub fn frames(&mut self, now: Instant, max_packets: usize) -> Vec<Frame> {
        if self.unacked.is_empty() {
            self.waiting_since = None;
        } else if self.waiting_since.is_none() {
            self.waiting_since = Some(now);
        }
        let mut out = Vec::new();
        let due = |sent: Option<Instant>| sent.is_none_or(|t| now.duration_since(t) >= RESEND);
        let mut i = match self.unacked.iter().position(|u| due(u.2)) {
            Some(i) => i,
            None => self.unacked.len(),
        };
        while i < self.unacked.len() && out.len() < max_packets {
            let first = self.unacked[i].0;
            let mut items = Vec::new();
            let mut bytes = 0;
            while i < self.unacked.len() && (items.is_empty() || bytes + self.unacked[i].1.len() + 2 <= PACKET_BUDGET) {
                let (_, item, sent) = &mut self.unacked[i];
                if sent.is_some() {
                    self.resent += 1;
                }
                *sent = Some(now);
                bytes += item.len() + 2;
                items.push(item.clone());
                i += 1;
            }
            out.push(Frame { ack: self.expected, first, items });
        }
        if out.is_empty() && self.ack_due && self.last_ack.is_none_or(|t| now.duration_since(t) >= ACK_EVERY) {
            out.push(Frame { ack: self.expected, first: self.next_seq, items: Vec::new() });
        }
        if !out.is_empty() {
            self.ack_due = false;
            self.last_ack = Some(now);
        }
        out
    }
}

/// The streams of one pair (module notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    State = 0,
    Ops = 1,
    Bulk = 2,
}

/// The lanes, in the order a tick serves them.
pub const LANES: [Lane; 3] = [Lane::Ops, Lane::State, Lane::Bulk];

impl Lane {
    pub fn from_u8(v: u8) -> Option<Lane> {
        match v {
            0 => Some(Lane::State),
            1 => Some(Lane::Ops),
            2 => Some(Lane::Bulk),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lane::State => "state",
            Lane::Ops => "ops",
            Lane::Bulk => "bulk",
        }
    }
}

/// The most a lane holds unacknowledged, items and bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub items: usize,
    pub bytes: usize,
}

/// Each lane's limit (module notes) [design: the state lane holds a large area's whole
/// snapshot twice over (a Goodsprings snapshot is some 3,000 items, 1.5 MB); the
/// operations' lane a few hundred answers; the bulk lane a few windows of a file].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub state: Limit,
    pub ops: Limit,
    pub bulk: Limit,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { state: Limit { items: 16_384, bytes: 8 << 20 }, ops: Limit { items: 2_048, bytes: 512 << 10 }, bulk: Limit { items: 4_096, bytes: 4 << 20 } }
    }
}

impl Limits {
    /// The limits with each lane's bytes in KB (a server's `state-queue-kb`,
    /// `ops-queue-kb`, `bulk-queue-kb`; 0: the default): its items scale with them, 64 at
    /// least.
    pub fn with_kb(state: usize, ops: usize, bulk: usize) -> Self {
        let d = Limits::default();
        let one = |l: Limit, kb: usize| {
            if kb == 0 {
                return l;
            }
            let bytes = kb.saturating_mul(1024);
            Limit { items: (l.items as u128 * bytes as u128 / l.bytes as u128).clamp(64, 1 << 20) as usize, bytes }
        };
        Limits { state: one(d.state, state), ops: one(d.ops, ops), bulk: one(d.bulk, bulk) }
    }

    pub fn of(&self, lane: Lane) -> Limit {
        match lane {
            Lane::State => self.state,
            Lane::Ops => self.ops,
            Lane::Bulk => self.bulk,
        }
    }
}

/// What became of a push.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    Queued,
    /// Past the lane's limit: not queued.
    Over(Lane),
}

/// The three streams of a pair (module notes).
#[derive(Default)]
pub struct Lanes {
    pub lanes: [Reliable; 3],
}

impl Lanes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, lane: Lane) -> &Reliable {
        &self.lanes[lane as usize]
    }

    pub fn get_mut(&mut self, lane: Lane) -> &mut Reliable {
        &mut self.lanes[lane as usize]
    }

    /// Queue `item` on `lane` unless that takes the lane past its limit.
    pub fn push(&mut self, lane: Lane, item: Vec<u8>, limits: &Limits) -> Pushed {
        let (l, r) = (limits.of(lane), self.get(lane));
        if r.pending() + 1 > l.items || r.pending_bytes() + item.len().min(ITEM_MAX) > l.bytes {
            return Pushed::Over(lane);
        }
        self.get_mut(lane).push(item);
        Pushed::Queued
    }

    /// Items waiting, every lane.
    pub fn pending(&self) -> usize {
        self.lanes.iter().map(Reliable::pending).sum()
    }

    pub fn resent(&self) -> u64 {
        self.lanes.iter().map(|r| r.resent).sum()
    }

    /// The longest any lane has waited with no acknowledgement moving on.
    pub fn stalled_for(&self, now: Instant) -> Option<Duration> {
        self.lanes.iter().filter_map(|r| r.stalled_for(now)).max()
    }

    pub fn fresh(&mut self) {
        for r in &mut self.lanes {
            r.fresh();
        }
    }

    /// The frames to send now, `budget` packets with items: the operations first, then
    /// the state, then the bulk; a lane the budget left nothing gets one packet still, so
    /// none starves. Acknowledgements alone on top.
    pub fn frames(&mut self, now: Instant, budget: usize) -> Vec<(Lane, Frame)> {
        let mut out = Vec::new();
        let mut left = budget;
        for lane in LANES {
            let frames = self.get_mut(lane).frames(now, left.max(usize::from(left == 0)));
            for f in frames {
                if !f.items.is_empty() {
                    left = left.saturating_sub(1);
                }
                out.push((lane, f));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames that come in reverse: each item once, in order, as soon as the first
    /// comes; what came ahead is kept within its bound and then let go.
    #[test]
    fn items_that_overtake_a_gap_are_kept_for_it() {
        let (mut a, mut b) = (Reliable::new(), Reliable::new());
        let now = Instant::now();
        for i in 0..40u8 {
            a.push(vec![i; 200]);
        }
        let mut frames = a.frames(now, 10);
        assert!(frames.len() > 3);
        frames.reverse();
        let mut got = Vec::new();
        for f in frames {
            got.extend(b.receive(f));
        }
        assert_eq!(got, (0..40u8).map(|i| vec![i; 200]).collect::<Vec<_>>());
        assert_eq!(b.ahead_bytes(), 0);
        // Far ahead or past the bytes' bound: not kept.
        let mut c = Reliable::new();
        assert!(c.receive(Frame { ack: 0, first: AHEAD_MAX + 5, items: vec![vec![1]] }).is_empty());
        assert_eq!(c.ahead_bytes(), 0);
        for k in 0..200u32 {
            c.receive(Frame { ack: 0, first: 1 + k, items: vec![vec![0; 1000]] });
        }
        assert!(c.ahead_bytes() <= AHEAD_BYTES);
    }

    /// Run two streams against each other through `wire`, which may drop or reorder.
    fn exchange(a: &mut Reliable, b: &mut Reliable, now: Instant, mut wire: impl FnMut(usize, Frame) -> Option<Frame>) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let (mut at_a, mut at_b) = (Vec::new(), Vec::new());
        for (n, f) in a.frames(now, 8).into_iter().enumerate() {
            if let Some(f) = wire(n, f) {
                at_b.extend(b.receive(f));
            }
        }
        for (n, f) in b.frames(now, 8).into_iter().enumerate() {
            if let Some(f) = wire(100 + n, f) {
                at_a.extend(a.receive(f));
            }
        }
        (at_a, at_b)
    }

    #[test]
    fn items_arrive_once_and_in_order_through_loss() {
        let (mut a, mut b) = (Reliable::new(), Reliable::new());
        for i in 0..300u32 {
            a.push(i.to_le_bytes().repeat(40));
        }
        let mut got = Vec::new();
        let mut now = Instant::now();
        let mut round = 0usize;
        // Every third packet each way is lost.
        while got.len() < 300 && round < 200 {
            let (_, at_b) = exchange(&mut a, &mut b, now, |n, f| (!(n + round).is_multiple_of(3)).then_some(f));
            got.extend(at_b);
            now += RESEND;
            round += 1;
        }
        assert_eq!(got.len(), 300, "after {round} rounds");
        for (i, item) in got.iter().enumerate() {
            assert_eq!(&item[..4], &(i as u32).to_le_bytes());
        }
        // Once all is acknowledged nothing waits.
        for _ in 0..4 {
            exchange(&mut a, &mut b, now, |_, f| Some(f));
            now += RESEND;
        }
        assert_eq!(a.pending(), 0);
        assert!(a.resent > 0);
    }

    #[test]
    fn a_late_or_doubled_frame_changes_nothing() {
        let (mut a, mut b) = (Reliable::new(), Reliable::new());
        a.push(vec![1]);
        a.push(vec![2]);
        let now = Instant::now();
        let frames = a.frames(now, 8);
        assert_eq!(frames.len(), 1);
        assert_eq!(b.receive(frames[0].clone()), vec![vec![1], vec![2]]);
        assert!(b.receive(frames[0].clone()).is_empty());
        a.push(vec![3]);
        let later = a.frames(now, 8);
        // Only the new item goes (the first two are not due again yet).
        assert_eq!(later[0].first, 2);
        assert_eq!(b.receive(later[0].clone()), vec![vec![3]]);
        // An acknowledgement from another stream (beyond what was sent) is ignored.
        a.acked(1000);
        assert_eq!(a.pending(), 3);
        let ack = b.frames(now, 8);
        a.receive(ack[0].clone());
        assert_eq!(a.pending(), 0);
    }

    /// Packets doubled and out of order (the owner's check of stage 6): every item still
    /// arrives once and in order, and nothing is left waiting.
    #[test]
    fn items_arrive_once_and_in_order_through_reorder_and_doubles() {
        let (mut a, mut b) = (Reliable::new(), Reliable::new());
        for i in 0..200u32 {
            a.push(i.to_le_bytes().repeat(30));
        }
        let mut got = Vec::new();
        let mut now = Instant::now();
        let mut late: Vec<Frame> = Vec::new();
        for round in 0..300usize {
            let mut frames = a.frames(now, 4);
            // Each round: its frames reversed, each sent twice, and last round's late ones
            // after them.
            frames.reverse();
            let mut wire: Vec<Frame> = frames.iter().flat_map(|f| [f.clone(), f.clone()]).collect();
            wire.append(&mut late);
            late = frames.into_iter().filter(|_| round % 2 == 0).collect();
            for f in wire {
                got.extend(b.receive(f));
            }
            for f in b.frames(now, 4) {
                a.receive(f.clone());
                a.receive(f);
            }
            now += RESEND;
            if got.len() == 200 && a.pending() == 0 {
                break;
            }
        }
        assert_eq!(got.len(), 200);
        for (i, item) in got.iter().enumerate() {
            assert_eq!(&item[..4], &(i as u32).to_le_bytes(), "item {i}");
        }
        assert_eq!(a.pending(), 0);
        assert_eq!(a.stalled_for(now), None);
    }

    /// A stream whose other side takes nothing (its expected number is another stream's)
    /// is seen stopped after STALL; one that moves on is not.
    #[test]
    fn a_stream_nobody_acknowledges_is_seen_stalled() {
        let mut a = Reliable::new();
        let mut b = Reliable::new();
        b.expected = 500; // another generation's number: every run is dropped
        a.push(vec![1]);
        let start = Instant::now();
        let mut now = start;
        while now - start < STALL + RESEND {
            for f in a.frames(now, 8) {
                assert!(b.receive(f).is_empty());
            }
            for f in b.frames(now, 8) {
                a.receive(f);
            }
            now += RESEND;
        }
        assert!(a.stalled_for(now).is_some_and(|d| d >= STALL));
        a.fresh();
        assert_eq!(a.stalled_for(now), None, "back: the wait counts again");
        // A healthy stream never is.
        let (mut c, mut d) = (Reliable::new(), Reliable::new());
        let mut now = start;
        for i in 0..100u8 {
            c.push(vec![i]);
            exchange(&mut c, &mut d, now, |_, f| Some(f));
            now += RESEND;
            assert!(c.stalled_for(now).is_none_or(|w| w < STALL));
        }
    }

    #[test]
    fn nothing_goes_when_nothing_is_due() {
        let mut a = Reliable::new();
        assert!(a.frames(Instant::now(), 8).is_empty());
        a.push(vec![9; 600]);
        a.push(vec![9; 600]);
        // Two big items do not fit one packet.
        let f = a.frames(Instant::now(), 8);
        assert_eq!(f.len(), 2);
        assert!(a.frames(Instant::now(), 8).is_empty());
    }
}
