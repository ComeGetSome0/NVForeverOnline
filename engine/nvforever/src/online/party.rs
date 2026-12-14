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

use super::lang;
use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net::{Place, PlayerId};
use nvf_net::repl::{self, Party, PartyPlace};
use nvf_net::sessions::{Phase, SessionId};
use std::collections::BTreeMap;
use std::fmt::Display;
use std::sync::RwLock;

/// Real seconds an invitation waits for its answer [design].
pub const INVITE_SECONDS: f32 = 30.0;
/// Real seconds between the members' places sent [design: a map's mark need not be newer].
const PLACES_EVERY: f32 = 1.0;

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

static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// The parties' settings in force (the defaults until server.toml sets them).
pub fn settings() -> Settings {
    SETTINGS.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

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
    fn key(self) -> &'static str {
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
type OnGame = (BTreeMap<FormId, u32>, BTreeMap<u32, FormId>, Settings);

/// The server's state: the book, what each session was last told (by session: a new
/// player in a slot is told its own), and the chat's `/party` lines not yet read (`chat`
/// fills them). The messages heard are `replication`'s (`party_in`).
#[derive(Resource, Default)]
pub struct Parties {
    book: Book<SessionId>,
    told: BTreeMap<SessionId, (PlayerId, Vec<(PlayerId, String)>)>,
    told_invite: BTreeMap<SessionId, PlayerId>,
    places_at: f32,
    on_game: Option<OnGame>,
    /// `/party <words>` heard in the chat, by sender.
    pub(in crate::online) lines: Vec<(SessionId, String)>,
}

impl Parties {
    /// Whether sessions `a` and `b` are in one party now.
    pub(in crate::online) fn together(&self, a: SessionId, b: SessionId) -> bool {
        self.book.party_of(a).is_some_and(|p| self.book.party_of(b) == Some(p))
    }
}

/// What a player asks, from the wheel or the chat.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    Invite(Option<SessionId>),
    Answer(bool),
    Leave,
    Kick(Option<SessionId>),
    List,
    Usage,
}

/// The session a name in the chat means, of the players in the world: its character's
/// name whole (any case), else the one name that starts so.
fn named(name: &str, players: &[(SessionId, String)]) -> Option<SessionId> {
    let low = name.trim().to_lowercase();
    if low.is_empty() {
        return None;
    }
    if let Some(p) = players.iter().find(|p| p.1.to_lowercase() == low) {
        return Some(p.0);
    }
    let starts: Vec<&(SessionId, String)> = players.iter().filter(|p| p.1.to_lowercase().starts_with(&low)).collect();
    (starts.len() == 1).then(|| starts[0].0)
}

/// A `/party` line's words as an ask.
fn ask_of(words: &str, players: &[(SessionId, String)]) -> Ask {
    let (verb, rest) = words.trim().split_once(char::is_whitespace).map_or((words.trim(), ""), |(v, r)| (v, r.trim()));
    match verb.to_ascii_lowercase().as_str() {
        "" | "list" | "who" => Ask::List,
        "invite" | "add" if !rest.is_empty() => Ask::Invite(named(rest, players)),
        "accept" | "yes" | "join" => Ask::Answer(true),
        "decline" | "no" => Ask::Answer(false),
        "leave" | "quit" => Ask::Leave,
        "kick" | "remove" if !rest.is_empty() => Ask::Kick(named(rest, players)),
        _ => Ask::Usage,
    }
}

