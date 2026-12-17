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
//!   `nvf_net::net::Session::admit`). A player's game shows the log-in form over a black
//!   backdrop and holds every control until then (`nvf_play::joining`), so an honest
//!   player loses nothing.
//! - **Rate.** Each player has a bucket per kind: [`Rule::burst`] messages at once, then
//!   [`Rule::rate`] a second; more are dropped [design: several times what a game sends in
//!   play, so only a flood or a forged client meets them].
//! - **Size.** A message whose payload is over [`Rule::max_bytes`] is dropped (the
//!   decoders already refuse what they cannot read; this is the second line).
//! - **Direction** (§26.164, `nvf_net::rules`): a reliable item of a kind only the server
//!   sends (its world changes, its notices), or of no kind at all, is dropped whatever the
//!   player's phase: an honest game never sends one. Each kind of item has its own row
//!   and bucket, named as `nvf_net::rules::item` names it. (The link drops a player's
//!   other messages of the server's kinds itself, counted in the `guard:` line.)
//!
//! - **Sessions** (§26.43, `online::server::sessions`): a message is its slot's live
//!   session's, and what it may do is that session's phase ([`Phase`]: logged in for an
//!   action, its character loaded for its movement), never what was last said of the slot.
//!   A slot with no live session (closing, or closed) has its messages dropped; its
//!   buckets are the session's, so a new player in the slot starts with full ones.
//!
//! Dropped messages are logged at most once a second a player, with why and which kinds.

