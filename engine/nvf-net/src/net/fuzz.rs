//! Fuzzing's entry points for the link's decoders (docs/design/online-server.md §26.1,
//! stage 4): what a stranger's bytes do to `decode`, to the replication stream's items
//! (`crate::repl`) and to a message in parts (`crate::parts`). Each must never panic,
//! whatever the bytes; what decodes must encode to bytes that decode again. The same
//! functions run under `cargo fuzz` (`nvf-net/fuzz`, nightly) and in the property tests
//! below (random and mutated bytes, every `cargo test`).

use super::codec::{decode, encode, Msg};
use super::*;

/// One of every message, as the round-trip test has them: valid packets to mutate.
pub(super) fn samples() -> Vec<Msg> {
    let state = |x: f32| PlayerState::at(Place::Exterior(0xDA726), [x, 2.0, 3.0], 0.5);
    vec![
    Msg::Hello { token: 0xDEAD_BEEF_0123, epoch: 0x1235, name: "Courier".into() },
    Msg::Inputs { first: 77, frames: vec![InputFrame { velocity: [120.0, -240.0], vertical: 0.0, jump: true, view: Some([1.0, 0.0]) }, InputFrame::default()] },
    Msg::MoveAck(MoveAck { seq: 78, place: Place::Interior(0x104C1C), feet: [1.5, -2.25, 300.0], vertical_speed: -9.5, grounded: true, swimming: false }),
    Msg::Welcome { id: 2, epoch: 0x1235 },
    Msg::Names { you: 70_001, names: vec![(0, "Alpha".into()), (70_002, "Bravo".into()), (3, String::new())] },
    Msg::Full,
    Msg::Who,
    Msg::Ping,
    Msg::Look { id: 70_002, look: vec![1, 2, 3, 250] },
    Msg::Hit { id: 65_000, hit: vec![9, 8, 7] },
    Msg::Unlock { reference: 0x0001_2345, terminal: true },
    Msg::Clock(ClockView { year: 2281.0, month: 9.0, day: 19.0, hour: 13.25, days_passed: 6.05, scale: 30.0 }),
    Msg::Presence { list: LIST_ENABLED, serial: 7, page: 0, pages: 1, refs: Vec::new() },
    Msg::Presence { list: LIST_OPEN, serial: 8, page: 2, pages: 3, refs: vec![(0x0010_A202, true), (0x0016_8A92, false)] },
    Msg::Door { reference: 0x0010_C0DE, open: true },
    Msg::Campfire { reference: 0x000C_DB59 },
    Msg::Presence { list: LIST_CAMPFIRE, serial: 1, page: 0, pages: 1, refs: vec![(0x000C_DB59, true)] },
    Msg::Wear { npcs: vec![(0x0010_C0DE, vec![0x0001_5EB6, 0x0008_F2E1]), (0xFF00_0643, Vec::new())] },
    Msg::Lines { seq: 3, lines: Vec::new() },
    Msg::Lines {
        seq: u32::MAX,
        lines: vec![
            LineView { speaker: 0x0010_4C3A, target: LineView::HOST, topic: 0x0011_2233, info: 0x0011_2244, remaining: 3.25, flags: LineView::SAY_TO | LineView::TWO_D, conversation: 0 },
            LineView { speaker: 0x0010_4C1D, target: 0x0010_4C3A, topic: 1, info: 2, remaining: 0.5, flags: 0, conversation: 4 },
        ],
    },
    Msg::Table { id: 70_001, table: 0x0010_C1DB, game: 3, seq: 77, blob: vec![1, 2, 3] },
    Msg::Table { id: 0, table: 7, game: 2 | TABLE_ACTION, seq: u32::MAX, blob: Vec::new() },
    Msg::Table { id: 3, table: 7, game: 1, seq: 1, blob: vec![0xAB; TABLE_MAX] },
    Msg::Anim { id: 70_001, seq: 65_535, cue: AnimCue { kind: AnimCue::CONSUME, style: 2, power_armor: false, item: 0x0001_5169, edid: "Stimpak".into(), clip: "meshes\\characters\\_male\\idleanims\\b42inject\\0\\1\\stimpak\\stimpak.kf".into() } },
    Msg::Anim { id: 0, seq: 0, cue: AnimCue::default() },
    Msg::Voice { id: 70_001, seq: 65_535, level: 200, frame: vec![0x78, 1, 2, 3, 4] },
    Msg::Voice { id: 0, seq: 0, level: 0, frame: vec![0xAB; VOICE_MAX] },
    Msg::Falls { id: 70_001, ms: 123_456, falls: vec![crate::repl::Fall { reference: 0, rest: true, bones: vec![Some(crate::repl::PoseBone::new([-70_000.5, 1_250.0, 8_000.25], [0.0, 0.0, 0.0, 1.0]))] }] },
    Msg::Falls {
        id: 0,
        ms: 7,
        falls: vec![
            crate::repl::Fall { reference: 0x0010_4C3A, rest: false, bones: vec![None, Some(crate::repl::PoseBone::new([1.0, 2.0, 3.0], [1.0, 0.0, 0.0, 0.0])), Some(crate::repl::PoseBone::new([-19.0, 42.5, 3.0], [0.0, 0.0, 1.0, 0.0]))] },
            crate::repl::Fall { reference: 7, rest: false, bones: Vec::new() },
        ],
    },
    Msg::Progress { id: 1, seq: 19, what: Progress::TalkStart { npc: 0x0100_0C30 } },
    Msg::Progress { id: 1, seq: 20, what: Progress::TalkChoose { index: 3 } },
    Msg::Progress { id: 1, seq: 21, what: Progress::TalkLeave },
    Msg::Progress { id: 1, seq: 22, what: Progress::TalkSkip { lines: 70_001, response: 2 } },
    Msg::Progress { id: 1, seq: 25, what: Progress::CharacterPart { to: 0, serial: 7, index: 1, total: 3, bytes: vec![9, 8, 7] } },
    Msg::Progress { id: 0, seq: 26, what: Progress::CharacterPart { to: 1, serial: 0, index: 0, total: 0, bytes: Vec::new() } },
    Msg::Progress { id: 0, seq: 27, what: Progress::CharSync { to: 3, serial: 11, index: 2, total: 5, bytes: vec![1, 2, 3, 4] } },
    Msg::Progress { id: 0, seq: 28, what: Progress::CharSync { to: 3, serial: 0, index: 0, total: 0, bytes: Vec::new() } },
    Msg::Progress { id: 0, seq: 29, what: Progress::CharDelta { to: 2, items: vec![(0x15169, -2), (0xF, 250)], health: Some(87.5), xp: Some(1200) } },
    Msg::Progress { id: 0, seq: 30, what: Progress::CharDelta { to: 2, items: Vec::new(), health: None, xp: None } },
    Msg::Progress { id: 0, seq: 31, what: Progress::CharDelta { to: 2, items: vec![(0xF, -1)], health: None, xp: Some(-5) } },
    Msg::Progress { id: 2, seq: 32, what: Progress::Intents { serial: 7, list: vec![(intent::USE, 0x15169, 1), (intent::SPENT, 0x4241, 12), (intent::EQUIP, 0xE3D, 0), (intent::WEAR, 0xE3D, 4_250)] } },
    Msg::Progress { id: 2, seq: 33, what: Progress::Intents { serial: 8, list: Vec::new() } },
    Msg::Progress { id: 2, seq: 34, what: Progress::InvCheck { serial: 8, sum: 0xDEAD_BEEF } },
    Msg::Progress { id: 2, seq: 35, what: Progress::Gain { serial: 9, reference: 0x0010_2A3B, form: 0x0011_4C8A, count: 2 } },
    Msg::Progress { id: 2, seq: 36, what: Progress::Hurt { cause: hurt::WORLD, amount: 37.5 } },
    Msg::Progress { id: 2, seq: 37, what: Progress::LevelUp { serial: 10, bytes: br#"{"level":3,"skills":[[41,12]],"perks":[]}"#.to_vec() } },
    Msg::Progress { id: 2, seq: 38, what: Progress::Special { serial: 11, code: 9 } },
    Msg::Progress { id: 0, seq: 24, what: Progress::PlayerChange { to: 2, xp: 20, karma: -5, item: 0x0100_0C21, count: -1 } },
    Msg::Progress { id: 0, seq: 22, what: Progress::TalkView { to: 1, serial: 4, index: 0, total: 1, bytes: vec![1, 2, 3] } },
    Msg::Progress { id: 0, seq: 23, what: Progress::TalkView { to: 1, serial: 5, index: 0, total: 0, bytes: Vec::new() } },
    Msg::Progress { id: 0, seq: 18, what: Progress::OnlineReward { to: 2, quest: 0x0100_0C10, xp: 100, caps: 50, item: 0x0000_000F, count: 3 } },
    Msg::Progress { id: 0, seq: 17, what: Progress::KillCredit { to: 1, target: 0x0010_4C1D, target_base: 0x0010_4C1E, npc: true, xp: 10, karma: -5, killer: true, infamy: vec![(0x0010_4C2A, 30)] } },
    Msg::Progress { id: 0, seq: 18, what: Progress::HitCredit { to: 2, target: 0x0010_4C1D, weapon: 0x0E3778, part: u32::MAX, dealt: 12, critical: true, crippled: false, player: 0 } },
    Msg::Npcs {
        seq: 12,
        npcs: vec![
            NpcState { reference: 0x0010_4C3A, feet: [1.0, -2.5, 300.0], heading: 1.5, pitch: -0.2, flags: npc_flag::DRAWN | npc_flag::AIMING, weapon: 0x0E3778, attacks: 255, furniture: 0, base: 0x0010_4C39, level: 12, all_levels: true, rolls: 3, hostile: true, space: 0x0010_4C00, health: HEALTH_UNKNOWN },
            NpcState { reference: 7, feet: [0.0; 3], heading: 0.0, pitch: 0.0, flags: npc_flag::DEAD | npc_flag::SEATED, weapon: 0, attacks: 0, furniture: 0x0010_C055, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space: 0, health: HEALTH_UNKNOWN },
        ],
    },
    Msg::State { id: 70_003, seq: 7, state: state(-12.5) },
    Msg::State { id: 0, seq: u32::MAX, state: PlayerState { place: Place::Interior(0x104C1C), ..state(0.0) } },
    Msg::State {
        id: 2,
        seq: 9,
        state: PlayerState {
            pitch: -0.3,
            flags: flag::DRAWN | flag::SIGHTS,
            weapon: 0x0E3778,
            attacks: 65535,
            attack_kind: attack::POWER_LEFT,
            reloads: 3,
            worn: [1, 2, 3, 0, 0, 0, 0, 0, 0, 0],
            worn_len: 3,
            pipboy: 2,
            furniture: 0x0011_C601,
            more: more_flag::SWIMMING,
            emote: EmoteState { id: 5, variant: 1, phase: emote::STAY, step: 2, t: 3.25 },
            health: 37,
            ammo: 0x0013_E440,
            ..state(4.0)
        },
    },
    Msg::Bye { id: 70_004 },
    Msg::Restarting,
    ]
}

/// Every sample as its packet's bytes (the fuzzers' seeds).
pub fn seeds() -> Vec<Vec<u8>> {
    samples().iter().map(encode).collect()
}

/// A packet's bytes as anyone might send them: decoded, never a panic; what decodes
/// encodes to a packet that decodes again.
pub fn packet(bytes: &[u8]) {
    if let Some(m) = decode(bytes) {
        assert!(decode(&encode(&m)).is_some(), "a decoded message encodes to one that decodes: {m:?}");
    }
}

/// A reliable item's bytes as anyone might send them: every reader of the replication
/// stream tries it, and none panics.
pub fn item(bytes: &[u8]) {
    use crate::repl;
    let _ = repl::unpack_chat(bytes);
    let _ = repl::unpack_trade(bytes);
    let _ = repl::unpack_changes(bytes);
    let _ = repl::unpack_digest(bytes);
    let _ = repl::unpack_carry(bytes);
    let _ = repl::unpack_loose(bytes);
    let _ = repl::unpack_stash(bytes);
    let _ = repl::unpack_life(bytes);
    let _ = repl::unpack_account(bytes);
    let _ = repl::unpack_wager(bytes);
    let _ = repl::unpack_notice(bytes);
    let _ = repl::unpack_party(bytes);
    let _ = repl::unpack_house(bytes);
    let _ = repl::unpack_effects(bytes);
}

/// Parts as anyone might send them, read from `bytes` (sender, serial, index, total and a
/// part's length, then its bytes, again and again): put back together never panics and
/// never gives more than `parts::MAX_WHOLE`.
pub fn parts(bytes: &[u8]) {
    let mut r = crate::parts::Reassembly::default();
    let mut b = bytes;
    while b.len() >= 8 {
        let (from, serial, index, total) = (b[0] % 4, u32::from(b[1]), u16::from_le_bytes([b[2], b[3]]), u16::from_le_bytes([b[4], b[5]]));
        let len = usize::from(u16::from_le_bytes([b[6], b[7]])) % (crate::parts::PART + 64);
        b = &b[8..];
        let part = b[..len.min(b.len())].to_vec();
        b = &b[part.len()..];
        if let Some(whole) = r.take(from, serial, index, total, part) {
            assert!(whole.len() <= crate::parts::MAX_WHOLE);
        }
    }
    let _ = crate::parts::unpack(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small, fixed random source (xorshift): the same bytes every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
        fn bytes(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.next() as u8).collect()
        }
    }

    /// `seed` changed a little: a bit or a byte changed, cut short, grown, a run of one
    /// byte written over it.
    fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
        let mut b = seed.to_vec();
        for _ in 0..1 + rng.below(4) {
            match rng.below(5) {
                0 if !b.is_empty() => {
                    let i = rng.below(b.len());
                    b[i] ^= 1 << rng.below(8);
                }
                1 if !b.is_empty() => {
                    let i = rng.below(b.len());
                    b[i] = rng.next() as u8;
                }
                2 => b.truncate(rng.below(b.len() + 1)),
                3 => {
                    let n = rng.below(64);
                    b.extend(rng.bytes(n));
                }
                _ if !b.is_empty() => {
                    let (i, v) = (rng.below(b.len()), [0x00, 0xFF, 0x7F, 0x80][rng.below(4)]);
                    let n = rng.below(b.len() - i + 1);
                    b[i..i + n].fill(v);
                }
                _ => {}
            }
        }
        b
    }

    /// Random bytes and every sample mutated thousands of times: `decode` never panics,
    /// and what it reads goes round again.
    #[test]
    fn decode_takes_any_bytes() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..20_000 {
            let n = rng.below(1500);
            packet(&rng.bytes(n));
        }
        // With the magic and version in front, so the kinds' readers are reached.
        let mut head = MAGIC.to_vec();
        head.extend_from_slice(&VERSION.to_le_bytes());
        for _ in 0..20_000 {
            let mut b = head.clone();
            let n = rng.below(600);
            b.extend(rng.bytes(n));
            packet(&b);
        }
        for seed in seeds() {
            for _ in 0..2_000 {
                packet(&mutate(&mut rng, &seed));
            }
        }
    }

    /// Every reader of the replication stream takes any bytes: random, and real items
    /// mutated.
    #[test]
    fn the_stream_items_take_any_bytes() {
        use crate::repl;
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let seeds: Vec<Vec<u8>> = vec![
            repl::pack_chat(&repl::Chat::Say { channel: repl::chat_channel::GLOBAL, text: "hello".into() }),
            repl::pack_account(&repl::Account::LogIn { name: "six".into(), password: "pw".into(), lang: "en".into() }),
            repl::pack_account(&repl::Account::PluginsPart { serial: 1, index: 0, total: 1, bytes: vec![1, 2] }),
            repl::pack_wager(&repl::Wager { game: 1, payer: 3, place: 7, item: 15, change: -20, with: vec![2, 3] }),
            repl::pack_stash(&repl::Stash::Steal { serial: 1, victim: 7, item: 15, count: 3, put: false }),
            repl::pack_notice("Safe zone"),
        ];
        for _ in 0..20_000 {
            let n = rng.below(crate::rel::ITEM_MAX + 64);
            let mut b = rng.bytes(n);
            // A kind's first byte, so every reader gets past it.
            if let Some(k) = b.first_mut() {
                *k %= 16;
            }
            item(&b);
        }
        for seed in &seeds {
            for _ in 0..5_000 {
                item(&mutate(&mut rng, seed));
            }
        }
    }

    /// Parts in any order, any number, any size, forged totals and indices: never a
    /// panic, never more than the whole's limit; real parts come back whole.
    #[test]
    fn parts_take_any_bytes() {
        let mut rng = Rng(0xA076_1D64_78BD_642F);
        for _ in 0..5_000 {
            let n = rng.below(4000);
            parts(&rng.bytes(n));
        }
        let whole: Vec<u8> = (0..20_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        let cut = crate::parts::pack(&whole);
        let mut r = crate::parts::Reassembly::default();
        let total = cut.len() as u16;
        let mut got = None;
        for (i, p) in cut.into_iter().enumerate().rev() {
            got = r.take(1, 9, i as u16, total, p).or(got);
        }
        assert_eq!(got, Some(whole), "parts in reverse order come back whole");
    }
}
