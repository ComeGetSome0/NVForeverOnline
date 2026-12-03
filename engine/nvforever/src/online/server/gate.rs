//! An online server's inbound gate (private fork, docs/design/online-server.md §25 stage 0
//! and §26.1 stage 3; §21.5's lesson from FOnline, every message a client sends checked):
//! one table ([`rule`]) says, for every kind of message a player sends, whether it needs a
//! log-in, how often it may come and how big it may be, and [`Gate::admit`] holds each
//! message to it before any system sees it, so no system has to check the account, the
//! rate or the size itself.
//!
//! - **Log-in.** Until a player is logged in to an account (`online::accounts`), the server
//!   takes from it only the link's own messages and its account's; every action (chat, a
//!   dropped or picked-up item, a shared container, a barter, a death, a shot or hit, an
//!   unlock, a door, a character's parts...) and its movement (its state and steps) are
//!   dropped (§26.2: before, movement was taken, so a player not logged in had a stand-in
//!   in the world, its area simulated and NPCs fighting it). Its movement waits further,
//!   until the server keeps a character for it (made through the menus or read back,
//!   `online::characters`): a player making its character is in nobody's world, and it is
//!   let into the others' only then ([`Gate::let_in`]). Admitted before log-in: the
//!   handshake and presence (joining, losing and regaining the link, leaving, its name)
//!   and its look (kept for its stand-in; the link passes it to nobody before log-in,
//!   `nvf_coop::net::Session::admit`). A player's game shows the log-in form over a black
//!   backdrop and holds every control until then (`nvf_play::joining`), so an honest
//!   player loses nothing.
//! - **Rate.** Each player has a bucket per kind: [`Rule::burst`] messages at once, then
//!   [`Rule::rate`] a second; more are dropped [design: several times what a game sends in
//!   play, so only a flood or a forged client meets them].
//! - **Size.** A message whose payload is over [`Rule::max_bytes`] is dropped (the
//!   decoders already refuse what they cannot read; this is the second line).
//!
//! Dropped messages are logged at most once a second a player, with why and which kinds.

use nvf_coop::net::{self, Event};
use nvf_coop::repl;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

/// How often a player's dropped messages are logged.
pub const LOG_EVERY: Duration = Duration::from_secs(1);

/// Whether a message needs its sender logged in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The link's own, presence and movement: taken from anyone.
    Link,
    /// The player's account (log in, register, a new character's sheet): taken from anyone.
    Account,
    /// Anything else: taken only from a player logged in.
    Action,
    /// Its movement (state, steps): taken only from a player with a character kept.
    Movement,
}

/// The table's row for one kind of message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    /// A short name, for the log.
    pub kind: &'static str,
    pub class: Class,
    /// Messages a second, once the burst is spent (0: no limit).
    pub rate: f32,
    /// Messages at once.
    pub burst: f32,
    /// The payload's most bytes, or entries for a list of steps (0: no limit: a
    /// fixed-size message).
    pub max_bytes: usize,
}

const fn row(kind: &'static str, class: Class, rate: f32, burst: f32, max_bytes: usize) -> Rule {
    Rule { kind, class, rate, burst, max_bytes }
}