use nvf_net::net::{self, Event};
use nvf_net::repl;
use nvf_net::sessions::{Phase, SessionId, Sessions};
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
    /// A kind only the server sends (`nvf_net::rules`): never taken from a player.
    ServerOnly,
    /// No kind any build sends: never taken.
    Unknown,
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
const ACCOUNT: Rule = row("account", Class::Account, 4.0, 32.0, nvf_net::rel::ITEM_MAX);
/// The chat takes one line each half second itself (`online::chat`).
const CHAT: Rule = row("chat", Class::Action, 4.0, 8.0, nvf_net::rel::ITEM_MAX);
const ITEMS: Rule = row("item dropped or taken", Class::Action, 30.0, 60.0, nvf_net::rel::ITEM_MAX);
const STASH: Rule = row("container", Class::Action, 30.0, 60.0, nvf_net::rel::ITEM_MAX);
const TRADE: Rule = row("barter or crafting", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
const WAGER: Rule = row("wager", Class::Action, 10.0, 40.0, nvf_net::rel::ITEM_MAX);
const LIFE: Rule = row("death or respawn", Class::Action, 4.0, 8.0, nvf_net::rel::ITEM_MAX);
const CARRY: Rule = row("object carried", Class::Action, 60.0, 60.0, nvf_net::rel::ITEM_MAX);
/// A digest goes every few seconds, in parts over a big area.
const DIGEST: Rule = row("digest", Class::Action, 30.0, 120.0, nvf_net::rel::ITEM_MAX);
const EFFECTS: Rule = row("effects", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
/// The kinds below had one shared row ("reliable item") before §26.164: the same numbers,
/// a bucket each now.
const GM: Rule = row("game master", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
const TERM: Rule = row("terminal", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
const WINDOW: Rule = row("script window", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
const PARTY: Rule = row("party", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
const HOUSE: Rule = row("house", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
const FACTION: Rule = row("faction", Class::Action, 10.0, 20.0, nvf_net::rel::ITEM_MAX);
/// The server's own kinds and kinds of no build: dropped before their rate counts.
const WORLD_CHANGES: Rule = row("world changes", Class::ServerOnly, 0.0, 0.0, 0);
const NOTICE: Rule = row("notice", Class::ServerOnly, 0.0, 0.0, 0);
const UNKNOWN: Rule = row("reliable item of no kind", Class::Unknown, 0.0, 0.0, 0);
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
    // The host's events name a player by its slot, some as a `PlayerId` (`net::Event`).
    let slot = |id: &u32| u8::try_from(*id).ok();
    Some(match e {
        Event::Joined { id, .. } | Event::Lost(id) | Event::Back(id) | Event::Left(id) => (slot(id)?, PRESENCE, 0),
        Event::RelReset { id } | Event::Stalled { id } | Event::Overflow { id, .. } | Event::QueueHigh { id, .. } => (*id, PRESENCE, 0),
        Event::State { id, .. } => (slot(id)?, STATE, 0),
        Event::Named { id, name } => (slot(id)?, NAME, name.len()),
        Event::Look { id, look } => (slot(id)?, LOOK, look.len()),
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
                Some(repl::kind::GM) => GM,
                Some(repl::kind::TERM) => TERM,
                Some(repl::kind::WINDOW) => WINDOW,
                Some(repl::kind::PARTY) => PARTY,
                Some(repl::kind::HOUSE) => HOUSE,
                Some(repl::kind::FACTION) => FACTION,
                Some(repl::kind::CHANGES) => WORLD_CHANGES,
                Some(repl::kind::NOTICE) => NOTICE,
                _ => UNKNOWN,
            };
            (*id, r, item.len())
        }
        Event::Hit { id, hit } => (*id, HIT, hit.len()),
        Event::Unlocked { id, .. } => (*id, UNLOCK, 0),
        Event::Door { id, .. } => (*id, DOOR, 0),
        Event::Campfire { id, .. } => (*id, CAMPFIRE, 0),
        Event::Table { id, blob, .. } => (slot(id)?, TABLE, blob.len()),
        Event::Anim { id, cue } => (slot(id)?, ANIM, cue.edid.len() + cue.clip.len()),
        Event::Progress { id, what } => (slot(id)?, PROGRESS, what.wire_len()),
        Event::Welcomed(_)
        | Event::Refused
        | Event::HostLost
        | Event::HostBack
        | Event::HostGone
        | Event::HostRestarting
        | Event::HostKey { .. }
        | Event::HostKeyChanged { .. }
        | Event::Npcs(_)
        | Event::Clock(_)
        | Event::Lines(_)
        | Event::Presence { .. }
        | Event::Wear(_)
        | Event::Actors { .. }
        | Event::MoveAck(_) => return None,
    })
}

/// The sender of `e` and its class (the log-in part of [`rule`]).
pub fn class(e: &Event) -> Option<(u8, Class)> {
    rule(e).map(|(id, r, _)| (id, r.class))
}

/// Why `e` is not taken from a session in `phase` (or `None`: taken, or no player's): the
/// log-in part of the gate alone.
pub fn refusal(e: &Event, phase: Phase) -> Option<Refused> {
    match class(e) {
        None | Some((_, Class::Link | Class::Account)) => None,
        Some((_, Class::ServerOnly)) => Some(Refused::WrongWay),
        Some((_, Class::Unknown)) => Some(Refused::NoKind),
        Some((_, Class::Action)) => (phase < Phase::Authenticated).then_some(Refused::NotLoggedIn),
        Some((_, Class::Movement)) if phase < Phase::Authenticated => Some(Refused::NotLoggedIn),
        Some((_, Class::Movement)) => (phase < Phase::CharacterLoaded).then_some(Refused::NoCharacter),
    }
}

/// Whether `e` is taken from a session in `phase` (the log-in part of the gate, [`refusal`]).
#[cfg(test)]
pub fn admitted(e: &Event, phase: Phase) -> bool {
    refusal(e, phase).is_none()
}

/// Why the gate dropped a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NotLoggedIn,
    NoCharacter,
    TooBig,
    TooOften,
    /// Only the server sends it.
    WrongWay,
    /// No build sends it.
    NoKind,
}

impl Refused {
    fn word(self) -> &'static str {
        match self {
            Refused::NotLoggedIn => "logged in to no account",
            Refused::NoCharacter => "no character yet",
            Refused::TooBig => "too big",
            Refused::TooOften => "too often",
            Refused::WrongWay => "only the server sends it",
            Refused::NoKind => "no such kind",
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
    buckets: HashMap<(SessionId, &'static str), Bucket>,
    dropped: BTreeMap<SessionId, Dropped>,
    guard: (net::GuardCounts, Option<Instant>),
    /// Messages from slots with no live session: how many since the last log line, when
    /// it went.
    stale: (u32, Option<Instant>),
}

struct Dropped {
    logged: Option<Instant>,
    count: u32,
    kinds: Vec<(&'static str, Refused)>,
}

impl Gate {
    /// Whether the server takes `e`, sent by session `s` (module notes; `sessions` heard
    /// it first); a dropped one is counted for the log.
    pub fn admit(&mut self, e: &Event, s: SessionId, sessions: &Sessions, now: Instant) -> bool {
        let Some((_, r, bytes)) = rule(e) else { return true };
        let why = if let Some(why) = sessions.phase(s).map_or(Some(Refused::NotLoggedIn), |p| refusal(e, p)) {
            Some(why)
        } else if r.max_bytes > 0 && bytes > r.max_bytes {
            Some(Refused::TooBig)
        } else if !self.take(s, &r, now) {
            Some(Refused::TooOften)
        } else {
            None
        };
        let Some(why) = why else { return true };
        let id = s.slot();
        let d = self.dropped.entry(s).or_insert(Dropped { logged: None, count: 0, kinds: Vec::new() });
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

    /// A message from a slot with no live session (its session closing or closed, `Sessions::
    /// hear`'s `Stale`): dropped, counted, logged at most once a second. Its presence (the
    /// link's leaving of a session already released) is not counted.
    pub fn stale(&mut self, e: &Event, now: Instant) {
        if rule(e).is_some_and(|(_, r, _)| r.class == Class::Link && r.kind == PRESENCE.kind) {
            return;
        }
        self.stale.0 += 1;
        if self.stale.1.is_none_or(|t| now.duration_since(t) >= LOG_EVERY) {
            bevy::log::info!("gate: {} message(s) dropped: their player's session is over", self.stale.0);
            self.stale = (0, Some(now));
        }
    }

    /// A token from session `s`'s bucket for `r`'s kind, if one is left.
    fn take(&mut self, s: SessionId, r: &Rule, now: Instant) -> bool {
        if r.rate <= 0.0 {
            return true;
        }
        let b = self.buckets.entry((s, r.kind)).or_insert(Bucket { tokens: r.burst, at: now });
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f32() * r.rate).min(r.burst);
        b.at = now;
        if b.tokens < 1.0 {
            return false;
        }
        b.tokens -= 1.0;
        true
    }

    /// The link's guard (online-server.md §26.2, `nvf_net::secure`): what it refused,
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
        // A game of another build (§26.58): its packets dropped unanswered, as the player
        // sees no answer; said here so the server's owner knows why it never joined.
        // A player's messages of the server's own kinds, dropped by the link (§26.164).
        let wrong = now.wrong_way.saturating_sub(last.wrong_way);
        if wrong > 0 {
            bevy::log::info!("guard: {wrong} message(s) of a kind only the server sends dropped (last: {})", now.last_wrong_way.unwrap_or("?"));
        }
        let others = now.other_builds.saturating_sub(last.other_builds);
        if others > 0 {
            if let Some((addr, version)) = now.last_other_build {
                bevy::log::warn!("guard: {others} packet(s) of another build dropped unanswered, the last from {addr} (protocol {version}; this server speaks protocol {}): that game cannot join until it is updated", net::VERSION);
            }
        }
        *last = now;
    }

    /// A closed session's share (`online::server::sessions::release`).
    pub fn forget(&mut self, s: SessionId) {
        self.dropped.remove(&s);
        self.buckets.retain(|(id, _), _| *id != s);
    }
}

/// The link lets in each session whose character the server keeps (module notes): from
/// then on the others hear it and it hears them (`nvf_net::net::Link::admit_session`: that
/// session alone), and it is [`Phase::Synchronizing`].
pub fn let_in(link: &net::Link, sessions: &mut Sessions) {
    let loaded: Vec<SessionId> = sessions.iter().filter(|e| e.closing.is_none() && e.phase == Phase::CharacterLoaded).map(|e| e.id).collect();
    for s in loaded {
        if link.admit_session(s) && sessions.synchronizing(s) {
            bevy::log::info!("gate: player {} has its character: the others see it now (session {})", s.slot(), s.generation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_net::net::Progress;

    fn chat() -> Event {
        Event::Reliable { id: 2, item: repl::pack_chat(&repl::Chat::Say { channel: repl::chat_channel::GLOBAL, text: "hi".into() }) }
    }

    /// A table with session 2 (generation 1) in `phase`.
    fn table(phase: Phase) -> (Sessions, SessionId) {
        let (mut t, s) = (Sessions::default(), SessionId::new(2, 1));
        t.open(s, Instant::now());
        if phase >= Phase::Authenticated {
            let k = t.reserve(s, "Six").unwrap();
            assert!(t.authenticated(&k, "Six"));
        }
        if phase >= Phase::CharacterLoaded {
            assert!(t.character_loaded(s, nvf_net::sessions::CharacterId::new("Six", 6)));
        }
        (t, s)
    }

    /// A player not logged in has only its link and account taken (not its movement);
    /// once logged in, everything.
    #[test]
    fn a_player_not_logged_in_is_heard_only_for_its_account() {
        let account = Event::Reliable { id: 2, item: repl::pack_account(&repl::Account::LogIn { name: "six".into(), password: "pw".into(), lang: "en".into() }) };
        let look = Event::Look { id: 2, look: vec![1] };
        for e in [Event::Joined { id: 2, name: "Six".into(), generation: 1 }, Event::Left(2), Event::RelReset { id: 2 }, account, look] {
            assert!(admitted(&e, Phase::Connected), "{e:?}");
        }
        let ask = Event::Progress { id: 2, what: Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() } };
        let hit = Event::Hit { id: 2, hit: vec![1, 2, 3] };
        let door = Event::Door { id: 2, reference: 0x1234, open: true };
        let state = Event::State { id: 2, state: net::PlayerState::at(net::Place::Exterior(0), [0.0; 3], 0.0) };
        let steps = Event::Inputs { id: 2, first: 1, frames: vec![net::InputFrame::default()] };
        for e in [chat(), ask, hit, door, state.clone(), steps.clone()] {
            assert!(!admitted(&e, Phase::Connected), "{e:?}");
            assert!(admitted(&e, Phase::CharacterLoaded), "logged in: {e:?}");
        }
        // Movement waits for a character too; actions only for the log-in.
        for e in [state, steps] {
            assert_eq!(refusal(&e, Phase::Authenticated), Some(Refused::NoCharacter), "{e:?}");
        }
        assert!(admitted(&chat(), Phase::Authenticated));
        // The host's own messages (on a client) are no player's.
        assert!(admitted(&Event::HostGone, Phase::Connected));
    }

    #[test]
    fn the_gate_drops_and_counts() {
        let mut g = Gate::default();
        let t = Instant::now();
        let (out, s) = table(Phase::Connected);
        assert!(!g.admit(&chat(), s, &out, t));
        assert!(!g.admit(&chat(), s, &out, t));
        assert_eq!(g.dropped[&s].count, 1, "the first was logged, the second waits");
        let (logged, s) = table(Phase::CharacterLoaded);
        assert!(g.admit(&chat(), s, &logged, t));
        g.forget(s);
        assert!(g.dropped.is_empty() && g.buckets.is_empty());
    }

    /// A session that is closing is nobody's: its messages are not taken.
    #[test]
    fn a_closing_session_is_not_heard() {
        let mut g = Gate::default();
        let (mut t, s) = table(Phase::CharacterLoaded);
        assert!(t.closing(s, nvf_net::sessions::Closed::Kicked("test".into())));
        assert!(!g.admit(&chat(), s, &t, Instant::now()));
    }

    /// A kind's burst is taken at once, then its rate: a flood is cut, play is not; each
    /// session and each kind has its own bucket, and a new session in the slot starts full.
    #[test]
    fn a_flood_is_cut_to_the_rate() {
        let mut g = Gate::default();
        let t = Instant::now();
        let (mut sessions, s) = table(Phase::CharacterLoaded);
        let door = |id| Event::Door { id, reference: 0x1234, open: true };
        let taken = (0..100).filter(|_| g.admit(&door(2), s, &sessions, t)).count();
        assert_eq!(taken, DOOR.burst as usize, "the burst, then nothing at once");
        assert!(g.admit(&chat(), s, &sessions, t), "another kind's bucket is full");
        // A second on: the rate's worth again.
        let later = t + Duration::from_secs(1);
        let taken = (0..100).filter(|_| g.admit(&door(2), s, &sessions, later)).count();
        assert_eq!(taken, DOOR.rate as usize);
        // Presence is never limited.
        assert!((0..1000).all(|_| g.admit(&Event::Lost(2), s, &sessions, later)));
        // The next player in slot 2 is another session: its buckets are its own.
        let next = SessionId::new(2, 2);
        sessions.close(s);
        sessions.open(next, later);
        let k = sessions.reserve(next, "Seven").unwrap();
        assert!(sessions.authenticated(&k, "Seven") && sessions.character_loaded(next, nvf_net::sessions::CharacterId::new("Seven", 7)));
        assert!(g.admit(&door(2), next, &sessions, later));
    }

    /// A payload over its kind's size is dropped, whoever sends it.
    #[test]
    fn an_oversized_message_is_dropped() {
        let mut g = Gate::default();
        let t = Instant::now();
        let (sessions, s) = table(Phase::CharacterLoaded);
        assert!(!g.admit(&Event::Hit { id: 2, hit: vec![0; net::HIT_MAX + 1] }, s, &sessions, t));
        assert!(g.admit(&Event::Hit { id: 2, hit: vec![0; net::HIT_MAX] }, s, &sessions, t));
        assert!(!g.admit(&Event::Look { id: 2, look: vec![0; net::LOOK_MAX + 1] }, s, &sessions, t));
    }

    /// Every kind a player may send has a row with a sane rate (the table is whole).
    #[test]
    fn every_row_is_sane() {
        for r in [STATE, NAME, LOOK, INPUTS, ACCOUNT, CHAT, ITEMS, STASH, TRADE, WAGER, LIFE, CARRY, DIGEST, EFFECTS, GM, TERM, WINDOW, PARTY, HOUSE, FACTION, HIT, UNLOCK, DOOR, CAMPFIRE, TABLE, ANIM, PROGRESS] {
            assert!(r.rate > 0.0 && r.burst >= r.rate.min(r.burst) && r.burst >= 1.0, "{r:?}");
        }
    }

    /// Each kind of reliable item has the row `nvf_net::rules` names, and the kinds only
    /// the server sends are never taken from a player (§26.164).
    #[test]
    fn each_reliable_kind_has_its_rules_row() {
        for k in 1..=repl::kind::FACTION {
            let flow = nvf_net::rules::item(k).unwrap();
            let e = Event::Reliable { id: 2, item: vec![k] };
            let (_, r, _) = rule(&e).unwrap();
            assert_eq!(r.kind, flow.name, "kind {k}");
            assert_eq!(flow.from.from_client(), !matches!(r.class, Class::ServerOnly), "kind {k}");
            if !flow.from.from_client() {
                assert_eq!(refusal(&e, Phase::CharacterLoaded), Some(Refused::WrongWay), "kind {k}");
            }
        }
        let none = Event::Reliable { id: 2, item: vec![200] };
        assert_eq!(refusal(&none, Phase::CharacterLoaded), Some(Refused::NoKind));
    }
}