/// The server, each frame (module notes).
pub fn party_server(time: Res<Time<Real>>, mut online_state: ResMut<OnlineState>, mut parties: ResMut<Parties>, sessions: Res<crate::online::Sessions>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let heard = std::mem::take(&mut online_state.repl.party_in);
    let lines = std::mem::take(&mut parties.lines);
    let online_state = &*online_state;
    let parties = &mut *parties;
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let now = time.elapsed_secs();
    let set = settings();
    // The players in the world, by their characters' names: who may ask and be asked.
    let players: Vec<(SessionId, String)> = sessions
        .iter()
        .filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing))
        .filter_map(|e| Some((e.id, online_state.peers.of(e.id)?.name.clone())))
        .collect();
    let playing = |s: SessionId| players.iter().any(|p| p.0 == s);
    let name_of = |s: SessionId| super::scripting::who(online_state, &sessions, s).name;
    let lang_of = |s: SessionId| online_state.langs.get(&s).map_or(lang::ENGLISH, String::as_str).to_string();
    let say = |to: SessionId, key: &str, with: &[(&str, &dyn Display)]| {
        link.send_to(to, repl::pack_notice(&lang::text(&lang_of(to), key, with)));
    };
    // Its usage in the asker's chat, not a notice (§26.138).
    let help = |to: SessionId, key: &str| super::chat::help(link, to, &lang::text(&lang_of(to), key, &[]));
    let mut notes: Vec<Note<SessionId>> = Vec::new();
    // A session ended: out of its party, its invitations void.
    for s in parties.book.known() {
        if !sessions.live(s) {
            notes.extend(parties.book.gone(s));
        }
    }
    notes.extend(parties.book.expire(now));
    // What the players ask.
    let mut asks: Vec<(SessionId, Ask)> = Vec::new();
    for (s, m) in heard {
        match m {
            Party::Invite { player } => asks.push((s, Ask::Invite(sessions.by_public(player)))),
            Party::Answer { yes } => asks.push((s, Ask::Answer(yes))),
            Party::Leave => asks.push((s, Ask::Leave)),
            Party::Kick { player } => asks.push((s, Ask::Kick(sessions.by_public(player)))),
            // A ping: to the sender's party alone, named by the server.
            Party::Ping { blob, .. } if playing(s) && blob.len() <= repl::PARTY_PING_MAX => {
                let (Some(from), Some(party)) = (sessions.public(s), parties.book.party_of(s)) else {
                    debug!("party: {}'s ping dropped: in no party", name_of(s));
                    continue;
                };
                let item = repl::pack_party(&Party::Ping { from, blob });
                for m in parties.book.members(party).map_or(&[][..], |g| g.1).iter().filter(|m| **m != s) {
                    link.send_to(*m, item.clone());
                }
            }
            _ => {}
        }
    }
    asks.extend(lines.into_iter().map(|(s, words)| (s, ask_of(&words, &players))));
    for (s, ask) in asks {
        if !playing(s) {
            continue;
        }
        let done = match ask {
            Ask::Invite(Some(to)) if playing(to) => parties.book.invite(s, to, now, set.max_members).map_err(|r| (r, Some(to))),
            Ask::Kick(Some(to)) if playing(to) => parties.book.kick(s, to).map_err(|r| (r, Some(to))),
            Ask::Invite(_) | Ask::Kick(_) => {
                say(s, "party.refused-no-player", &[]);
                continue;
            }
            Ask::Answer(yes) => {
                let by = parties.book.invited_by(s);
                parties.book.answer(s, yes, set.max_members).map_err(|r| (r, by))
            }
            Ask::Leave => parties.book.leave(s).map_err(|r| (r, None)),
            Ask::List => {
                match parties.book.party_of(s).and_then(|p| parties.book.members(p)) {
                    Some((leader, members)) => {
                        let names = members.iter().map(|m| name_of(*m)).collect::<Vec<_>>().join(", ");
                        say(s, "party.list", &[("count", &members.len()), ("max", &set.max_members), ("names", &names), ("leader", &name_of(leader))]);
                    }
                    None => say(s, "party.none", &[]),
                }
                continue;
            }
            Ask::Usage => {
                help(s, "party.usage");
                continue;
            }
        };
        match done {
            Ok(n) => notes.extend(n),
            Err((why, other)) => {
                let other = other.map_or(String::new(), name_of);
                info!("party: {}'s ask refused: {why:?}{}", name_of(s), if other.is_empty() { String::new() } else { format!(" ({other})") });
                say(s, why.key(), &[("name", &other), ("max", &set.max_members)]);
            }
        }
    }
    // What happened, told to those it concerns, each in its language; and to the scripts.
    for note in &notes {
        match note {
            Note::Invited { by, to } => {
                info!("party: {} invites {}", name_of(*by), name_of(*to));
                say(*by, "party.invited", &[("name", &name_of(*to))]);
            }
            Note::Joined { party, who, members } => {
                let leader = parties.book.members(*party).map_or(*who, |g| g.0);
                info!("party: {} joined party {party} ({} members, leader {})", name_of(*who), members.len(), name_of(leader));
                for m in members {
                    if m == who {
                        say(*m, "party.you-joined", &[("name", &name_of(leader))]);
                    } else {
                        say(*m, "party.joined", &[("name", &name_of(*who))]);
                    }
                }
                super::scripting::emit(nvf_lua::Event::PartyJoin { who: super::scripting::who(online_state, &sessions, *who), party: *party });
            }
            Note::Declined { by, who, expired } => {
                info!("party: {} {} {}'s invitation", name_of(*who), if *expired { "did not answer" } else { "declined" }, name_of(*by));
                if sessions.live(*by) {
                    say(*by, if *expired { "party.expired" } else { "party.declined" }, &[("name", &name_of(*who))]);
                }
            }
            Note::Left { party, who, kicked, rest } => {
                info!("party: {} {} party {party} ({} left in it)", name_of(*who), if *kicked { "was sent out of" } else { "left" }, rest.len());
                if sessions.live(*who) {
                    say(*who, if *kicked { "party.you-kicked" } else { "party.you-left" }, &[]);
                }
                for m in rest {
                    say(*m, if *kicked { "party.kicked" } else { "party.left" }, &[("name", &name_of(*who))]);
                }
                super::scripting::emit(nvf_lua::Event::PartyLeave { who: super::scripting::who(online_state, &sessions, *who), party: *party });
            }
            Note::Leader { party, who, members } => {
                info!("party: {} leads party {party} now", name_of(*who));
                for m in members {
                    say(*m, "party.leader", &[("name", &name_of(*who))]);
                }
            }
            Note::Disbanded { party, last } => {
                info!("party: party {party} is no more");
                say(*last, "party.disbanded", &[]);
                super::scripting::emit(nvf_lua::Event::PartyLeave { who: super::scripting::who(online_state, &sessions, *last), party: *party });
            }
        }
    }
    // Each player's party and invitation, told when they change.
    parties.told.retain(|s, _| sessions.live(*s));
    parties.told_invite.retain(|s, _| sessions.live(*s));
    let public = |s: SessionId| sessions.public(s).unwrap_or(0);
    for &(s, _) in &players {
        let state: (PlayerId, Vec<(PlayerId, String)>) = match parties.book.party_of(s).and_then(|p| parties.book.members(p)) {
            Some((leader, members)) => (public(leader), members.iter().map(|m| (public(*m), name_of(*m))).collect()),
            None => (0, Vec::new()),
        };
        if parties.told.get(&s).map_or(!state.1.is_empty(), |t| *t != state) {
            link.send_to(s, repl::pack_party(&Party::State { leader: state.0, members: state.1.clone() }));
            parties.told.insert(s, state);
        }
        let by = parties.book.invited_by(s);
        let by_public = by.map_or(0, public);
        if parties.told_invite.get(&s).copied().unwrap_or(0) != by_public {
            link.send_to(s, repl::pack_party(&Party::Invited { by: by_public, name: by.map_or(String::new(), name_of) }));
            parties.told_invite.insert(s, by_public);
        }
    }
    // Where the members are, for each other's maps.
    if now - parties.places_at >= PLACES_EVERY {
        parties.places_at = now;
        for party in parties.book.parties() {
            let Some((_, members)) = parties.book.members(party) else { continue };
            let places: Vec<(SessionId, PartyPlace)> = members
                .iter()
                .filter_map(|m| {
                    let &(_, st) = online_state.peers.of(*m)?.samples.back()?;
                    Some((*m, PartyPlace { player: sessions.public(*m)?, place: st.place, feet: st.feet, yaw: st.yaw, health: st.health.min(100) }))
                })
                .collect();
            for m in members.iter().filter(|m| playing(**m)) {
                let others: Vec<PartyPlace> = places.iter().filter(|p| p.0 != *m).map(|p| p.1).collect();
                if !others.is_empty() {
                    link.send_to(*m, repl::pack_party(&Party::Places { places: others }));
                }
            }
        }
    }
    // The membership by stand-in actor, for the game's rules and the scripts.
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        let actor = |s: SessionId| online_state.peers.of(s).and_then(|p| p.actor);
        let mut of = BTreeMap::new();
        let mut leaders = BTreeMap::new();
        for party in parties.book.parties() {
            let Some((leader, members)) = parties.book.members(party) else { continue };
            of.extend(members.iter().filter_map(|m| Some((actor(*m)?, party))));
            leaders.extend(actor(leader).map(|a| (party, a)));
        }
        let want: Option<OnGame> = Some((of, leaders, set));
        if parties.on_game != want {
            if let Some((of, leaders, set)) = &want {
                rt.game.set_online_parties(of.clone(), leaders.clone());
                rt.game.online_parties.xp_range = set.xp_range;
                rt.game.online_parties.xp_bonus = set.xp_bonus;
            }
            parties.on_game = want;
        }
    }
}