/// What the link itself makes of a player's packets (joined, lost, back, left, a new
/// stream): not limited.
const PRESENCE: Rule = row("presence", Class::Link, 0.0, 0.0, 0);
/// A player's state: 20 a second in play ([`net::SEND_HZ`]).
const STATE: Rule = row("state", Class::Movement, 60.0, 60.0, 0);
const NAME: Rule = row("name", Class::Link, 2.0, 5.0, 0);
const LOOK: Rule = row("look", Class::Link, 2.0, 5.0, net::LOOK_MAX);
/// A predicting player's steps: a few a packet, at its physics rate.
const INPUTS: Rule = row("movement steps", Class::Movement, 120.0, 120.0, net::INPUTS_MAX);
/// A log-in, and the list of plugins and the sheet before it, each in a few parts.
const ACCOUNT: Rule = row("account", Class::Account, 4.0, 32.0, nvf_coop::rel::ITEM_MAX);
/// The chat takes one line each half second itself (`online::chat`).
const CHAT: Rule = row("chat", Class::Action, 4.0, 8.0, nvf_coop::rel::ITEM_MAX);
const ITEMS: Rule = row("item dropped or taken", Class::Action, 30.0, 60.0, nvf_coop::rel::ITEM_MAX);
const STASH: Rule = row("container", Class::Action, 30.0, 60.0, nvf_coop::rel::ITEM_MAX);
const TRADE: Rule = row("barter or crafting", Class::Action, 10.0, 20.0, nvf_coop::rel::ITEM_MAX);
const WAGER: Rule = row("wager", Class::Action, 10.0, 40.0, nvf_coop::rel::ITEM_MAX);
const LIFE: Rule = row("death or respawn", Class::Action, 4.0, 8.0, nvf_coop::rel::ITEM_MAX);
const CARRY: Rule = row("object carried", Class::Action, 60.0, 60.0, nvf_coop::rel::ITEM_MAX);
/// A digest goes every few seconds, in parts over a big area.
const DIGEST: Rule = row("digest", Class::Action, 30.0, 120.0, nvf_coop::rel::ITEM_MAX);
const EFFECTS: Rule = row("effects", Class::Action, 10.0, 20.0, nvf_coop::rel::ITEM_MAX);
const RELIABLE: Rule = row("reliable item", Class::Action, 10.0, 20.0, nvf_coop::rel::ITEM_MAX);
/// Hits: an automatic weapon's rate, each sent in copies the link counts once.
const HIT: Rule = row("hit", Class::Action, 30.0, 60.0, net::HIT_MAX);
const UNLOCK: Rule = row("unlock", Class::Action, 5.0, 10.0, 0);
const DOOR: Rule = row("door", Class::Action, 10.0, 20.0, 0);
const CAMPFIRE: Rule = row("campfire", Class::Action, 5.0, 10.0, 0);
const TABLE: Rule = row("table game", Class::Action, 30.0, 60.0, net::TABLE_MAX);
const ANIM: Rule = row("animation", Class::Action, 10.0, 20.0, net::ANIM_TEXT_MAX * 2 + 16);
/// Progress: a character goes in many parts at once (its sheet, a sync).
const PROGRESS: Rule = row("progress", Class::Action, 200.0, 400.0, 4096);

/// The sender of `e`, its row of the table and its payload's bytes; `None` for one no
/// player sends (the server's own, on a player's game).
pub fn rule(e: &Event) -> Option<(u8, Rule, usize)> {
    Some(match e {
        Event::Joined { id, .. } | Event::Lost(id) | Event::Back(id) | Event::Left(id) | Event::RelReset { id } => (*id, PRESENCE, 0),
        Event::State { id, .. } => (*id, STATE, 0),
        Event::Named { id, name } => (*id, NAME, name.len()),
        Event::Look { id, look } => (*id, LOOK, look.len()),
        Event::Inputs { id, frames, .. } => (*id, INPUTS, frames.len()),
        Event::Reliable { id, item } => {
            let r = match item.first().copied() {
                Some(repl::kind::ACCOUNT) => ACCOUNT,
                Some(repl::kind::CHAT) => CHAT,
                Some(repl::kind::LOOSE) => ITEMS,
                Some(repl::kind::STASH) => STASH,
                Some(repl::kind::TRADE) => TRADE,
                Some(repl::kind::LIFE) => LIFE,
                Some(repl::kind::WAGER) => WAGER,
                Some(repl::kind::CARRY) => CARRY,
                Some(repl::kind::DIGEST) => DIGEST,
                Some(repl::kind::EFFECTS) => EFFECTS,
                _ => RELIABLE,
            };
            (*id, r, item.len())
        }
        Event::Hit { id, hit } => (*id, HIT, hit.len()),
        Event::Unlocked { id, .. } => (*id, UNLOCK, 0),
        Event::Door { id, .. } => (*id, DOOR, 0),
        Event::Campfire { id, .. } => (*id, CAMPFIRE, 0),
        Event::Table { id, blob, .. } => (*id, TABLE, blob.len()),
        Event::Anim { id, cue } => (*id, ANIM, cue.edid.len() + cue.clip.len()),
        Event::Progress { id, what } => (*id, PROGRESS, what.wire_len()),
        Event::Welcomed(_)
        | Event::Refused
        | Event::HostLost
        | Event::HostBack
        | Event::HostGone
        | Event::HostKey { .. }
        | Event::HostKeyChanged { .. }
        | Event::Npcs(_)
        | Event::Clock(_)
        | Event::Lines(_)
        | Event::Presence { .. }
        | Event::Wear(_)
        | Event::Revived { .. }
        | Event::Actors { .. }
        | Event::MoveAck(_) => return None,
    })
}

