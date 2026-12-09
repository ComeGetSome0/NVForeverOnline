//! Who a server's player is, and where its session is in its life (online-server.md
//! §26.43, the Online architecture's stage 3).
//!
//! **Five identities, kept apart.** The wire names a player by its link's slot, a number
//! from 1 that the link gives the next player as soon as the last one in it is gone: a
//! [`ConnectionId`]. Nothing about who the player is may be decided by it alone. A
//! [`SessionId`] is one player's time in a slot: the slot and the link's generation for
//! it (`net::Session` numbers every new player it takes; a player that comes back from a
//! dropout, by its token from whatever address, keeps its generation). An [`AccountId`]
//! is an account as the database keys it (its name, case ignored), a [`CharacterId`] a
//! kept character as the database keys it (today its account's name); the character's
//! object in the world keeps its `FormId`.
//!
//! **One owner of a session's life** ([`Sessions`]). A session goes
//! [`Phase::Connected`] → [`Phase::Authenticated`] → [`Phase::CharacterLoaded`] →
//! [`Phase::Synchronizing`] → [`Phase::Playing`], each step only from the one before it;
//! beside that it may be *lost* for a while (the link's dropout, [`Sessions::lost`],
//! [`Sessions::back`]) and it ends once, by [`Sessions::close`], whatever the reason
//! (a goodbye, the grace run out, a kick, a newer session in its slot). An account is
//! taken by one session from the moment its password is being checked
//! ([`Sessions::reserve`]) until that session closes or the check fails: a second log-in
//! to it meanwhile is refused. What comes back later (the database's answer, a character
//! read) carries the session it was asked for ([`Ticket`]), and is taken only while that
//! very session is still open: a new player in the same slot is another session.
//!
//! Nothing here knows the game: `engine/nvforever/src/online/sessions.rs` drives it from
//! the link's events and releases each system's share of a closed session.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Instant;

/// A player's slot on the link, as the wire names it (1 and up; 0 is the server). The
/// link gives it to the next player once its last one is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(pub u8);

/// One player's session: its slot and the link's generation for the player in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId {
    pub conn: ConnectionId,
    pub generation: u32,
}

impl SessionId {
    /// The server itself, as a player's game names what it hears from it (slot 0, no
    /// generation): never a player's session.
    pub const SERVER: SessionId = SessionId { conn: ConnectionId(0), generation: 0 };

    pub const fn new(slot: u8, generation: u32) -> Self {
        Self { conn: ConnectionId(slot), generation }
    }

    /// The wire's number for it.
    pub const fn slot(self) -> u8 {
        self.conn.0
    }

    /// It as one number (its generation above its slot), for tables of crates that do not
    /// know sessions (`nvf_play::phys::PhysState::remote`).
    pub const fn key(self) -> u64 {
        ((self.generation as u64) << 8) | self.conn.0 as u64
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "player {} (session {})", self.conn.0, self.generation)
    }
}

/// An account as the database keys it: its name, case ignored.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountId(String);

impl AccountId {
    pub fn new(name: &str) -> Self {
        Self(name.trim().to_lowercase())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A kept character as the database keys it (its account's name, case ignored; one
/// character an account) and its public id: the number the players know it by on the wire
/// (`net::PlayerId`, schema 10, online-server.md §26.57), given once by the database and
/// never to another character.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CharacterId {
    name: String,
    public: u32,
}

impl CharacterId {
    pub fn new(name: &str, public: u32) -> Self {
        Self { name: name.trim().to_lowercase(), public }
    }

    pub fn as_str(&self) -> &str {
        &self.name
    }

    /// Its public id (never 0: that is the server's).
    pub fn public(&self) -> u32 {
        self.public
    }
}

/// Where a session is (module notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// On the link; logged in to no account (its password may be being checked).
    Connected,
    /// Logged in to an account; no character kept yet (asked for, or being made).
    Authenticated,
    /// Its character is kept by the server (read back or made): its movement is taken.
    CharacterLoaded,
    /// Let in: the others hear it, its character and place are on their way to its game.
    Synchronizing,
    /// Its game is in the world: its first state after being let in came.
    Playing,
}

impl Phase {
    pub fn word(self) -> &'static str {
        match self {
            Phase::Connected => "connected",
            Phase::Authenticated => "logged in",
            Phase::CharacterLoaded => "character loaded",
            Phase::Synchronizing => "synchronizing",
            Phase::Playing => "playing",
        }
    }
}