/// A player's game, each frame (module notes).
pub fn party_client(mut online_state: ResMut<OnlineState>, state: Option<ResMut<nvf_play::online::party::PartyState>>) {
    use nvf_play::online::party::{Ask as Asked, MemberPlace};
    let heard = std::mem::take(&mut online_state.repl.party_in);
    let Some(mut st) = state else { return };
    if !online_state.server_heard() {
        st.clear();
        return;
    }
    if !st.on {
        st.on = true;
    }
    for (_, m) in heard {
        match m {
            Party::State { leader, members } => {
                st.told(leader, members);
            }
            Party::Invited { by, name } => {
                info!("party: {}", if by == 0 { "the invitation is gone".to_string() } else { format!("{name} invites this player") });
                st.invited = (by != 0).then_some((by, name));
            }
            Party::Places { places } => {
                st.places = places
                    .into_iter()
                    .map(|p| {
                        let (interior, world) = match p.place {
                            Place::Interior(c) => (Some(c), 0),
                            Place::Exterior(w) => (None, w),
                        };
                        MemberPlace { player: p.player, interior, world, feet: p.feet, yaw: p.yaw, health: p.health }
                    })
                    .collect();
            }
            Party::Ping { from, blob } => st.pings_in.push((from, blob)),
            _ => {}
        }
    }
    if st.out.is_empty() {
        return;
    }
    let asks = std::mem::take(&mut st.out);
    let Some(link) = online_state.link.as_ref() else { return };
    for ask in asks {
        link.send_reliable(
            None,
            repl::pack_party(&match ask {
                Asked::Invite(player) => Party::Invite { player },
                Asked::Answer(yes) => Party::Answer { yes },
                Asked::Leave => Party::Leave,
                Asked::Kick(player) => Party::Kick { player },
                Asked::Ping(blob) => Party::Ping { from: 0, blob },
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first invitation taken makes the party; only its leader invites and sends out;
    /// it holds no more than its most.
    #[test]
    fn a_party_is_made_by_an_invitation_and_led() {
        let mut b: Book<u32> = Book::default();
        assert_eq!(b.invite(1, 1, 0.0, 3), Err(Refusal::Yourself));
        assert_eq!(b.invite(1, 2, 0.0, 3), Ok(vec![Note::Invited { by: 1, to: 2 }]));
        assert_eq!(b.invite(3, 2, 0.0, 3), Err(Refusal::Invited), "it holds 1's invitation");
        assert_eq!((b.party_of(1), b.invited_by(2)), (None, Some(1)), "no party until it is taken");
        assert_eq!(b.answer(2, true, 3), Ok(vec![Note::Joined { party: 1, who: 2, members: vec![1, 2] }]));
        assert_eq!(b.members(1), Some((1, &[1, 2][..])));
        assert_eq!(b.answer(2, true, 3), Err(Refusal::NoInvite));
        assert_eq!(b.invite(2, 3, 1.0, 3), Err(Refusal::NotLeader));
        assert_eq!(b.invite(3, 1, 1.0, 3), Err(Refusal::InParty));
        assert!(b.invite(1, 3, 1.0, 3).is_ok() && b.answer(3, true, 3).is_ok());
        assert_eq!(b.invite(1, 4, 2.0, 3), Err(Refusal::Full));
        assert_eq!(b.kick(2, 3), Err(Refusal::NotLeader));
        assert_eq!(b.kick(1, 4), Err(Refusal::NotMember));
        assert_eq!(b.kick(1, 3), Ok(vec![Note::Left { party: 1, who: 3, kicked: true, rest: vec![1, 2] }]));
        assert_eq!(b.party_of(3), None);
    }

    /// The leader leaving hands the party on; a party of one is no more; a declined or
    /// late invitation is gone.
    #[test]
    fn leaving_hands_the_party_on_or_ends_it() {
        let mut b: Book<u32> = Book::default();
        for who in [2, 3] {
            b.invite(1, who, 0.0, 6).unwrap();
            b.answer(who, true, 6).unwrap();
        }
        assert_eq!(b.leave(1), Ok(vec![Note::Left { party: 1, who: 1, kicked: false, rest: vec![2, 3] }, Note::Leader { party: 1, who: 2, members: vec![2, 3] }]));
        assert_eq!(b.gone(3), vec![Note::Left { party: 1, who: 3, kicked: false, rest: vec![2] }, Note::Disbanded { party: 1, last: 2 }]);
        assert_eq!((b.party_of(2), b.parties().count()), (None, 0));
        assert_eq!(b.leave(2), Err(Refusal::NotInParty));
        b.invite(2, 3, 10.0, 6).unwrap();
        assert_eq!(b.answer(3, false, 6), Ok(vec![Note::Declined { by: 2, who: 3, expired: false }]));
        b.invite(2, 3, 10.0, 6).unwrap();
        assert!(b.expire(10.0 + INVITE_SECONDS - 1.0).is_empty());
        assert_eq!(b.expire(10.0 + INVITE_SECONDS), vec![Note::Declined { by: 2, who: 3, expired: true }]);
        assert_eq!(b.answer(3, true, 6), Err(Refusal::NoInvite));
        // An inviter gone takes its invitation along.
        b.invite(2, 3, 50.0, 6).unwrap();
        assert!(b.gone(2).is_empty());
        assert_eq!(b.invited_by(3), None);
    }

    /// The chat's words: a name whole or the one that starts so.
    #[test]
    fn the_chats_words_name_a_player() {
        let s = |n: u8| SessionId::new(n, 1);
        let players = vec![(s(1), "Ann".to_string()), (s(2), "Annabel".to_string()), (s(3), "Bob".to_string())];
        assert_eq!(named("ann", &players), Some(s(1)), "the whole name first");
        assert_eq!(named("anna", &players), Some(s(2)));
        assert_eq!(named("b", &players), Some(s(3)));
        assert_eq!(named("an", &players), None, "two start so");
        assert_eq!(ask_of("invite bob", &players), Ask::Invite(Some(s(3))));
        assert_eq!(ask_of("kick nobody", &players), Ask::Kick(None));
        assert_eq!(ask_of("", &players), Ask::List);
        assert_eq!(ask_of("accept", &players), Ask::Answer(true));
        assert_eq!(ask_of("invite", &players), Ask::Usage);
    }

    #[test]
    fn the_settings_read_their_keys() {
        let one = |k: &str, v: &str| (k.to_string(), crate::server_config::Val::One(v.to_string()));
        assert_eq!(settings_from(&[]), Ok(Settings::default()));
        assert_eq!(settings_from(&[one("max_members", "4"), one("xp-range", "3000"), one("xp-bonus", "10")]), Ok(Settings { max_members: 4, xp_range: 3000.0, xp_bonus: 0.1 }));
        assert!(settings_from(&[one("max-members", "1")]).is_err());
        assert!(settings_from(&[one("size", "4")]).is_err());
        assert!(shown(&Settings::default()).starts_with("at most 6 members"));
    }
}