/// The sender of `e` and its class (the log-in part of [`rule`]).
pub fn class(e: &Event) -> Option<(u8, Class)> {
    rule(e).map(|(id, r, _)| (id, r.class))
}

/// Why `e` is not taken, its sender `logged_in` or not and with a `character` kept or not
/// (or `None`: taken, or no player's): the log-in part of the gate alone.
pub fn refusal(e: &Event, logged_in: impl Fn(u8) -> bool, character: impl Fn(u8) -> bool) -> Option<Refused> {
    match class(e) {
        None | Some((_, Class::Link | Class::Account)) => None,
        Some((id, Class::Action)) => (!logged_in(id)).then_some(Refused::NotLoggedIn),
        Some((id, Class::Movement)) if !logged_in(id) => Some(Refused::NotLoggedIn),
        Some((id, Class::Movement)) => (!character(id)).then_some(Refused::NoCharacter),
    }
}

/// Whether `e` is taken (the log-in part of the gate, [`refusal`]).
#[cfg(test)]
pub fn admitted(e: &Event, logged_in: impl Fn(u8) -> bool, character: impl Fn(u8) -> bool) -> bool {
    refusal(e, logged_in, character).is_none()
}

/// Why the gate dropped a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NotLoggedIn,
    NoCharacter,
    TooBig,
    TooOften,
}

impl Refused {
    fn word(self) -> &'static str {
        match self {
            Refused::NotLoggedIn => "logged in to no account",
            Refused::NoCharacter => "no character yet",
            Refused::TooBig => "too big",
            Refused::TooOften => "too often",
        }
    }
}

/// One player's bucket for one kind: tokens left, and when last filled.
struct Bucket {
    tokens: f32,
    at: Instant,
}

/// The gate's state: per player, each kind's bucket, and what was dropped since its last
/// log line; the link's guard's counts last logged.
#[derive(Default)]
pub struct Gate {
    buckets: HashMap<(u8, &'static str), Bucket>,
    dropped: BTreeMap<u8, Dropped>,
    guard: (net::GuardCounts, Option<Instant>),
    /// Players the link has let in (§26.2).
    let_in: std::collections::BTreeSet<u8>,
}

struct Dropped {
    logged: Option<Instant>,
    count: u32,
    kinds: Vec<(&'static str, Refused)>,
}

impl Gate {
    /// Whether the server takes `e` (module notes); a dropped one is counted for the log.
    pub fn admit(&mut self, e: &Event, logged_in: impl Fn(u8) -> bool, character: impl Fn(u8) -> bool, now: Instant) -> bool {
        let Some((id, r, bytes)) = rule(e) else { return true };
        let why = if let Some(why) = refusal(e, &logged_in, &character) {
            Some(why)
        } else if r.max_bytes > 0 && bytes > r.max_bytes {
            Some(Refused::TooBig)
        } else if !self.take(id, &r, now) {
            Some(Refused::TooOften)
        } else {
            None
        };
        let Some(why) = why else { return true };
        let d = self.dropped.entry(id).or_insert(Dropped { logged: None, count: 0, kinds: Vec::new() });
        d.count += 1;
        if !d.kinds.contains(&(r.kind, why)) {
            d.kinds.push((r.kind, why));
        }
        if d.logged.is_none_or(|t| now.duration_since(t) >= LOG_EVERY) {
            let kinds: Vec<String> = d.kinds.iter().map(|(k, w)| format!("{k}: {}", w.word())).collect();
            bevy::log::info!("gate: player {}: {} message(s) dropped ({})", id + 1, d.count, kinds.join(", "));
            d.logged = Some(now);
            d.count = 0;
            d.kinds.clear();
        }
        false
    }

