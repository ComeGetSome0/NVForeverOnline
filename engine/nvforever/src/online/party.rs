//! An online server's parties, their network side (docs/design/online-server.md §23,
//! §26.84; the owner, 2026-12-10: "server-owned parties: invite, accept, leave, kick, a
//! leader; made on the interaction wheel; XP split between a party's members; the ping
//! and the map's marks for the party alone").
//!
//! - **The server owns them** ([`Book`], [`party_server`]): a party is a leader and its
//!   members, at most `[party] max-members`. A player in no party invites another (the
//!   first invitation taken makes the party, the inviter its leader); in a party only the
//!   leader invites and sends a member out; anyone leaves. The leader leaving hands the
//!   party to the member longest in it; a party of one is no more. An invitation waits
//!   [`INVITE_SECONDS`] for its answer. A player whose session ends leaves its party: a
//!   party lasts while its members are on the server (not kept by the database yet).
//! - **Asked two ways**: the interaction wheel's Party slice and its Y/N prompt
//!   (`nvf_play::online::social`, `repl::Party`), and the chat's `/party` (`invite <name>`,
//!   `accept`, `decline`, `leave`, `kick <name>`, nothing: who is in it), which goes to
//!   no channel. The answers are notices, in each player's language (`party.*`,
//!   `server::lang`).
//! - **What the server tells a player**: its party whenever it changes
//!   (`Party::State`), the invitation it holds (`Party::Invited`), where the other
//!   members are, every [`PLACES_EVERY`] (`Party::Places`: the players' own states reach
//!   only those near, and the maps show the party wherever it is), and a member's ping
//!   (`Party::Ping`), which goes to the party alone.
//! - **For the game's rules and the scripts** the membership is put on the server's game
//!   by stand-in actor (`fnv_game::online::party`): a kill's XP is split in the party
//!   (`[party] xp-range`, `xp-bonus`), and quests ask `Game::party_of`,
//!   `Game::party_members`; Lua sees `player.party` and hears `party_join` and
//!   `party_leave` (`server::scripting`).
//! - **A player's game** ([`party_client`]) keeps what the server said in
//!   `nvf_play::online::party::PartyState` and sends what its player asks.
//!
//! Log: `party: ...`.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net::PlayerId;
use nvf_net::repl::{self};
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;
use std::sync::RwLock;

/// Real seconds an invitation waits for its answer [design].
pub const INVITE_SECONDS: f32 = 30.0;

/// `[party]` of server.toml.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The most members a party has.
    pub max_members: usize,
    /// How near a kill a member earns its part of the XP (game units).
    pub xp_range: f64,
    /// What each member beyond the first adds to a kill's XP before it is split (a part
    /// of it: 0.1 for `xp-bonus = 10`).
    pub xp_bonus: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { max_members: 6, xp_range: fnv_game::online::party::XP_RANGE, xp_bonus: 0.0 }
    }
}

pub(crate) static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// Set the parties' settings (server.toml's `[party]`, read at start).
pub fn set_settings(s: Settings) {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Some(s);
}

/// The keys `[party]` takes, and what each is.
pub const KEYS: &[(&str, &str)] = &[
    ("max-members", "the most players in one party (2 to 16; 6 by default)"),
    ("xp-range", "how near a kill a party's member earns its part of the XP, game units (5000 by default)"),
    ("xp-bonus", "percent of a kill's XP added for each member beyond the first before it is split (0 by default: the XP is only split)"),
];

/// `[party]`'s keys as settings: an unknown key or a bad value is an error naming it. A
/// key may be written with `_` for `-`.
pub fn settings_from(keys: &[(String, crate::server_config::Val)]) -> Result<Settings, String> {
    let mut s = Settings::default();
    for (key, val) in keys {
        let key = key.replace('_', "-");
        let one = || val.one(&key).map(str::trim);
        match key.as_str() {
            "max-members" => s.max_members = one()?.parse().ok().filter(|m: &usize| (2..=repl::PARTY_MAX).contains(m)).ok_or_else(|| format!("[party] max-members is a whole number from 2 to {}", repl::PARTY_MAX))?,
            "xp-range" => s.xp_range = one()?.parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0).ok_or("[party] xp-range is a number, 0 or more")?,
            "xp-bonus" => s.xp_bonus = one()?.parse::<f64>().ok().filter(|v| v.is_finite() && (0.0..=100.0).contains(v)).ok_or("[party] xp-bonus is a percent from 0 to 100")? / 100.0,
            _ => return Err(format!("unknown key [party] {key:?} (known: {})", KEYS.iter().map(|k| k.0).collect::<Vec<_>>().join(", "))),
        }
    }
    Ok(s)
}

/// The settings' line for the log.
pub fn shown(s: &Settings) -> String {
    format!("at most {} members; a kill's XP split within {:.0} units, {:.0}% more for each member beyond the first", s.max_members, s.xp_range, s.xp_bonus * 100.0)
}

/// A party: its leader and its members in the order they came (the leader among them).
#[derive(Debug, Clone, PartialEq)]
struct Group<K> {
    leader: K,
    members: Vec<K>,
}