/// Why a session closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closed {
    /// It said goodbye.
    Left,
    /// It was lost for longer than the link's grace.
    Expired,
    /// The server sent it away.
    Kicked(String),
    /// A newer session took its slot before its end was heard.
    Replaced,
}

impl fmt::Display for Closed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Closed::Left => f.write_str("left"),
            Closed::Expired => f.write_str("lost for too long"),
            Closed::Kicked(why) => write!(f, "sent away: {why}"),
            Closed::Replaced => f.write_str("replaced by a newer player in its slot"),
        }
    }
}

/// Why a log-in may not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No such session open now (it closed, or another is in its slot).
    NoSession,
    /// This session is logged in already, or checking a log-in.
    Busy,
    /// Another session has the account, or is checking a log-in to it.
    Taken,
}

/// A log-in under way: the session it is for and the account it would log in to. The
/// database's answer is taken with it only while that session is open
/// ([`Sessions::authenticated`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub session: SessionId,
    pub account: AccountId,
}

/// One open session.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: SessionId,
    pub phase: Phase,
    /// The account as its name was given (for the log and the others' lists), once
    /// logged in.
    pub name: Option<String>,
    pub account: Option<AccountId>,
    /// A log-in being checked: the account it holds meanwhile.
    pub checking: Option<AccountId>,
    pub character: Option<CharacterId>,
    pub opened: Instant,
    /// Since when its link has been quiet (the link's dropout), if it is.
    pub lost: Option<Instant>,
    /// The server asked its link to end it ([`Sessions::closing`]): nothing it sends is
    /// taken, and its account stays its own until the end is heard and its share
    /// released.
    pub closing: Option<Closed>,
}

/// Every open session of a server (module notes).
#[derive(Default)]
pub struct Sessions {
    by_slot: BTreeMap<ConnectionId, Entry>,
    /// Each account held: logged in or being checked.
    accounts: BTreeMap<AccountId, SessionId>,
}

impl Sessions {
    /// A new player in its slot. A session still open there (its end not yet heard) is
    /// closed first and given back, for its share to be released.
    pub fn open(&mut self, id: SessionId, now: Instant) -> Option<(Entry, Closed)> {
        let old = self.by_slot.get(&id.conn).map(|e| e.id).filter(|o| *o != id).and_then(|o| self.close(o).map(|(e, _)| (e, Closed::Replaced)));
        self.by_slot.entry(id.conn).or_insert(Entry { id, phase: Phase::Connected, name: None, account: None, checking: None, character: None, opened: now, lost: None, closing: None });
        old
    }

    /// The session open in `conn` now (closing or not).
    pub fn in_slot(&self, conn: ConnectionId) -> Option<SessionId> {
        self.by_slot.get(&conn).map(|e| e.id)
    }

    /// The session in slot `slot` whose messages are taken: open and not closing.
    pub fn current(&self, slot: u8) -> Option<SessionId> {
        self.by_slot.get(&ConnectionId(slot)).filter(|e| e.closing.is_none()).map(|e| e.id)
    }

    /// Session `id`'s entry while it is open (closing or not).
    pub fn get(&self, id: SessionId) -> Option<&Entry> {
        self.by_slot.get(&id.conn).filter(|e| e.id == id)
    }

    fn get_mut(&mut self, id: SessionId) -> Option<&mut Entry> {
        self.by_slot.get_mut(&id.conn).filter(|e| e.id == id)
    }

    /// Whether session `id` is open and not closing: what it sends is taken, what was
    /// asked for it is given.
    pub fn live(&self, id: SessionId) -> bool {
        self.get(id).is_some_and(|e| e.closing.is_none())
    }