    /// A token from player `id`'s bucket for `r`'s kind, if one is left.
    fn take(&mut self, id: u8, r: &Rule, now: Instant) -> bool {
        if r.rate <= 0.0 {
            return true;
        }
        let b = self.buckets.entry((id, r.kind)).or_insert(Bucket { tokens: r.burst, at: now });
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f32() * r.rate).min(r.burst);
        b.at = now;
        if b.tokens < 1.0 {
            return false;
        }
        b.tokens -= 1.0;
        true
    }

    /// The link's guard (online-server.md §26.2, `nvf_coop::secure`): what it refused,
    /// logged at most once a second while it goes on (`guard: ...`). Cookies are logged
    /// only by the ten a second or more: each join is answered with one.
    pub fn log_guard(&mut self, now: net::GuardCounts, wall: Instant) {
        let (last, at) = &mut self.guard;
        if at.is_some_and(|t| wall.duration_since(t) < LOG_EVERY) {
            return;
        }
        *at = Some(wall);
        let (a, b) = (last.links, now.links);
        let mut parts = Vec::new();
        for (n, what) in [
            (b.per_address.saturating_sub(a.per_address), "handshakes refused: too many from one address"),
            (b.all.saturating_sub(a.all), "handshakes refused: too many at once"),
            (b.full.saturating_sub(a.full), "handshakes refused: too many links"),
            (b.resets.saturating_sub(a.resets), "resets not sent"),
            (now.per_address.saturating_sub(last.per_address), "joins refused: too many players from one address"),
            (b.half_open.saturating_sub(a.half_open), "links forgotten with no player on them"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        let cookies = b.cookies.saturating_sub(a.cookies);
        if cookies >= 10 || (!parts.is_empty() && cookies > 0) {
            parts.insert(0, format!("{cookies} first messages answered with a cookie"));
        }
        if !parts.is_empty() {
            bevy::log::info!("guard: {}; {} links kept", parts.join(", "), now.kept);
        }
        *last = now;
    }

    /// The link lets in each player the server keeps a character for (module notes): from
    /// then on the others hear it and it hears them (`nvf_coop::net::Session::admit`).
    pub fn let_in(&mut self, link: &net::Link, here: &[u8], character: impl Fn(u8) -> bool) {
        self.let_in.retain(|id| here.contains(id));
        for &id in here {
            if character(id) && self.let_in.insert(id) {
                link.admit(id);
                bevy::log::info!("gate: player {id} has its character: the others see it now");
            }
        }
    }

    /// Forget players no longer here.
    pub fn keep(&mut self, here: impl Fn(u8) -> bool) {
        self.dropped.retain(|id, _| here(*id));
        self.buckets.retain(|(id, _), _| here(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_coop::net::Progress;

    fn chat() -> Event {
        Event::Reliable { id: 2, item: repl::pack_chat(&repl::Chat::Say { channel: repl::chat_channel::GLOBAL, text: "hi".into() }) }
    }

    /// A player not logged in has only its link and account taken (not its movement);
    /// once logged in, everything.
    #[test]
    fn a_player_not_logged_in_is_heard_only_for_its_account() {
        let out = |_| false;
        let account = Event::Reliable { id: 2, item: repl::pack_account(&repl::Account::LogIn { name: "six".into(), password: "pw".into() }) };
        let look = Event::Look { id: 2, look: vec![1] };
        for e in [Event::Joined { id: 2, name: "Six".into() }, Event::Left(2), Event::RelReset { id: 2 }, account, look] {
            assert!(admitted(&e, out, out), "{e:?}");
        }
        let ask = Event::Progress { id: 2, what: Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() } };
        let hit = Event::Hit { id: 2, hit: vec![1, 2, 3] };
        let door = Event::Door { id: 2, reference: 0x1234, open: true };
        let state = Event::State { id: 2, state: net::PlayerState::at(net::Place::Exterior(0), [0.0; 3], 0.0) };
        let steps = Event::Inputs { id: 2, first: 1, frames: vec![net::InputFrame::default()] };
        for e in [chat(), ask, hit, door, state.clone(), steps.clone()] {
            assert!(!admitted(&e, out, out), "{e:?}");
            assert!(admitted(&e, |id| id == 2, |id| id == 2), "logged in: {e:?}");
            assert!(!admitted(&e, |id| id == 3, |id| id == 3), "another player's log-in is not its");
        }
        // Movement waits for a character too; actions only for the log-in.
        for e in [state, steps] {
            assert_eq!(refusal(&e, |_| true, out), Some(Refused::NoCharacter), "{e:?}");
        }
        assert!(admitted(&chat(), |_| true, out));
        // The host's own messages (on a client) are no player's.
        assert!(admitted(&Event::HostGone, out, out));
    }

    #[test]
    fn the_gate_drops_and_counts() {
        let mut g = Gate::default();
        let t = Instant::now();
        assert!(!g.admit(&chat(), |_| false, |_| false, t));
        assert!(!g.admit(&chat(), |_| false, |_| false, t));
        assert_eq!(g.dropped[&2].count, 1, "the first was logged, the second waits");
        assert!(g.admit(&chat(), |_| true, |_| true, t));
        g.keep(|_| false);
        assert!(g.dropped.is_empty() && g.buckets.is_empty());
    }

    /// A kind's burst is taken at once, then its rate: a flood is cut, play is not; each
    /// player and each kind has its own bucket.
    #[test]
    fn a_flood_is_cut_to_the_rate() {
        let mut g = Gate::default();
        let t = Instant::now();
        let door = |id| Event::Door { id, reference: 0x1234, open: true };
        let taken = (0..100).filter(|_| g.admit(&door(2), |_| true, |_| true, t)).count();
        assert_eq!(taken, DOOR.burst as usize, "the burst, then nothing at once");
        assert!(g.admit(&door(3), |_| true, |_| true, t), "another player's bucket is full");
        assert!(g.admit(&chat(), |_| true, |_| true, t), "another kind's bucket is full");
        // A second on: the rate's worth again.
        let later = t + Duration::from_secs(1);
        let taken = (0..100).filter(|_| g.admit(&door(2), |_| true, |_| true, later)).count();
        assert_eq!(taken, DOOR.rate as usize);
        // Presence is never limited.
        assert!((0..1000).all(|_| g.admit(&Event::Lost(2), |_| true, |_| true, later)));
    }

    /// A payload over its kind's size is dropped, whoever sends it.
    #[test]
    fn an_oversized_message_is_dropped() {
        let mut g = Gate::default();
        let t = Instant::now();
        assert!(!g.admit(&Event::Hit { id: 2, hit: vec![0; net::HIT_MAX + 1] }, |_| true, |_| true, t));
        assert!(g.admit(&Event::Hit { id: 2, hit: vec![0; net::HIT_MAX] }, |_| true, |_| true, t));
        assert!(!g.admit(&Event::Look { id: 2, look: vec![0; net::LOOK_MAX + 1] }, |_| true, |_| true, t));
    }

    /// Every kind a player may send has a row with a sane rate (the table is whole).
    #[test]
    fn every_row_is_sane() {
        for r in [STATE, NAME, LOOK, INPUTS, ACCOUNT, CHAT, ITEMS, STASH, TRADE, WAGER, LIFE, CARRY, DIGEST, EFFECTS, RELIABLE, HIT, UNLOCK, DOOR, CAMPFIRE, TABLE, ANIM, PROGRESS] {
            assert!(r.rate > 0.0 && r.burst >= r.rate.min(r.burst) && r.burst >= 1.0, "{r:?}");
        }
    }
}