/// What happened in the book, for the notices and the scripts.
#[derive(Debug, Clone, PartialEq)]
pub enum Note<K> {
    /// `by` invited `to`.
    Invited { by: K, to: K },
    /// `who` came into `party`: its members now.
    Joined { party: u32, who: K, members: Vec<K> },
    /// `who` said no to `by`, or did not answer in time (`expired`).
    Declined { by: K, who: K, expired: bool },
    /// `who` left `party` (`kicked`: sent out by its leader): the members left.
    Left { party: u32, who: K, kicked: bool, rest: Vec<K> },
    /// `party` is `who`'s to lead now.
    Leader { party: u32, who: K, members: Vec<K> },
    /// `party` is no more: its last member.
    Disbanded { party: u32, last: K },
}

/// Why the book refuses (a `party.refused-*` text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Yourself,
    NotLeader,
    Full,
    /// The one invited is in a party.
    InParty,
    /// The one invited holds another's invitation.
    Invited,
    /// The one answering is in a party itself by now.
    YouInParty,
    NoInvite,
    NotInParty,
    NotMember,
}

impl Refusal {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Refusal::Yourself => "party.refused-self",
            Refusal::NotLeader => "party.refused-not-leader",
            Refusal::Full => "party.refused-full",
            Refusal::InParty => "party.refused-in-party",
            Refusal::Invited => "party.refused-invited",
            Refusal::YouInParty => "party.refused-you-in-party",
            Refusal::NoInvite => "party.refused-no-invite",
            Refusal::NotInParty => "party.refused-not-in-party",
            Refusal::NotMember => "party.refused-not-member",
        }
    }
}

/// The parties and the invitations waiting, by a key of the player's (the server's: its
/// session). Nothing here knows the link: every change comes back as [`Note`]s.
#[derive(Debug, Clone)]
pub struct Book<K> {
    next: u32,
    parties: BTreeMap<u32, Group<K>>,
    of: BTreeMap<K, u32>,
    /// The one invited → who invited it, and until when.
    invites: BTreeMap<K, (K, f32)>,
}

impl<K> Default for Book<K> {
    fn default() -> Self {
        Book { next: 0, parties: BTreeMap::new(), of: BTreeMap::new(), invites: BTreeMap::new() }
    }
}

impl<K: Ord + Copy> Book<K> {
    /// The party `who` is in.
    pub fn party_of(&self, who: K) -> Option<u32> {
        self.of.get(&who).copied()
    }

    /// A party's leader and its members in the order they came; none for no such party.
    pub fn members(&self, party: u32) -> Option<(K, &[K])> {
        self.parties.get(&party).map(|g| (g.leader, g.members.as_slice()))
    }

    /// Who invited `who`, while the invitation waits.
    pub fn invited_by(&self, who: K) -> Option<K> {
        self.invites.get(&who).map(|i| i.0)
    }