    /// `id` while it is live ([`Sessions::live`]).
    pub fn if_live(&self, id: SessionId) -> Option<SessionId> {
        self.live(id).then_some(id)
    }

    /// Session `id`'s phase while it is live.
    pub fn phase(&self, id: SessionId) -> Option<Phase> {
        self.get(id).filter(|e| e.closing.is_none()).map(|e| e.phase)
    }

    /// The account session `id` is logged in to, while it is live.
    pub fn account(&self, id: SessionId) -> Option<&AccountId> {
        self.get(id).filter(|e| e.closing.is_none()).and_then(|e| e.account.as_ref())
    }

    /// The account's name as given at its log-in, while session `id` is live.
    pub fn name(&self, id: SessionId) -> Option<&str> {
        self.get(id).filter(|e| e.closing.is_none() && e.account.is_some()).and_then(|e| e.name.as_deref())
    }

    /// The session holding `account` (logged in, or checking a log-in to it).
    pub fn holder(&self, account: &AccountId) -> Option<SessionId> {
        self.accounts.get(account).copied()
    }

    /// Every open session, by slot.
    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.by_slot.values()
    }

    /// The sessions taking messages (not closing), as the link's view of them
    /// (`net::Session::set_sessions`): slot, generation and public id (0 before its
    /// character is loaded).
    pub fn view(&self) -> std::collections::HashMap<u8, (u32, u32)> {
        self.by_slot.values().filter(|e| e.closing.is_none()).map(|e| (e.id.slot(), (e.id.generation, e.character.as_ref().map_or(0, CharacterId::public)))).collect()
    }

    /// Session `id`'s public id, once its character is loaded (closing or not).
    pub fn public(&self, id: SessionId) -> Option<u32> {
        self.get(id).and_then(|e| e.character.as_ref()).map(CharacterId::public)
    }

    /// The live session whose character has public id `public` (one at most: a character is
    /// its account's, and an account is held by one session).
    pub fn by_public(&self, public: u32) -> Option<SessionId> {
        (public != 0).then(|| self.by_slot.values().find(|e| e.closing.is_none() && e.character.as_ref().is_some_and(|c| c.public == public)).map(|e| e.id)).flatten()
    }

    pub fn len(&self) -> usize {
        self.by_slot.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_slot.is_empty()
    }

    /// Start a log-in of session `id` to `name`'s account: the account is held by it until
    /// the answer, refused to any other.
    pub fn reserve(&mut self, id: SessionId, name: &str) -> Result<Ticket, Refusal> {
        let account = AccountId::new(name);
        let e = self.by_slot.get(&id.conn).filter(|e| e.id == id && e.closing.is_none()).ok_or(Refusal::NoSession)?;
        if e.phase != Phase::Connected || e.checking.is_some() {
            return Err(Refusal::Busy);
        }
        if self.accounts.get(&account).is_some_and(|h| *h != id) {
            return Err(Refusal::Taken);
        }
        self.accounts.insert(account.clone(), id);
        if let Some(e) = self.get_mut(id) {
            e.checking = Some(account.clone());
        }
        Ok(Ticket { session: id, account })
    }

    /// The database took `ticket`'s log-in, its account named `name`: its session is
    /// logged in, if it is still that session and still live. Whether it was.
    pub fn authenticated(&mut self, ticket: &Ticket, name: &str) -> bool {
        let fresh = self.get(ticket.session).is_some_and(|e| e.closing.is_none() && e.checking.as_ref() == Some(&ticket.account));
        if !fresh {
            return false;
        }
        let Some(e) = self.get_mut(ticket.session) else { return false };
        e.checking = None;
        e.account = Some(ticket.account.clone());
        e.name = Some(name.to_string());
        e.phase = Phase::Authenticated;
        true
    }

    /// `ticket`'s log-in was refused (or its answer is not to be had): the account is
    /// free again, if this session still held it.
    pub fn check_failed(&mut self, ticket: &Ticket) {
        if let Some(e) = self.get_mut(ticket.session) {
            if e.checking.as_ref() == Some(&ticket.account) {
                e.checking = None;
            }
        }
        if self.accounts.get(&ticket.account) == Some(&ticket.session) && self.get(ticket.session).is_none_or(|e| e.account.as_ref() != Some(&ticket.account)) {
            self.accounts.remove(&ticket.account);
        }
    }

    /// The server keeps session `id`'s character (read back or made): its movement is
    /// taken from now. Whether it stepped there (only from [`Phase::Authenticated`]).
    pub fn character_loaded(&mut self, id: SessionId, character: CharacterId) -> bool {
        // One character is in the world once: a public id another session holds is refused
        // (its account is held by that one already; this is the last word, §26.57).
        if self.by_public(character.public).is_some_and(|other| other != id) {
            return false;
        }
        self.step(id, Phase::Authenticated, Phase::CharacterLoaded, |e| e.character = Some(character))
    }

    /// Session `id` was let in: its character and place go to its game.
    pub fn synchronizing(&mut self, id: SessionId) -> bool {
        self.step(id, Phase::CharacterLoaded, Phase::Synchronizing, |_| {})
    }

    /// Session `id`'s game is in the world.
    pub fn playing(&mut self, id: SessionId) -> bool {
        self.step(id, Phase::Synchronizing, Phase::Playing, |_| {})
    }

    fn step(&mut self, id: SessionId, from: Phase, to: Phase, f: impl FnOnce(&mut Entry)) -> bool {
        match self.get_mut(id).filter(|e| e.closing.is_none() && e.phase == from) {
            Some(e) => {
                e.phase = to;
                f(e);
                true
            }
            None => false,
        }
    }

    /// Session `id`'s link went quiet at `now` (its slot and phase stay).
    pub fn lost(&mut self, id: SessionId, now: Instant) {
        if let Some(e) = self.get_mut(id) {
            e.lost.get_or_insert(now);
        }
    }

    /// Session `id`'s link is heard again (from whatever address).
    pub fn back(&mut self, id: SessionId) {
        if let Some(e) = self.get_mut(id) {
            e.lost = None;
        }
    }

    /// The server is ending session `id` (`why`): nothing it sends is taken from now, its
    /// account stays held until [`Sessions::close`]. Whether it was live.
    pub fn closing(&mut self, id: SessionId, why: Closed) -> bool {
        match self.get_mut(id).filter(|e| e.closing.is_none()) {
            Some(e) => {
                e.closing = Some(why);
                true
            }
            None => false,
        }
    }

    /// Session `id` is over: its entry and the reason (a closing one's own, else `None`),
    /// and its account free. The one way a session ends.
    pub fn close(&mut self, id: SessionId) -> Option<(Entry, Option<Closed>)> {
        self.get(id)?;
        let e = self.by_slot.remove(&id.conn)?;
        self.accounts.retain(|_, s| *s != id);
        let why = e.closing.clone();
        Some((e, why))
    }
}

