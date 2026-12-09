//! Messages too long for one datagram, sent in parts (private fork,
//! docs/design/online-server.md, the review of 2026-11-27): a datagram is read into 1500
//! bytes (`net::Session::receive`), so a conversation's view or a character goes as
//! zlib-compressed parts of at most [`PART`] bytes, numbered `index` of `total` within a
//! `serial`, and is taken back whole by [`Reassembly`].
//!
//! Limits, so a sender cannot make the receiver hold or inflate without bound: at most
//! [`MAX_PARTS`] parts, `index` below `total`, one serial pending per sender (a newer one
//! drops the older), and at most [`MAX_WHOLE`] bytes once inflated.

use std::collections::BTreeMap;
use std::io::{Read, Write};

/// The largest part sent at once (bytes), well under a datagram with its headers.
pub const PART: usize = 900;
/// The most parts one message may have.
pub const MAX_PARTS: u16 = 256;
/// The most bytes a message may inflate to.
pub const MAX_WHOLE: usize = 4 << 20;

/// `bytes` compressed and cut into parts.
pub fn pack(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = z.write_all(bytes);
    let packed = z.finish().unwrap_or_default();
    if packed.is_empty() {
        return vec![Vec::new()];
    }
    packed.chunks(PART).map(<[u8]>::to_vec).collect()
}

/// `bytes` inflated, at most [`MAX_WHOLE`] of them; `None` when they do not inflate or
/// would be longer.
pub fn unpack(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(bytes).take(MAX_WHOLE as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() <= MAX_WHOLE).then_some(out)
}

#[derive(Default)]
struct Pending {
    serial: u32,
    total: u16,
    got: BTreeMap<u16, Vec<u8>>,
}

/// Parts heard, by sender (an id the caller chooses): one serial pending each.
pub struct Reassembly<K = u8> {
    pending: BTreeMap<K, Pending>,
}

impl<K> Default for Reassembly<K> {
    fn default() -> Self {
        Self { pending: BTreeMap::new() }
    }
}

impl<K: Ord + Copy> Reassembly<K> {
    /// Take part `index` of `total` of `serial` from `from`; the whole message, inflated,
    /// once every part is in. A part out of the limits is dropped.
    pub fn take(&mut self, from: K, serial: u32, index: u16, total: u16, bytes: Vec<u8>) -> Option<Vec<u8>> {
        if total == 0 || total > MAX_PARTS || index >= total || bytes.len() > PART {
            return None;
        }
        let p = self.pending.entry(from).or_default();
        if p.serial != serial || p.total != total {
            *p = Pending { serial, total, got: BTreeMap::new() };
        }
        p.got.insert(index, bytes);
        if p.got.len() < total as usize {
            return None;
        }
        let p = self.pending.remove(&from)?;
        unpack(&p.got.into_values().flatten().collect::<Vec<u8>>())
    }

    /// Forget what `from` was sending (it left).
    pub fn forget(&mut self, from: K) {
        self.pending.remove(&from);
    }

    /// Keep only the senders `keep` says are still here.
    pub fn retain(&mut self, mut keep: impl FnMut(K) -> bool) {
        self.pending.retain(|id, _| keep(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_goes_in_parts_and_comes_back_whole_in_any_order() {
        let bytes: Vec<u8> = (0..40_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let parts = pack(&bytes);
        assert!(parts.len() > 1);
        let mut r = Reassembly::default();
        let total = parts.len() as u16;
        let mut whole = None;
        for (i, p) in parts.into_iter().enumerate().rev() {
            whole = r.take(3, 7, i as u16, total, p).or(whole);
        }
        assert_eq!(whole.as_deref(), Some(&bytes[..]));
    }

    #[test]
    fn parts_out_of_the_limits_are_dropped_and_a_newer_serial_replaces_an_older() {
        let mut r = Reassembly::default();
        assert_eq!(r.take(1, 1, 5, 3, vec![1]), None, "index past total");
        assert_eq!(r.take(1, 1, 0, MAX_PARTS + 1, vec![1]), None, "too many parts");
        assert_eq!(r.take(1, 1, 0, 2, vec![0; PART + 1]), None, "a part too long");
        let parts = pack(b"courier");
        assert_eq!(parts.len(), 1);
        r.take(1, 1, 0, 2, vec![9]);
        assert_eq!(r.take(1, 2, 0, 1, parts[0].clone()).as_deref(), Some(&b"courier"[..]), "serial 2 replaced 1");
        assert_eq!(r.pending.len(), 0);
    }

    #[test]
    fn a_bomb_does_not_inflate_past_the_limit() {
        let huge = vec![0u8; MAX_WHOLE + 10];
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&huge).unwrap();
        assert_eq!(unpack(&z.finish().unwrap()), None);
    }
}