    /// Every party's number.
    pub fn parties(&self) -> impl Iterator<Item = u32> + '_ {
        self.parties.keys().copied()
    }

    /// Everyone the book holds something of: the members, the invited and the inviters.
    pub fn known(&self) -> Vec<K> {
        let mut all: Vec<K> = self.of.keys().copied().chain(self.invites.iter().flat_map(|(to, (by, _))| [*to, *by])).collect();
        all.sort();
        all.dedup();
        all
    }

    fn size_of(&self, who: K) -> usize {
        self.party_of(who).and_then(|p| self.parties.get(&p)).map_or(1, |g| g.members.len())
    }

    fn leads(&self, who: K) -> bool {
        self.party_of(who).and_then(|p| self.parties.get(&p)).is_none_or(|g| g.leader == who)
    }

    /// `by` invites `to` (module notes); `max`: the most members.
    pub fn invite(&mut self, by: K, to: K, now: f32, max: usize) -> Result<Vec<Note<K>>, Refusal> {
        if by == to {
            return Err(Refusal::Yourself);
        }
        if !self.leads(by) {
            return Err(Refusal::NotLeader);
        }
        if self.size_of(by) >= max {
            return Err(Refusal::Full);
        }
        if self.of.contains_key(&to) {
            return Err(Refusal::InParty);
        }
        if self.invites.get(&to).is_some_and(|i| i.0 != by) {
            return Err(Refusal::Invited);
        }
        self.invites.insert(to, (by, now + INVITE_SECONDS));
        Ok(vec![Note::Invited { by, to }])
    }

    /// `who` answers the invitation it holds.
    pub fn answer(&mut self, who: K, yes: bool, max: usize) -> Result<Vec<Note<K>>, Refusal> {
        let (by, _) = self.invites.remove(&who).ok_or(Refusal::NoInvite)?;
        if !yes {
            return Ok(vec![Note::Declined { by, who, expired: false }]);
        }
        if self.of.contains_key(&who) {
            return Err(Refusal::YouInParty);
        }
        // The inviter may have joined another's party meanwhile, or its party filled.
        if !self.leads(by) {
            return Err(Refusal::NoInvite);
        }
        if self.size_of(by) >= max {
            return Err(Refusal::Full);
        }
        let party = match self.party_of(by) {
            Some(p) => p,
            None => {
                self.next += 1;
                self.parties.insert(self.next, Group { leader: by, members: vec![by] });
                self.of.insert(by, self.next);
                // The new leader's own invitation from another is void.
                self.invites.remove(&by);
                self.next
            }
        };
        let g = self.parties.get_mut(&party).ok_or(Refusal::NoInvite)?;
        g.members.push(who);
        self.of.insert(who, party);
        Ok(vec![Note::Joined { party, who, members: g.members.clone() }])
    }

    /// `who` leaves its party.
    pub fn leave(&mut self, who: K) -> Result<Vec<Note<K>>, Refusal> {
        let party = self.party_of(who).ok_or(Refusal::NotInParty)?;
        Ok(self.out(party, who, false))
    }

    /// The leader `by` sends `who` out of its party (itself: it leaves).
    pub fn kick(&mut self, by: K, who: K) -> Result<Vec<Note<K>>, Refusal> {
        let party = self.party_of(by).ok_or(Refusal::NotInParty)?;
        if by == who {
            return self.leave(by);
        }
        if !self.leads(by) {
            return Err(Refusal::NotLeader);
        }
        if self.party_of(who) != Some(party) {
            return Err(Refusal::NotMember);
        }
        Ok(self.out(party, who, true))
    }

    /// `who` is gone from the server: out of its party, its invitations void.
    pub fn gone(&mut self, who: K) -> Vec<Note<K>> {
        self.invites.retain(|to, (by, _)| *to != who && *by != who);
        self.leave(who).unwrap_or_default()
    }

    /// The invitations not answered by `now`.
    pub fn expire(&mut self, now: f32) -> Vec<Note<K>> {
        let late: Vec<(K, K)> = self.invites.iter().filter(|(_, (_, until))| *until <= now).map(|(to, (by, _))| (*to, *by)).collect();
        late.into_iter()
            .map(|(who, by)| {
                self.invites.remove(&who);
                Note::Declined { by, who, expired: true }
            })
            .collect()
    }

    /// `who` out of `party`, and what becomes of the party.
    fn out(&mut self, party: u32, who: K, kicked: bool) -> Vec<Note<K>> {
        let Some(g) = self.parties.get_mut(&party) else { return Vec::new() };
        g.members.retain(|m| *m != who);
        self.of.remove(&who);
        // A leader's invitations go with its leadership.
        self.invites.retain(|_, (by, _)| *by != who);
        let mut notes = vec![Note::Left { party, who, kicked, rest: g.members.clone() }];
        if g.members.len() < 2 {
            let last = g.members.first().copied();
            self.parties.remove(&party);
            if let Some(last) = last {
                self.of.remove(&last);
                self.invites.retain(|_, (by, _)| *by != last);
                notes.push(Note::Disbanded { party, last });
            }
        } else if g.leader == who {
            g.leader = g.members[0];
            notes.push(Note::Leader { party, who: g.leader, members: g.members.clone() });
        }
        notes
    }
}

/// What the server's game was last given: the members and the leaders by actor, and the
/// settings.
pub(crate) type OnGame = (BTreeMap<FormId, u32>, BTreeMap<u32, FormId>, Settings);

/// The server's state: the book, what each session was last told (by session: a new
/// player in a slot is told its own), and the chat's `/party` lines not yet read (`chat`
/// fills them). The messages heard are `replication`'s (`party_in`).
#[derive(Resource, Default)]
pub struct Parties {
    pub(crate) book: Book<SessionId>,
    pub(crate) told: BTreeMap<SessionId, (PlayerId, Vec<(PlayerId, String)>)>,
    pub(crate) told_invite: BTreeMap<SessionId, PlayerId>,
    pub(crate) places_at: f32,
    pub(crate) on_game: Option<OnGame>,
    /// `/party <words>` heard in the chat, by sender.
    pub(in crate::online) lines: Vec<(SessionId, String)>,
}

impl Parties {
    /// A stream started again (`server::retell`): what `s` was told of its party and its
    /// invitation counts as unlike either now, so both are told again, none too.
    pub(in crate::online) fn tell_again(&mut self, s: SessionId) {
        if let Some(t) = self.told.get_mut(&s) {
            *t = (PlayerId::MAX, Vec::new());
        }
        if let Some(t) = self.told_invite.get_mut(&s) {
            *t = PlayerId::MAX;
        }
    }

    /// Whether sessions `a` and `b` are in one party now.
    pub(in crate::online) fn together(&self, a: SessionId, b: SessionId) -> bool {
        self.book.party_of(a).is_some_and(|p| self.book.party_of(b) == Some(p))
    }
}

/// What a player asks, from the wheel or the chat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ask {
    Invite(Option<SessionId>),
    Answer(bool),
    Leave,
    Kick(Option<SessionId>),
    List,
    Usage,
}