/// What one of the link's events meant for the sessions ([`Sessions::hear`]).
#[derive(Debug)]
pub enum Heard {
    /// Not a player's event (what a guest hears from its host).
    NotAPlayers,
    /// A new session; one still open in its slot was closed first (its share to release).
    Opened { session: SessionId, replaced: Option<(Entry, Closed)> },
    /// A session ended: its entry and why. Its share is released now, before anything
    /// later in the frame's events (a new player in its slot among them).
    Closed(Entry, Closed),
    Lost(SessionId),
    Back(SessionId),
    /// Something session `0` sent: take it as that session's.
    From(SessionId),
    /// A slot with no session taking messages (closing, or never opened): drop it.
    Stale(u8),
}

impl Sessions {
    /// One of the host link's events, in the order the link gave them: the one place a
    /// slot becomes a session. A server calls it for every event before any system sees
    /// it, so a slot's leaving and a new player in it, in one frame, are two sessions.
    pub fn hear(&mut self, e: &crate::net::Event, now: Instant) -> Heard {
        use crate::net::Event;
        let Some(slot) = e.sender() else { return Heard::NotAPlayers };
        match e {
            Event::Joined { generation, .. } => {
                let session = SessionId::new(slot, *generation);
                let replaced = self.open(session, now);
                Heard::Opened { session, replaced }
            }
            Event::Left(_) => match self.in_slot(ConnectionId(slot)) {
                Some(id) => {
                    let lost = self.get(id).is_some_and(|e| e.lost.is_some());
                    match self.close(id) {
                        Some((entry, why)) => Heard::Closed(entry, why.unwrap_or(if lost { Closed::Expired } else { Closed::Left })),
                        None => Heard::Stale(slot),
                    }
                }
                None => Heard::Stale(slot),
            },
            Event::Lost(_) => match self.current(slot) {
                Some(id) => {
                    self.lost(id, now);
                    Heard::Lost(id)
                }
                None => Heard::Stale(slot),
            },
            Event::Back(_) => match self.current(slot) {
                Some(id) => {
                    self.back(id);
                    Heard::Back(id)
                }
                None => Heard::Stale(slot),
            },
            _ => self.current(slot).map_or(Heard::Stale(slot), Heard::From),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid(slot: u8, generation: u32) -> SessionId {
        SessionId::new(slot, generation)
    }

    #[test]
    fn the_phases_go_in_order() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let a = sid(1, 1);
        assert!(s.open(a, now).is_none());
        assert_eq!(s.phase(a), Some(Phase::Connected));
        assert!(!s.character_loaded(a, CharacterId::new("Six", 6)), "no character before the log-in");
        let t = s.reserve(a, "Six").unwrap();
        assert!(s.authenticated(&t, "Six"));
        assert!(!s.synchronizing(a), "not let in before its character");
        assert!(s.character_loaded(a, CharacterId::new("six", 6)));
        assert_eq!((s.public(a), s.by_public(6), s.by_public(7), s.by_public(0)), (Some(6), Some(a), None, None));
        assert_eq!(s.view().get(&a.slot()), Some(&(a.generation, 6)));
        assert!(!s.playing(a));
        assert!(s.synchronizing(a) && s.playing(a));
        assert_eq!(s.phase(a), Some(Phase::Playing));
        assert_eq!(s.account(a), Some(&AccountId::new("SIX")));
        assert_eq!(s.name(a), Some("Six"));
    }

    /// A slot taken again (§26.57): the one who left is named by its public id by no one,
    /// the new player by its own; the old id is never the new player's.
    #[test]
    fn a_public_id_names_no_one_once_its_slot_is_taken_again() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let (old, new) = (sid(3, 1), sid(3, 2));
        s.open(old, now);
        let t = s.reserve(old, "Cass").unwrap();
        assert!(s.authenticated(&t, "Cass") && s.character_loaded(old, CharacterId::new("Cass", 70)));
        assert_eq!(s.by_public(70), Some(old));
        // A trade, a wager or a hit named player 70 then; it leaves and Boone takes slot 3.
        let (_, why) = s.close(old).unwrap();
        assert!(why.is_none());
        s.open(new, now);
        assert_eq!((s.by_public(70), s.public(new)), (None, None), "before its character, the new player has no public id");
        let t = s.reserve(new, "Boone").unwrap();
        assert!(s.authenticated(&t, "Boone") && s.character_loaded(new, CharacterId::new("Boone", 71)));
        assert_eq!((s.by_public(70), s.by_public(71)), (None, Some(new)), "what named player 70 reaches nobody");
        assert_eq!(s.view().get(&3), Some(&(2, 71)));
        // Cass back in another slot: the same id, the same character.
        let back = sid(4, 3);
        s.open(back, now);
        let t = s.reserve(back, "cass").unwrap();
        assert!(s.authenticated(&t, "cass") && s.character_loaded(back, CharacterId::new("Cass", 70)));
        assert_eq!((s.by_public(70), s.by_public(71)), (Some(back), Some(new)));
    }

    /// One character is never twice in the world: a second session loading a public id
    /// a live session has is refused.
    #[test]
    fn one_character_is_never_in_the_world_twice() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let (a, b) = (sid(1, 1), sid(2, 2));
        for (id, name) in [(a, "Veronica"), (b, "Arcade")] {
            s.open(id, now);
            let t = s.reserve(id, name).unwrap();
            assert!(s.authenticated(&t, name));
        }
        assert!(s.character_loaded(a, CharacterId::new("Veronica", 9)));
        assert!(!s.character_loaded(b, CharacterId::new("Veronica", 9)), "the same character twice");
        assert_eq!((s.phase(b), s.by_public(9)), (Some(Phase::Authenticated), Some(a)));
        // Its account is held too: the same name is refused at the log-in already.
        let c = sid(3, 3);
        s.open(c, now);
        assert!(matches!(s.reserve(c, "VERONICA"), Err(Refusal::Taken)));
    }

    #[test]
    fn an_account_is_held_from_its_check() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let (a, b) = (sid(1, 1), sid(2, 2));
        s.open(a, now);
        s.open(b, now);
        let t = s.reserve(a, "Cass").unwrap();
        assert_eq!(s.reserve(b, "cass"), Err(Refusal::Taken), "being checked for another");
        assert_eq!(s.reserve(a, "Boone"), Err(Refusal::Busy), "one log-in at a time");
        s.check_failed(&t);
        let t = s.reserve(b, "CASS").unwrap();
        assert!(s.authenticated(&t, "Cass"));
        assert_eq!(s.reserve(a, "cass"), Err(Refusal::Taken), "logged in elsewhere");
        s.close(b);
        assert!(s.reserve(a, "cass").is_ok(), "free once its session closed");
    }

    #[test]
    fn an_answer_for_another_session_is_not_taken() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let a = sid(3, 7);
        s.open(a, now);
        let t = s.reserve(a, "Veronica").unwrap();
        s.close(a);
        let b = sid(3, 8);
        s.open(b, now);
        assert!(!s.authenticated(&t, "Veronica"), "the slot's new player is not the one asked for");
        assert_eq!(s.phase(b), Some(Phase::Connected));
        assert!(s.holder(&AccountId::new("veronica")).is_none());
        s.check_failed(&t);
        assert!(s.reserve(b, "Veronica").is_ok());
    }

    #[test]
    fn a_closing_session_takes_nothing_and_keeps_its_account() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let a = sid(1, 1);
        s.open(a, now);
        let t = s.reserve(a, "Arcade").unwrap();
        assert!(s.authenticated(&t, "Arcade"));
        assert!(s.closing(a, Closed::Kicked("test".into())));
        assert!(!s.live(a) && s.current(1).is_none() && s.account(a).is_none());
        assert_eq!(s.holder(&AccountId::new("arcade")), Some(a), "held until its share is released");
        let (e, why) = s.close(a).unwrap();
        assert_eq!((e.id, why), (a, Some(Closed::Kicked("test".into()))));
        assert!(s.holder(&AccountId::new("arcade")).is_none());
        assert!(s.close(a).is_none(), "closed once");
    }

    #[test]
    fn a_new_player_in_an_open_slot_replaces_the_old() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let a = sid(4, 1);
        s.open(a, now);
        let t = s.reserve(a, "Raul").unwrap();
        assert!(s.authenticated(&t, "Raul"));
        let b = sid(4, 2);
        let (old, why) = s.open(b, now).expect("the old one closed");
        assert_eq!((old.id, why), (a, Closed::Replaced));
        assert_eq!(s.current(4), Some(b));
        assert!(s.account(b).is_none() && s.holder(&AccountId::new("raul")).is_none());
        assert!(s.open(b, now).is_none(), "the same session again changes nothing");
    }

    #[test]
    fn lost_and_back_keep_the_session() {
        let (mut s, now) = (Sessions::default(), Instant::now());
        let a = sid(1, 5);
        s.open(a, now);
        s.lost(a, now);
        assert!(s.get(a).unwrap().lost.is_some() && s.live(a));
        s.back(a);
        assert!(s.get(a).unwrap().lost.is_none());
    }
}
