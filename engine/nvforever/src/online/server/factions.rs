//! The players' own factions (private fork, docs/design/online-server.md §26.123; the
//! owner, 2026-12-13: "factions are needed, with a window to run one; a faction is
//! founded only for N caps; the window shows the faction's figures and runs it; the
//! faction's name stands over its players"). Guilds of players: nothing of the data
//! files' own factions (the FACT records, a player's standing with them) is touched.
//!
//! **A faction** has a name (unique whatever its case), a leader, officers and members: a
//! character is of one faction at most. It is founded for `[faction]`'s `price` in caps,
//! taken from the founder as one operation (`ops`); joining one costs nothing. The ranks
//! ([`LEADER`], [`OFFICER`], [`MEMBER`]): an officer invites players and sends members
//! out; the leader also makes a member an officer and back, sends officers out, hands
//! the faction over to another of it and disbands it. Anyone but the leader leaves; the
//! leader hands the faction over first, or disbands it. It is kept in the database
//! (`nvf_store`, schema 15: `faction`, `faction_member`, `faction_log`), read at the
//! server's start and held here; each change is written at once.
//!
//! **The window** is the server's own, drawn by the player's game as a script's is
//! (`repl::Window`, nvf-play `script_window`): the server says what is in it and hears
//! the button pressed. F6 in a player's game (`repl::Faction::Open`) or the chat's
//! `/faction` opens it. One of no faction reads what founding costs and what it carries,
//! types a name and founds (asked once more before the caps go), or answers the invitation
//! it holds. One of a faction reads its figures (its leader, its members and how many are
//! in the world now, its age, its strength), its members as a list, and has the buttons of
//! its rank. The window's ids all start
//! with [`WINDOW`], which the scripts' windows may not use.
//!
//! Its pages (§26.293; the owner, 2026-12-28), a row at its top: **Faction**, the above;
//! **Statistics**, what its members did against other players while of it: the players of
//! no faction and the players of other factions they killed (never an NPC or a creature,
//! nor one another), their deaths, the points they captured, the points it holds, and its
//! **strength** in one number ([`strength`]); **Rating**, every faction by strength;
//! **Map**, the World Map with the points of `captures` on it and who holds each. One of no
//! faction has the first and the last two.
//!
//! **A player killed**: the server's word that a player died (`life`) and the player that
//! last hurt it within the combat's seconds (`combat_lock::foe`). Not an arena's death; one
//! victim counts for a faction once in [`REPEAT`] seconds, so two friends make no figures
//! by killing each other again and again.
//!
//! **Over the heads**: each player is told the faction of every player in the world
//! (`repl::Faction::Tag`), and its game writes it over that player's name tag (nvf-play
//! `world_marks`).
//!
//! **The treasury** (§26.129; the owner, 2026-12-13): caps a faction holds as one sum.
//! Any member puts caps in, from what it carries; `[faction]`'s `treasury-withdraw` says
//! which rank and up takes them out (the officers and the leader by default), into what
//! it carries. Each is one operation on the member's caps (`ops`) and the treasury's new
//! figure written at once (`nvf_store`, schema 16: `faction_treasury`; who and how much
//! in `faction_log`). **It is reached only at a bank** (the owner, 2026-12-14: "the
//! faction's treasury only through the bank"): a bank terminal's or a banker's page
//! Faction treasury (`online::terminals`, [`Factions::bank_move`]); the factions' window
//! only reads its sum. The members in the world are told of each move. A faction
//! disbanded by its leader hands its treasury to that leader; by the operator, to the
//! leader when it is in the world (else the caps are gone, and the log says how many).
//!
//! **The faction's vault** (§26.135; the owner, 2026-12-14): items a faction keeps at a
//! bank, as a player's own vault is kept (each bank its own, the bank's limits), opened
//! by a banker's Faction vault. It is the bank's [`Holder::Vault`](super::ops::Holder)
//! of the account [`vault_account`] (the faction's number with the top bit set: no
//! character has one so high). Any member puts in; the ranks that take caps out of the
//! treasury take items out (`stash`, [`Factions::mine`]). A faction whose vault holds
//! anything is not disbanded by its leader until it is emptied; the operator's disband
//! leaves its items kept, and says so.
//!
//! **The faction's chat** (§26.129): a line on the chat's third channel
//! (`repl::chat_channel::FACTION`: Tab in the chat box of one of a faction, or `/f
//! <words>` on any channel) goes to the faction's members in the world wherever they
//! are, and to nobody else; it is not written over the sayer's head.
//!
//! Members hurt each other as any two players do [the owner, 2026-12-13: harm between a
//! faction's members stays on, always; there is no setting for it].
//!
//! The chat's `/faction`: nothing (the window), `accept`, `decline`, `invite <player>`;
//! `/f <words>` says them to the faction.
//! The operator's: `factions`, `faction info <name>`, `faction disband <name>`.
//!
//! The words are this game's own, in English: the interface's font draws no Cyrillic yet,
//! which is also why a faction's name is of Latin letters [design].
//!
//! Not done yet [design]: a faction's house, Lua's events.
//!
//! Log: `factions: ...`.

use super::ops::{Live, Outcome};
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl;
use nvf_net::sessions::{Phase, SessionId};
use nvf_store::{FactionMemberRow, FactionOp, FactionRow};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, RwLock};

/// The ranks, as kept.
pub const MEMBER: u8 = 0;
pub const OFFICER: u8 = 1;
pub const LEADER: u8 = 2;

/// What every window id of the factions starts with.
pub const WINDOW: &str = "faction";
const W_MAIN: &str = "faction";
const W_INVITE: &str = "faction-invite";
const W_CONFIRM: &str = "faction-confirm";
/// The most caps a treasury holds [design].
const TREASURY_MAX: i64 = 1_000_000_000;
/// The treasury's last ins and outs held, and shown on the bank's page of it.
const LEDGER: usize = 20;

/// Real seconds an invitation waits for its answer.
const INVITE_SECONDS: f32 = 300.0;
/// Real seconds between the rounds that tell each player's faction and keep the figures.
const EVERY: f32 = 1.0;
const DAY: i64 = 86_400;
/// The pages of the main window: each one's id, as its press tells it.
const T_MAIN: &str = "tab-main";
const T_STATS: &str = "tab-stats";
const T_TOP: &str = "tab-top";
const T_MAP: &str = "tab-map";
/// Real seconds before the same player killed counts for the same faction again [design].
const REPEAT: f32 = 300.0;
/// What each thing is worth in a faction's strength ([`strength`]) [design].
const WORTH_MEMBER: u64 = 10;
const WORTH_POINT: u64 = 50;
const WORTH_CAPTURE: u64 = 20;
const WORTH_RIVAL: u64 = 3;
const WORTH_LONER: u64 = 1;
const CAPS: u32 = 0x0F;
/// A name's length, characters.
const NAME_MIN: usize = 3;

/// `[faction]` of server.toml.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// Caps a faction is founded for.
    pub price: u32,
    /// The most members a faction has.
    pub max_members: usize,
    /// The least rank that takes caps out of the treasury.
    pub withdraw_rank: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: true, price: 5000, max_members: 30, withdraw_rank: OFFICER }
    }
}

static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// The factions' settings in force (the defaults until server.toml sets them).
pub fn settings() -> Settings {
    SETTINGS.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Set the factions' settings (server.toml's `[faction]`, read at start).
pub fn set_settings(s: Settings) {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Some(s);
}

/// The keys `[faction]` takes, and what each is.
pub const KEYS: &[(&str, &str)] = &[
    ("enabled", "the players found factions of their own: on or off (on by default)"),
    ("price", "caps a faction is founded for (0 to 10000000; 5000 by default)"),
    ("max-members", "the most members in one faction (2 to 64; 30 by default)"),
    ("treasury-withdraw", "who takes caps out of a faction's treasury and items out of its vault, at a bank: leader, officer (the officers and the leader; the default) or member (anyone of it)"),
];

/// `[faction]`'s keys as settings: an unknown key or a bad value is an error naming it. A
/// key may be written with `_` for `-`.
pub fn settings_from(keys: &[(String, crate::server_config::Val)]) -> Result<Settings, String> {
    let mut s = Settings::default();
    for (key, val) in keys {
        let key = key.replace('_', "-");
        let one = || val.one(&key).map(str::trim);
        match key.as_str() {
            "enabled" => {
                s.enabled = match one()?.to_ascii_lowercase().as_str() {
                    "true" | "on" | "yes" | "1" => true,
                    "false" | "off" | "no" | "0" | "" => false,
                    _ => return Err("[faction] enabled is on or off".into()),
                }
            }
            "price" => s.price = one()?.parse().ok().filter(|p: &u32| *p <= 10_000_000).ok_or("[faction] price is a whole number of caps from 0 to 10000000")?,
            "max-members" => s.max_members = one()?.parse().ok().filter(|m: &usize| (2..=repl::WINDOW_LINES_MAX).contains(m)).ok_or_else(|| format!("[faction] max-members is a whole number from 2 to {}", repl::WINDOW_LINES_MAX))?,
            "treasury-withdraw" => {
                s.withdraw_rank = match one()?.to_ascii_lowercase().as_str() {
                    "leader" => LEADER,
                    "officer" | "officers" => OFFICER,
                    "member" | "members" => MEMBER,
                    _ => return Err("[faction] treasury-withdraw is leader, officer or member".into()),
                }
            }
            _ => return Err(format!("unknown key [faction] {key:?} (known: {})", KEYS.iter().map(|k| k.0).collect::<Vec<_>>().join(", "))),
        }
    }
    Ok(s)
}

/// The settings in words, for the server's log.
pub fn shown(s: &Settings) -> String {
    if s.enabled {
        format!("founded for {} caps, at most {} members, the treasury's caps taken out by {}", s.price, s.max_members, withdrawers(s.withdraw_rank))
    } else {
        "off".to_string()
    }
}

/// A rank in words.
pub fn rank_name(rank: u8) -> &'static str {
    match rank {
        LEADER => "Leader",
        OFFICER => "Officer",
        _ => "Member",
    }
}

/// Who takes caps out of a treasury when the least rank for it is `rank`, in words.
pub(in crate::online) fn withdrawers(rank: u8) -> &'static str {
    match rank {
        LEADER => "the leader",
        OFFICER => "the leader and the officers",
        _ => "any member",
    }
}

/// A faction's name as kept: its spaces single, [`NAME_MIN`] to
/// [`repl::FACTION_NAME_MAX`] characters, Latin letters, digits, spaces, `-`, `'` and `.`,
/// a letter or a digit first; or why not.
pub fn clean_name(typed: &str) -> Result<String, String> {
    let name = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = name.chars().count();
    if !(NAME_MIN..=repl::FACTION_NAME_MAX).contains(&n) {
        return Err(format!("A faction's name is {NAME_MIN} to {} characters long.", repl::FACTION_NAME_MAX));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '.')) {
        return Err("A faction's name is of Latin letters, digits and spaces (the game's font draws no other letters yet).".into());
    }
    if !name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        return Err("A faction's name starts with a letter or a digit.".into());
    }
    Ok(name)
}

/// A faction's member, as held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// The character's public id.
    pub character: u32,
    pub name: String,
    pub rank: u8,
    pub joined: i64,
}

/// Caps put into a treasury (`caps` over 0) or taken out of it (under 0): when (seconds
/// since 1970) and by whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub at: i64,
    pub who: String,
    pub caps: i64,
}

impl Entry {
    /// A line of the faction's log as an entry, when it is the treasury's.
    fn of(row: &nvf_store::PropertyLogRow) -> Option<Entry> {
        let (n, who) = row.detail.split_once(" caps, ")?;
        let n: i64 = n.parse().ok().filter(|n| *n > 0)?;
        let caps = match row.action.as_str() {
            "deposit" => n,
            "withdraw" => -n,
            _ => return None,
        };
        Some(Entry { at: row.at, who: who.to_string(), caps })
    }

    /// The entry as a line of the treasury's page at `wall`.
    fn line(&self, wall: i64) -> String {
        format!("{} - {} {} {} caps", ago(wall, self.at), self.who, if self.caps < 0 { "took out" } else { "put in" }, self.caps.abs())
    }
}

/// A faction, as held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: u32,
    pub name: String,
    pub founded: i64,
    /// NPCs and creatures killed: the operator's `faction info` alone shows them.
    pub kills: u64,
    pub deaths: u64,
    /// Players of no faction and of other factions killed, and points captured.
    pub loners: u64,
    pub rivals: u64,
    pub captures: u64,
    /// Its members, the leader first, then the officers, each rank by name.
    pub members: Vec<Member>,
    /// The caps in its treasury.
    pub treasury: i64,
    /// The treasury's last ins and outs, the newest first ([`LEDGER`] at most).
    pub ledger: VecDeque<Entry>,
}

impl Group {
    fn row(&self) -> FactionRow {
        FactionRow { id: self.id, name: self.name.clone(), founded: self.founded, kills: self.kills, deaths: self.deaths, loners: self.loners, rivals: self.rivals, captures: self.captures }
    }

    fn member_row(&self, m: &Member) -> FactionMemberRow {
        FactionMemberRow { character: m.character, faction: self.id, rank: m.rank, joined: m.joined, name: m.name.clone() }
    }

    fn sort(&mut self) {
        self.members.sort_by(|a, b| b.rank.cmp(&a.rank).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(a.character.cmp(&b.character)));
    }

    pub fn leader(&self) -> Option<&Member> {
        self.members.iter().find(|m| m.rank == LEADER)
    }

    fn member(&self, character: u32) -> Option<&Member> {
        self.members.iter().find(|m| m.character == character)
    }
}

/// An invitation a character holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub faction: u32,
    pub by: String,
    /// Real seconds of this run it waits until.
    pub until: f32,
}

/// What a change did, for those to tell: the store's rows to write and the faction it
/// was in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub faction: u32,
    pub name: String,
    pub store: Vec<FactionOp>,
}

/// The factions and their rules, apart from the server's frame (module notes). A refusal
/// is its words for the player.
#[derive(Default)]
pub struct Book {
    groups: BTreeMap<u32, Group>,
    /// Each member's faction.
    of: BTreeMap<u32, u32>,
    /// The invitations waiting, by the character invited.
    invites: BTreeMap<u32, Invite>,
    next: u32,
}

impl Book {
    /// The factions as the database kept them. A member of a faction that is not there,
    /// or a second leader, is left out with a line for the log.
    pub fn read(rows: Vec<FactionRow>, members: Vec<FactionMemberRow>) -> (Book, Vec<String>) {
        let mut book = Book::default();
        let mut notes = Vec::new();
        for r in rows {
            book.next = book.next.max(r.id);
            book.groups.insert(r.id, Group { id: r.id, name: r.name, founded: r.founded, kills: r.kills, deaths: r.deaths, loners: r.loners, rivals: r.rivals, captures: r.captures, members: Vec::new(), treasury: 0, ledger: VecDeque::new() });
        }
        for m in members {
            let Some(g) = book.groups.get_mut(&m.faction) else {
                notes.push(format!("character {} ({}) is kept as a member of faction {}, which is not there: left out", m.character, m.name, m.faction));
                continue;
            };
            let rank = if m.rank >= LEADER && g.leader().is_some() { OFFICER } else { m.rank.min(LEADER) };
            g.members.push(Member { character: m.character, name: m.name, rank, joined: m.joined });
            book.of.insert(m.character, m.faction);
        }
        for g in book.groups.values_mut() {
            g.sort();
            // A faction kept with no leader: its first member leads it.
            if g.leader().is_none() {
                if let Some(m) = g.members.first_mut() {
                    m.rank = LEADER;
                    notes.push(format!("{} was kept with no leader: {} leads it now", g.name, m.name));
                }
            }
        }
        (book, notes)
    }

    /// Faction `id`'s treasury as the database kept it: its caps, its last ins and outs
    /// (the newest first).
    pub fn kept_treasury(&mut self, id: u32, caps: i64, ledger: impl IntoIterator<Item = Entry>) {
        if let Some(g) = self.groups.get_mut(&id) {
            g.treasury = caps.clamp(0, TREASURY_MAX);
            g.ledger = ledger.into_iter().take(LEDGER).collect();
        }
    }

    /// Whether `character` may put `caps` into its faction's treasury.
    pub fn may_deposit(&self, character: u32, caps: u32) -> Result<(), String> {
        let (g, _) = self.of(character).ok_or("You are of no faction.")?;
        if g.treasury + i64::from(caps) > TREASURY_MAX {
            return Err(format!("The treasury holds {TREASURY_MAX} caps at most."));
        }
        Ok(())
    }

    /// `character` puts `caps` into its faction's treasury at `wall`.
    pub fn deposit(&mut self, character: u32, caps: u32, wall: i64) -> Result<Done, String> {
        self.may_deposit(character, caps)?;
        self.moved(character, i64::from(caps), wall)
    }

    /// `character` takes `caps` out of its faction's treasury at `wall`: one of rank
    /// `least` or over, and no more than it holds.
    pub fn withdraw(&mut self, character: u32, caps: u32, least: u8, wall: i64) -> Result<Done, String> {
        let (g, rank) = self.of(character).ok_or("You are of no faction.")?;
        if rank < least {
            return Err(format!("Only {} take{} caps out of the treasury.", withdrawers(least), if least == LEADER { "s" } else { "" }));
        }
        if i64::from(caps) > g.treasury {
            return Err(format!("The treasury holds {} caps, not {caps}.", g.treasury));
        }
        self.moved(character, -i64::from(caps), wall)
    }

    /// The treasury of `character`'s faction changed by `change` caps at `wall`.
    fn moved(&mut self, character: u32, change: i64, wall: i64) -> Result<Done, String> {
        let (id, who) = self.of(character).map(|(g, _)| (g.id, g.member(character).map_or_else(String::new, |m| m.name.clone()))).ok_or("You are of no faction.")?;
        self.change(id, character, who, change, wall)
    }

    /// Whether `change` caps may go into the treasury of the faction named `name`, or out of
    /// it (below 0): its number, or why not.
    fn may_change(&self, name: &str, change: i64) -> Result<u32, String> {
        let g = self.named(name).ok_or_else(|| format!("no faction {name:?}"))?;
        match g.treasury + change {
            n if n < 0 => Err(format!("the treasury of {} holds {} caps, not {}", g.name, g.treasury, -change)),
            n if n > TREASURY_MAX => Err(format!("a treasury holds {TREASURY_MAX} caps at most")),
            _ => Ok(g.id),
        }
    }

    /// Faction `id`'s treasury changed by `change` caps at `wall`, by `who` (`character`: its
    /// number, 0 when no player did it).
    fn change(&mut self, id: u32, character: u32, who: String, change: i64, wall: i64) -> Result<Done, String> {
        let g = self.groups.get_mut(&id).ok_or("No such faction.")?;
        g.treasury += change;
        g.ledger.push_front(Entry { at: wall, who: who.clone(), caps: change });
        g.ledger.truncate(LEDGER);
        let action = if change < 0 { "withdraw" } else { "deposit" };
        let store = vec![FactionOp::Treasury { faction: g.id, caps: g.treasury }, FactionOp::Log { faction: g.id, character, action: action.into(), detail: format!("{} caps, {who}", change.abs()) }];
        Ok(Done { faction: g.id, name: g.name.clone(), store })
    }

    /// The newest withdrawal of `caps` from faction `id` undone (its caps could not be
    /// given, and nothing of it was written).
    pub fn put_back(&mut self, id: u32, caps: u32) {
        if let Some(g) = self.groups.get_mut(&id) {
            g.treasury += i64::from(caps);
            g.ledger.pop_front();
        }
    }

    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.groups.values()
    }

    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups.get(&id)
    }

    pub fn named(&self, name: &str) -> Option<&Group> {
        self.groups.values().find(|g| g.name.eq_ignore_ascii_case(name.trim()))
    }

    /// The faction `character` is of, and its rank there.
    pub fn of(&self, character: u32) -> Option<(&Group, u8)> {
        let g = self.groups.get(self.of.get(&character)?)?;
        Some((g, g.member(character)?.rank))
    }

    /// The invitation `character` holds at `now`.
    pub fn invited(&self, character: u32, now: f32) -> Option<(&Invite, &Group)> {
        let i = self.invites.get(&character).filter(|i| i.until >= now)?;
        Some((i, self.groups.get(&i.faction)?))
    }

    /// The invitations run out at `now`, dropped.
    pub fn expire(&mut self, now: f32) {
        let groups = &self.groups;
        self.invites.retain(|_, i| i.until >= now && groups.contains_key(&i.faction));
    }

    /// Whether `character` may found a faction named `typed`: the name as kept.
    pub fn may_found(&self, character: u32, typed: &str) -> Result<String, String> {
        if let Some((g, _)) = self.of(character) {
            return Err(format!("You are of {} already.", g.name));
        }
        let name = clean_name(typed)?;
        if self.named(&name).is_some() {
            return Err(format!("There is a faction named {name} already."));
        }
        Ok(name)
    }

    /// `character` (named `who`) founds the faction `typed` at `wall` and leads it.
    pub fn found(&mut self, character: u32, who: &str, typed: &str, wall: i64) -> Result<Done, String> {
        let name = self.may_found(character, typed)?;
        self.next += 1;
        let id = self.next;
        let g = Group { id, name: name.clone(), founded: wall, kills: 0, deaths: 0, loners: 0, rivals: 0, captures: 0, members: vec![Member { character, name: who.to_string(), rank: LEADER, joined: wall }], treasury: 0, ledger: VecDeque::new() };
        let store = vec![FactionOp::Put(g.row()), FactionOp::Member(g.member_row(&g.members[0]))];
        self.groups.insert(id, g);
        self.of.insert(character, id);
        self.invites.remove(&character);
        Ok(Done { faction: id, name, store })
    }

    /// `by` invites `to` (named `to_name`) at `now`.
    pub fn invite(&mut self, by: u32, to: u32, to_name: &str, now: f32, max: usize) -> Result<Done, String> {
        let (g, rank) = self.of(by).ok_or("You are of no faction.")?;
        if rank < OFFICER {
            return Err("Only the leader and the officers invite.".into());
        }
        if let Some((theirs, _)) = self.of(to) {
            return Err(if theirs.id == g.id { format!("{to_name} is of your faction already.") } else { format!("{to_name} is of another faction ({}).", theirs.name) });
        }
        if g.members.len() >= max {
            return Err(format!("The faction is full ({max} members)."));
        }
        let done = Done { faction: g.id, name: g.name.clone(), store: Vec::new() };
        let by_name = g.member(by).map_or_else(String::new, |m| m.name.clone());
        self.invites.insert(to, Invite { faction: done.faction, by: by_name, until: now + INVITE_SECONDS });
        Ok(done)
    }

    /// `character` (named `who`) answers the invitation it holds.
    pub fn answer(&mut self, character: u32, who: &str, yes: bool, now: f32, wall: i64, max: usize) -> Result<Done, String> {
        let Some(inv) = self.invites.remove(&character).filter(|i| i.until >= now) else {
            return Err("You hold no invitation (it may have run out).".into());
        };
        if let Some((g, _)) = self.of(character) {
            return Err(format!("You are of {} already.", g.name));
        }
        let g = self.groups.get_mut(&inv.faction).ok_or("That faction is no more.")?;
        if !yes {
            return Ok(Done { faction: g.id, name: g.name.clone(), store: Vec::new() });
        }
        if g.members.len() >= max {
            return Err(format!("{} is full ({max} members).", g.name));
        }
        let m = Member { character, name: who.to_string(), rank: MEMBER, joined: wall };
        let store = vec![FactionOp::Member(g.member_row(&m)), FactionOp::Log { faction: g.id, character, action: "join".into(), detail: format!("invited by {}", inv.by) }];
        g.members.push(m);
        g.sort();
        self.of.insert(character, g.id);
        Ok(Done { faction: g.id, name: g.name.clone(), store })
    }

    fn take_out(&mut self, id: u32, character: u32, action: &str, detail: String, by: u32) -> Done {
        let mut done = Done { faction: id, name: String::new(), store: vec![FactionOp::Out { character }, FactionOp::Log { faction: id, character: by, action: action.into(), detail }] };
        if let Some(g) = self.groups.get_mut(&id) {
            g.members.retain(|m| m.character != character);
            done.name = g.name.clone();
        }
        self.of.remove(&character);
        done
    }

    /// `character` leaves its faction (not its leader).
    pub fn leave(&mut self, character: u32) -> Result<Done, String> {
        let (g, rank) = self.of(character).ok_or("You are of no faction.")?;
        if rank == LEADER {
            return Err(if g.members.len() > 1 { "The leader hands the faction over first, or disbands it.".into() } else { "You are its last member: disband the faction.".to_string() });
        }
        let (id, who) = (g.id, g.member(character).map_or_else(String::new, |m| m.name.clone()));
        Ok(self.take_out(id, character, "leave", who, character))
    }

    /// The member `target` of `by`'s faction, with both ranks, when they are not the same
    /// character.
    fn pair(&self, by: u32, target: u32) -> Result<(u32, u8, Member), String> {
        let (g, rank) = self.of(by).ok_or("You are of no faction.")?;
        if by == target {
            return Err("Pick another member, not yourself.".into());
        }
        let m = g.member(target).ok_or("Pick a member of your faction first.")?;
        Ok((g.id, rank, m.clone()))
    }

    /// `by` sends `target` out of its faction: the leader anyone, an officer a member.
    pub fn kick(&mut self, by: u32, target: u32) -> Result<(Done, Member), String> {
        let (id, rank, m) = self.pair(by, target)?;
        if rank <= m.rank {
            return Err(if rank < OFFICER { "Only the leader and the officers send members out.".into() } else { format!("An officer does not send out {} {}.", if m.rank == LEADER { "the leader" } else { "another officer" }, m.name) });
        }
        Ok((self.take_out(id, target, "kick", m.name.clone(), by), m))
    }

    /// The leader `by` makes the member `target` an officer (`up`) or an officer a member.
    pub fn set_rank(&mut self, by: u32, target: u32, up: bool) -> Result<(Done, Member), String> {
        let (id, rank, m) = self.pair(by, target)?;
        if rank != LEADER {
            return Err("Only the leader changes ranks.".into());
        }
        let to = match (up, m.rank) {
            (true, MEMBER) => OFFICER,
            (false, OFFICER) => MEMBER,
            (true, _) => return Err(format!("{} is an officer already (to make it the leader, hand the faction over).", m.name)),
            (false, _) => return Err(format!("{} is a member already.", m.name)),
        };
        let g = self.groups.get_mut(&id).ok_or("That faction is no more.")?;
        let mut now = m;
        now.rank = to;
        if let Some(held) = g.members.iter_mut().find(|x| x.character == target) {
            held.rank = to;
        }
        g.sort();
        let store = vec![FactionOp::Member(g.member_row(&now)), FactionOp::Log { faction: id, character: by, action: "rank".into(), detail: format!("{} is {}", now.name, rank_name(to)) }];
        Ok((Done { faction: id, name: g.name.clone(), store }, now))
    }

    /// The leader `by` hands its faction over to `target`, and is an officer of it.
    pub fn hand_over(&mut self, by: u32, target: u32) -> Result<(Done, Member), String> {
        let (id, rank, m) = self.pair(by, target)?;
        if rank != LEADER {
            return Err("Only the leader hands the faction over.".into());
        }
        let g = self.groups.get_mut(&id).ok_or("That faction is no more.")?;
        for x in &mut g.members {
            if x.character == target {
                x.rank = LEADER;
            } else if x.character == by {
                x.rank = OFFICER;
            }
        }
        let mut store: Vec<FactionOp> = g.members.iter().filter(|x| x.character == target || x.character == by).map(|x| FactionOp::Member(g.member_row(x))).collect();
        store.push(FactionOp::Log { faction: id, character: by, action: "leader".into(), detail: m.name.clone() });
        g.sort();
        Ok((Done { faction: id, name: g.name.clone(), store }, m))
    }

    /// The leader `by` disbands its faction: who was of it.
    pub fn disband(&mut self, by: u32) -> Result<(Done, Vec<Member>), String> {
        let (g, rank) = self.of(by).ok_or("You are of no faction.")?;
        if rank != LEADER {
            return Err("Only the leader disbands the faction.".into());
        }
        let id = g.id;
        self.drop_group(id, by).ok_or_else(|| "That faction is no more.".to_string())
    }

    /// Faction `id` is no more (`by`: the leader, 0 the operator): who was of it.
    pub fn drop_group(&mut self, id: u32, by: u32) -> Option<(Done, Vec<Member>)> {
        let g = self.groups.remove(&id)?;
        for m in &g.members {
            self.of.remove(&m.character);
        }
        self.invites.retain(|_, i| i.faction != id);
        let store = vec![FactionOp::Drop { id }, FactionOp::Log { faction: id, character: by, action: "disband".into(), detail: format!("{}, {} members, {} caps in its treasury", g.name, g.members.len(), g.treasury) }];
        Some((Done { faction: id, name: g.name, store }, g.members))
    }

    /// `character` is seen in the world as `name`: its member's row to write when the
    /// name kept beside it was another.
    pub fn seen(&mut self, character: u32, name: &str) -> Option<FactionOp> {
        let g = self.groups.get_mut(self.of.get(&character)?)?;
        let m = g.members.iter_mut().find(|m| m.character == character).filter(|m| m.name != name)?;
        m.name = name.to_string();
        let row = FactionMemberRow { character, faction: g.id, rank: m.rank, joined: m.joined, name: m.name.clone() };
        g.sort();
        Some(FactionOp::Member(row))
    }

    /// A kill (`death`: a death) of `character`'s counted for its faction: the faction.
    pub fn count(&mut self, character: u32, death: bool) -> Option<u32> {
        let g = self.groups.get_mut(self.of.get(&character)?)?;
        if death {
            g.deaths += 1;
        } else {
            g.kills += 1;
        }
        Some(g.id)
    }

    /// `killer` killed the player `victim`: counted for the killer's faction as a player of
    /// no faction or of another one; not one of its own. The faction.
    pub fn count_player(&mut self, killer: u32, victim: u32) -> Option<u32> {
        let theirs = self.of.get(&victim).copied();
        let g = self.groups.get_mut(self.of.get(&killer)?)?;
        match theirs {
            Some(t) if t == g.id => return None,
            Some(_) => g.rivals += 1,
            None => g.loners += 1,
        }
        Some(g.id)
    }

    /// Faction `id` captured a point.
    pub fn count_capture(&mut self, id: u32) {
        if let Some(g) = self.groups.get_mut(&id) {
            g.captures += 1;
        }
    }
}

/// A faction's strength in one number (module notes): its members, the points it holds now
/// (`held`), those it ever captured, the players it killed, those of other factions above
/// the others.
pub fn strength(g: &Group, held: usize) -> u64 {
    g.members.len() as u64 * WORTH_MEMBER + held as u64 * WORTH_POINT + g.captures * WORTH_CAPTURE + g.rivals * WORTH_RIVAL + g.loners * WORTH_LONER
}

/// A capture point as the window shows it (told by `captures` each round).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::online) struct PointSeen {
    /// Its short name in the points' file.
    pub id: String,
    pub title: String,
    /// Its worldspace and place there.
    pub map: Option<(u32, [i32; 2])>,
    /// The faction that holds it, and since when.
    pub owner: Option<(u32, i64)>,
    /// Real minutes to its next loot, and the rounds of it waiting in its chest.
    pub loot: Option<(i64, u32)>,
    /// The faction capturing it now, and the real minutes left.
    pub run: Option<(u32, i64)>,
}

/// How many of `points` faction `id` holds.
fn held_by(points: &[PointSeen], id: u32) -> usize {
    points.iter().filter(|p| p.owner.is_some_and(|o| o.0 == id)).count()
}

/// What a window's Yes does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pending {
    Found(String),
    Leave,
    Disband,
    Kick(u32),
    HandOver(u32),
}

/// A button of a factions' window pressed: the window, the button, the list's line
/// picked, the words typed.
struct Press {
    window: String,
    button: String,
    selected: Option<u32>,
    input: Option<String>,
}

/// The window a player has up: which, and the character of each line of its list.
#[derive(Clone, Debug, Default)]
struct View {
    rows: Vec<u32>,
    pending: Option<Pending>,
}

/// What the database kept of the factions, read at the server's start (`characters`),
/// taken by the factions' first frame.
#[derive(Default)]
pub(in crate::online) struct Rows {
    factions: Vec<FactionRow>,
    members: Vec<FactionMemberRow>,
    /// Each faction's treasury: its caps, its last ins and outs.
    treasuries: Vec<(u32, i64, Vec<Entry>)>,
    /// The capture points held (`captures`).
    points: Vec<nvf_store::PointRow>,
}

impl Rows {
    pub(in crate::online) fn read(s: &nvf_store::Store) -> Result<Rows, nvf_store::Error> {
        let factions = s.factions()?;
        let caps: BTreeMap<u32, i64> = s.faction_treasuries()?.into_iter().collect();
        let mut treasuries = Vec::new();
        for f in &factions {
            let ledger = s.faction_ledger(f.id, LEDGER)?.iter().filter_map(Entry::of).collect();
            treasuries.push((f.id, caps.get(&f.id).copied().unwrap_or(0), ledger));
        }
        Ok(Rows { factions, members: s.faction_members()?, treasuries, points: s.capture_points()? })
    }

    pub(in crate::online) fn len(&self) -> usize {
        self.factions.len()
    }
}

/// The account of faction `id`'s vault at a bank (module notes): its number with the top
/// bit set, which no character's public id reaches.
pub(in crate::online) const fn vault_account(id: u32) -> u32 {
    VAULT_ACCOUNT | id
}

/// The top bit of a faction's vault's account ([`vault_account`]).
pub(in crate::online) const VAULT_ACCOUNT: u32 = 0x8000_0000;

/// The banks at which faction `id`'s vault holds anything, by their names.
fn vault_banks(banks: &super::bank::Banks, id: u32) -> Vec<String> {
    banks.vaults_of(vault_account(id)).into_iter().map(|(b, _)| b).collect()
}

/// What a bank shows of a character's faction (module notes; `online::terminals`,
/// `stash`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::online) struct Mine {
    pub id: u32,
    pub name: String,
    pub rank: u8,
    pub treasury: i64,
    /// Its rank takes caps out of the treasury and items out of the vault.
    pub may_take: bool,
    /// The treasury's last ins and outs, newest first, as lines at `wall`.
    pub ledger: Vec<String>,
}

/// The factions' state (each frame on a server).
#[derive(Resource, Default)]
pub struct Factions {
    book: Option<Book>,
    last: f32,
    /// `/faction <words>` heard in the chat, by sender.
    pub(in crate::online) lines: Vec<(SessionId, String)>,
    /// What players said on the faction's channel (`chat`), by sender.
    pub(in crate::online) said: Vec<(SessionId, String)>,
    /// Words for a faction's members in the world but one (a public id), told by the next
    /// frame: (faction, but, words).
    tells: Vec<(u32, u32, String)>,
    views: BTreeMap<SessionId, View>,
    /// The faction of each player each player was told (by public id).
    told: BTreeMap<SessionId, BTreeMap<u32, String>>,
    /// The factions whose figures changed since they were last written.
    dirty: BTreeSet<u32>,
    /// The capture points as the window shows them (`captures` puts them here).
    pub(in crate::online) points: Vec<PointSeen>,
    /// The points held as the database kept them, until `captures` takes them.
    kept_points: Vec<nvf_store::PointRow>,
    /// Until when a player killed does not count again: by the faction and the victim.
    counted: BTreeMap<(u32, u32), f32>,
}

impl Factions {
    /// Whether the factions are on and read (`captures` waits for them).
    pub(in crate::online) fn ready(&self) -> bool {
        self.book.is_some() && settings().enabled
    }

    /// The capture points held as the database kept them, once.
    pub(in crate::online) fn kept_points(&mut self) -> Vec<nvf_store::PointRow> {
        std::mem::take(&mut self.kept_points)
    }

    /// The faction `character` is of: its number and name.
    pub(in crate::online) fn member_of(&self, character: u32) -> Option<(u32, &str)> {
        self.book.as_ref()?.of(character).map(|(g, _)| (g.id, g.name.as_str()))
    }

    pub(in crate::online) fn name_by_id(&self, id: u32) -> Option<&str> {
        Some(&self.book.as_ref()?.group(id)?.name)
    }

    pub(in crate::online) fn id_named(&self, name: &str) -> Option<u32> {
        Some(self.book.as_ref()?.named(name)?.id)
    }

    /// Faction `id` captured a point (`captures`).
    pub(in crate::online) fn captured(&mut self, id: u32) {
        if let Some(b) = self.book.as_mut() {
            b.count_capture(id);
            self.dirty.insert(id);
        }
    }

    /// A stream started again (`server::retell`): each tag `s` was told counts as unlike
    /// any now (no faction's name has this character), so all are told again, none too.
    pub(super) fn tell_again(&mut self, s: SessionId) {
        for name in self.told.get_mut(&s).into_iter().flat_map(|t| t.values_mut()) {
            *name = "\u{0}".into();
        }
    }

    /// The factions as the scripts read them (`nvf.factions`).
    pub(in crate::online) fn seen_by_scripts(&self) -> Vec<nvf_lua::FactionView> {
        let of = |g: &Group| nvf_lua::FactionView {
            name: g.name.clone(),
            founded: g.founded,
            members: g.members.iter().map(|m| nvf_lua::FactionMember { id: m.character, name: m.name.clone(), rank: rank_name(m.rank).to_string() }).collect(),
            treasury: g.treasury,
            points: self.points.iter().filter(|p| p.owner.is_some_and(|o| o.0 == g.id)).map(|p| p.id.clone()).collect(),
            captures: g.captures,
            rivals: g.rivals,
            loners: g.loners,
            strength: strength(g, held_by(&self.points, g.id)),
        };
        self.book.iter().flat_map(Book::groups).map(of).collect()
    }

    /// Whether a script may move `change` caps into (below 0: out of) the treasury of the
    /// faction named `name`: its number.
    pub(in crate::online) fn may_change(&self, name: &str, change: i64) -> Result<u32, String> {
        self.book.as_ref().filter(|_| settings().enabled).ok_or("no factions on this server")?.may_change(name, change)
    }

    /// A script (`package`) moved them ([`Factions::may_change`] said so): the rows to write.
    pub(in crate::online) fn changed(&mut self, id: u32, change: i64, package: &str) -> Vec<FactionOp> {
        let done = self.book.as_mut().map(|b| b.change(id, 0, package.to_string(), change, now_secs()));
        done.and_then(Result::ok).map(|d| d.store).unwrap_or_default()
    }

    /// Words for the members of the faction named `name` who are here, by the next frame.
    pub(in crate::online) fn tell_all(&mut self, name: &str, text: &str) -> Result<(), String> {
        let id = self.id_named(name).ok_or_else(|| format!("no faction {name:?}"))?;
        self.tells.push((id, 0, text.to_string()));
        Ok(())
    }

    /// The name of `character`'s faction, if it is of one (the scripts' `p.faction`).
    pub(in crate::online) fn name_of(&self, character: u32) -> Option<&str> {
        Some(&self.book.as_ref()?.of(character)?.0.name)
    }

    /// `character`'s faction as a bank shows it (module notes), if it is of one.
    pub(in crate::online) fn mine(&self, character: u32) -> Option<Mine> {
        let (g, rank) = self.book.as_ref()?.of(character)?;
        let wall = now_secs();
        Some(Mine { id: g.id, name: g.name.clone(), rank, treasury: g.treasury, may_take: rank >= settings().withdraw_rank, ledger: g.ledger.iter().map(|e| e.line(wall)).collect() })
    }

    /// Player `s` (`who`) at a bank puts `caps` it carries into its faction's treasury
    /// (`put`), or takes them out of it (module notes): each one operation on its caps
    /// (`ops`), the treasury's figure and its log line written at once. Its words for the
    /// player, or why not.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::online) fn bank_move(&mut self, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, world: &mut fnv_sim::World<'_>, actors: BTreeMap<SessionId, Option<fnv_sim::FormId>>, s: SessionId, who: &str, caps: u32, put: bool) -> Result<String, String> {
        let set = settings();
        if !set.enabled {
            return Err("Factions are off on this server.".into());
        }
        let book = self.book.as_mut().ok_or("The factions are not read yet.")?;
        let public = chars.characters.public_of(s).ok_or("No character here.")?;
        let n = i32::try_from(caps).ok().filter(|n| *n > 0).ok_or("Not an amount.")?;
        let wall = now_secs();
        let store = |chars: &crate::online::ServerCharacters, ops: Vec<FactionOp>| {
            if let Some(st) = chars.characters.store() {
                for op in ops {
                    st.faction(op);
                }
            }
        };
        if put {
            book.may_deposit(public, caps)?;
            if !matches!(super::ops::take_player(&mut persist.ops, &mut chars.characters, actors.clone(), world, s, "faction-deposit", &[(CAPS, n)]), Outcome::Done(_)) {
                return Err(format!("You carry fewer than {caps} caps."));
            }
            chars.characters.recount(s, CAPS);
            match book.deposit(public, caps, wall) {
                Ok(done) => {
                    store(chars, done.store);
                    let total = book.group(done.faction).map_or(0, |g| g.treasury);
                    info!("factions: {}: {who} put {caps} caps into the treasury at a bank ({total} in it now)", done.name);
                    self.tells.push((done.faction, public, format!("{}: {who} put {caps} caps into the treasury", done.name)));
                    Ok(format!("You put {caps} caps into the treasury."))
                }
                Err(why) => {
                    let back = matches!(super::ops::give_player(&mut persist.ops, &mut chars.characters, actors, world, (s, false), "faction-deposit-back", &[(CAPS, n)]), Outcome::Done(_));
                    chars.characters.recount(s, CAPS);
                    warn!("factions: {who}'s {caps} caps were taken and not put into a treasury ({why}): given back: {back}");
                    Err(why)
                }
            }
        } else {
            let done = book.withdraw(public, caps, set.withdraw_rank, wall)?;
            if !matches!(super::ops::give_player(&mut persist.ops, &mut chars.characters, actors, world, (s, false), "faction-withdraw", &[(CAPS, n)]), Outcome::Done(_)) {
                book.put_back(done.faction, caps);
                warn!("factions: {}: {caps} caps could not be given to {who}: they stay in the treasury", done.name);
                return Err("The caps could not be given to you: they stay in the treasury.".into());
            }
            chars.characters.recount(s, CAPS);
            store(chars, done.store);
            if let Some(st) = chars.characters.store() {
                st.audit("faction-withdraw", who, &format!("{caps} caps of {}", done.name));
            }
            let total = book.group(done.faction).map_or(0, |g| g.treasury);
            info!("factions: {}: {who} took {caps} caps out of the treasury at a bank ({total} in it now)", done.name);
            self.tells.push((done.faction, public, format!("{}: {who} took {caps} caps out of the treasury", done.name)));
            Ok(format!("You took {caps} caps out of the treasury."))
        }
    }
}

/// The operator's `faction ...` lines, taken by the next frame.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Each faction in words, for `factions`.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// What the players did since the last frame, for the figures.
static COUNTS: Mutex<Vec<Count>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, Debug)]
enum Count {
    /// A player killed an NPC or a creature.
    Kill(SessionId),
    /// A player died, by another player's hand if any.
    Death(SessionId, Option<SessionId>),
}

/// The operator's usage.
pub(in crate::online) const USAGE: &str = "factions | faction info <name> | faction disband <name>";

/// The operator's `faction <words>`: run by the next frame, answered then.
pub(in crate::online) fn ask(words: &str) -> Result<(), String> {
    ASKED.lock().map_err(|_| "busy")?.push(words.to_string());
    Ok(())
}

/// `factions` (admin).
pub(in crate::online) fn shown_list() -> Vec<String> {
    let s = SHOWN.lock().map(|s| s.clone()).unwrap_or_default();
    if s.is_empty() {
        return vec!["no factions".into()];
    }
    s
}

/// Player `s` killed an NPC or a creature (`online`'s kill credit).
pub(in crate::online) fn killed(s: SessionId) {
    if let Ok(mut c) = COUNTS.lock() {
        c.push(Count::Kill(s));
    }
}

/// Player `s` died (`life`), killed by player `by` if it was one.
pub(in crate::online) fn died(s: SessionId, by: Option<SessionId>) {
    if let Ok(mut c) = COUNTS.lock() {
        c.push(Count::Death(s, by));
    }
}

pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// How long ago `then` was at `wall`, in words.
fn ago(wall: i64, then: i64) -> String {
    match (wall - then).max(0) / DAY {
        0 => "today".to_string(),
        1 => "1 day ago".to_string(),
        d => format!("{d} days ago"),
    }
}

/// A faction in a line, for the operator and the list of one of no faction.
fn line_of(g: &Group) -> String {
    format!("{} - {} member{} - leader {}", g.name, g.members.len(), if g.members.len() == 1 { "" } else { "s" }, g.leader().map_or("none", |m| m.name.as_str()))
}

/// The window of one of no faction: what founding costs, the name to type, the
/// invitation it holds, the factions there are.
fn window_outside(book: &Book, set: &Settings, held: i64, invite: Option<(&Invite, &Group)>, status: &str) -> repl::WindowView {
    let mut text = String::new();
    if !status.is_empty() {
        text += &format!("{status}\n\n");
    }
    text += "You are of no faction.\n";
    text += &format!("Founding one costs {} caps; you carry {held}.\n", set.price);
    text += &format!("Type its name below ({NAME_MIN} to {} Latin letters, digits and spaces) and press Found.\n", repl::FACTION_NAME_MAX);
    let mut buttons = vec![("found".to_string(), format!("Found ({} caps)", set.price))];
    if let Some((i, g)) = invite {
        text += &format!("\n{} invites you to {} ({}).\n", i.by, g.name, if g.members.len() == 1 { "1 member".to_string() } else { format!("{} members", g.members.len()) });
        buttons.push(("join".into(), format!("Join {}", g.name)));
        buttons.push(("decline".into(), "Decline".into()));
    }
    let list: Vec<String> = book.groups().take(repl::WINDOW_LINES_MAX).map(line_of).collect();
    text += if list.is_empty() { "\nNo faction is founded on this server yet." } else { "\nThe factions of this server:" };
    buttons.push(("close".into(), "Close".into()));
    repl::WindowView { id: W_MAIN.into(), title: "Factions".into(), text, list, buttons, input: Some("Name of the new faction".into()), ..Default::default() }
}

/// The window of a faction's member of `rank`: the figures, the members (their
/// characters, a line each, as the second value) and its rank's buttons.
fn window_inside(g: &Group, rank: u8, set: &Settings, here: &BTreeSet<u32>, held: usize, wall: i64, status: &str) -> (repl::WindowView, Vec<u32>) {
    let mut text = String::new();
    if !status.is_empty() {
        text += &format!("{status}\n\n");
    }
    let present = g.members.iter().filter(|m| here.contains(&m.character)).count();
    text += &format!("Leader: {}\n", g.leader().map_or("none", |m| m.name.as_str()));
    text += &format!("Members: {} of {} ({present} in the world now)\n", g.members.len(), set.max_members);
    text += &format!("Founded: {}\n", ago(wall, g.founded));
    text += &format!("Strength: {}\n", strength(g, held));
    text += &format!("Treasury: {} caps (kept at a bank)\n", g.treasury);
    text += &format!("Your rank: {}\n", rank_name(rank));
    if rank >= OFFICER {
        text += "\nPick a member, then press a button.";
    }
    let shown = &g.members[..g.members.len().min(repl::WINDOW_LINES_MAX)];
    let list = shown.iter().map(|m| format!("{} - {}{}", m.name, rank_name(m.rank), if here.contains(&m.character) { " - here" } else { "" })).collect();
    let b = |id: &str, label: &str| (id.to_string(), label.to_string());
    let mut buttons = Vec::new();
    if rank >= OFFICER {
        buttons.push(b("invite", "Invite"));
    }
    if rank == LEADER {
        buttons.extend([b("promote", "Promote"), b("demote", "Demote")]);
    }
    if rank >= OFFICER {
        buttons.push(b("kick", "Remove"));
    }
    if rank == LEADER {
        buttons.extend([b("leader", "Hand over"), b("disband", "Disband")]);
    } else {
        buttons.push(b("leave", "Leave"));
    }
    buttons.push(b("close", "Close"));
    (repl::WindowView { id: W_MAIN.into(), title: format!("Faction: {}", g.name), text, list, buttons, ..Default::default() }, shown.iter().map(|m| m.character).collect())
}

fn close_button() -> Vec<(String, String)> {
    vec![("close".into(), "Close".into())]
}

/// The page of a faction's figures against other players (module notes).
fn window_stats(g: &Group, held: usize) -> repl::WindowView {
    let text = format!(
        "Strength: {}\n\nLoners killed: {}\nRivals killed: {}\nDeaths: {}\nCaptures: {}\nPoints held: {held}\n\nLoners are players of no faction, rivals are players of other factions. NPCs and creatures do not count, nor does the same player killed again within {} minutes.\n\nStrength is {WORTH_MEMBER} for each member, {WORTH_POINT} for each point held, {WORTH_CAPTURE} for each capture, {WORTH_RIVAL} for each rival and {WORTH_LONER} for each loner killed.",
        strength(g, held),
        g.loners,
        g.rivals,
        g.deaths,
        g.captures,
        (REPEAT / 60.0) as u32
    );
    repl::WindowView { id: W_MAIN.into(), title: format!("Faction: {}", g.name), text, buttons: close_button(), ..Default::default() }
}

/// The page of every faction by strength, the strongest first.
fn window_top(book: &Book, points: &[PointSeen]) -> repl::WindowView {
    let mut all: Vec<(u64, usize, &Group)> = book
        .groups()
        .map(|g| {
            let held = held_by(points, g.id);
            (strength(g, held), held, g)
        })
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.cmp(&b.2.name)));
    let s = |n: usize| if n == 1 { "" } else { "s" };
    let list: Vec<String> = all.iter().take(repl::WINDOW_LINES_MAX).enumerate().map(|(i, (power, held, g))| format!("{}. {} - {} member{} - {held} point{} - strength {power}", i + 1, g.name, g.members.len(), s(g.members.len()), s(*held))).collect();
    let text = if list.is_empty() { "No faction is founded on this server yet." } else { "The factions of this server by strength:" };
    repl::WindowView { id: W_MAIN.into(), title: "Factions: rating".into(), text: text.into(), list, buttons: close_button(), ..Default::default() }
}

/// The page of the World Map with the capture points on it, for one of faction `mine`
/// (none: of no faction).
fn window_map(book: &Book, points: &[PointSeen], mine: Option<u32>, wall: i64) -> repl::WindowView {
    let name = |id: u32| book.group(id).map_or("?", |g| g.name.as_str());
    let notes = |p: &PointSeen| {
        let mut n = vec![p.owner.map_or_else(|| "Nobody's".to_string(), |(id, _)| format!("Held by {}", name(id)))];
        if let Some((_, since)) = p.owner {
            n.push(format!("since {}", ago(wall, since)));
        }
        if let Some((id, left)) = p.run {
            n.push(format!("{} captures it: {left} min left", name(id)));
        }
        // When its loot comes is its holder's to know.
        if let Some((minutes, waiting)) = p.loot.filter(|_| mine.is_some() && p.owner.map(|o| o.0) == mine) {
            n.push(if waiting > 0 { "Loot waits in its chest".to_string() } else { format!("Loot in {minutes} min") });
        }
        n
    };
    // The worldspace of the first point with a place: the wasteland's.
    let world = points.iter().find_map(|p| p.map).map(|m| m.0);
    let (on, off): (Vec<&PointSeen>, Vec<&PointSeen>) = points.iter().partition(|p| p.map.is_some_and(|m| Some(m.0) == world));
    let mark = |p: &PointSeen| repl::WindowMark {
        name: p.title.clone(),
        notes: notes(p),
        at: p.map.map_or([0; 2], |m| m.1),
        tone: match p.owner {
            None => repl::MarkTone::Free,
            Some((id, _)) if Some(id) == mine => repl::MarkTone::Own,
            Some(_) => repl::MarkTone::Other,
        },
    };
    let map = world.map(|world| repl::WindowMap { world, marks: on.into_iter().map(mark).collect() });
    let text = if points.is_empty() { "There are no points to capture on this server." } else { "" };
    let list = off.into_iter().map(|p| format!("{} - {}", p.title, notes(p).join(", "))).collect();
    repl::WindowView { id: W_MAIN.into(), title: "Factions: map".into(), text: text.into(), list, buttons: close_button(), map, ..Default::default() }
}

/// `view` with the main window's pages over it, `tab` the one shown; one of no faction
/// (`inside` false) has no figures of its own.
fn paged(mut view: repl::WindowView, tab: &str, inside: bool) -> repl::WindowView {
    let pages = [(T_MAIN, if inside { "Faction" } else { "Factions" }), (T_STATS, "Statistics"), (T_TOP, "Rating"), (T_MAP, "Map")];
    view.tabs = pages.into_iter().filter(|(id, _)| inside || *id != T_STATS).map(|(id, label)| (id.to_string(), label.to_string())).collect();
    view.tab = view.tabs.iter().position(|(id, _)| id == tab).unwrap_or(0) as u8;
    view
}

/// The window that asks once more.
fn window_confirm(question: &str) -> repl::WindowView {
    repl::WindowView { id: W_CONFIRM.into(), title: "Factions".into(), text: question.to_string(), list: Vec::new(), buttons: vec![("yes".into(), "Yes".into()), ("no".into(), "No".into())], ..Default::default() }
}

/// A player in the world, as a frame sees it.
#[derive(Clone, Debug)]
struct Seen {
    s: SessionId,
    public: u32,
    name: String,
}

/// The player among `players` named `name`: the whole name first, else the one whose
/// name starts so.
fn named<'p>(name: &str, players: &'p [Seen]) -> Option<&'p Seen> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(p) = players.iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
        return Some(p);
    }
    let lower = name.to_lowercase();
    let mut starts = players.iter().filter(|p| p.name.to_lowercase().starts_with(&lower));
    match (starts.next(), starts.next()) {
        (Some(p), None) => Some(p),
        _ => None,
    }
}

/// What a frame works with besides the factions themselves.
struct Frame<'a> {
    link: &'a nvf_net::net::Link,
    online_state: &'a OnlineState,
    sessions: &'a crate::online::Sessions,
    chars: &'a mut crate::online::ServerCharacters,
    persist: &'a mut crate::online::PersistenceQueue,
    sim: Option<&'a mut nvf_play::sim::SimState>,
    set: &'a Settings,
    players: &'a [Seen],
    points: &'a [PointSeen],
    now: f32,
    wall: i64,
}

impl Frame<'_> {
    fn notice(&self, to: SessionId, text: &str) {
        self.link.send_to(to, repl::pack_notice(text));
    }

    fn store(&self, ops: Vec<FactionOp>) {
        if let Some(s) = self.chars.characters.store() {
            for op in ops {
                s.faction(op);
            }
        }
    }

    fn session_of(&self, public: u32) -> Option<SessionId> {
        self.players.iter().find(|p| p.public == public).map(|p| p.s)
    }

    /// Words to every member of `g` in the world but `but`.
    fn tell(&self, g: &Group, but: u32, text: &str) {
        for m in g.members.iter().filter(|m| m.character != but) {
            if let Some(s) = self.session_of(m.character) {
                self.notice(s, text);
            }
        }
    }

    /// The banks at which faction `id`'s vault holds anything, by their names.
    fn vault_banks(&self, id: u32) -> Vec<String> {
        vault_banks(&self.chars.characters.banks, id)
    }

    /// The caps player `s` carries.
    fn held(&self, s: SessionId) -> i64 {
        self.sim.as_deref().and_then(|sim| crate::online::server::characters::held(self.online_state, self.chars, &sim.world, s, CAPS)).map_or(0, i64::from)
    }

    /// `caps` taken from player `s` as one operation `kind`; whether it held them.
    fn take_caps(&mut self, s: SessionId, caps: u32, kind: &'static str) -> bool {
        if caps == 0 {
            return true;
        }
        let (Ok(n), Some(sim)) = (i32::try_from(caps), self.sim.as_deref_mut()) else { return false };
        let actors = Live::actors_of(&self.online_state.peers, self.sessions);
        let done = matches!(super::ops::take_player(&mut self.persist.ops, &mut self.chars.characters, actors, &mut sim.world, s, kind, &[(CAPS, n)]), Outcome::Done(_));
        if done {
            self.chars.characters.recount(s, CAPS);
        }
        done
    }

    /// `caps` given to player `s` as one operation `kind`; whether they were.
    fn give_caps(&mut self, s: SessionId, caps: i64, kind: &'static str) -> bool {
        if caps == 0 {
            return true;
        }
        let (Ok(n), Some(sim)) = (i32::try_from(caps), self.sim.as_deref_mut()) else { return false };
        let actors = Live::actors_of(&self.online_state.peers, self.sessions);
        let done = n > 0 && matches!(super::ops::give_player(&mut self.persist.ops, &mut self.chars.characters, actors, &mut sim.world, (s, false), kind, &[(CAPS, n)]), Outcome::Done(_));
        if done {
            self.chars.characters.recount(s, CAPS);
        }
        done
    }

    /// What `p` said on the faction's channel, to its faction's members in the world.
    fn say(&self, book: &Book, p: &Seen, text: &str) {
        let Some((g, _)) = book.of(p.public) else {
            return self.notice(p.s, "You are of no faction: nobody hears its chat (F6 for the factions)");
        };
        let line = repl::pack_chat(&repl::Chat::Line { channel: repl::chat_channel::FACTION, from: p.name.clone(), text: text.to_string() });
        let heard = g.members.iter().filter_map(|m| self.session_of(m.character)).filter(|s| self.link.send_to(*s, line.clone())).count();
        info!("factions: [{}] {}: {text} ({heard} heard it)", g.name, p.name);
    }

    /// The factions' own window for `p`, with `status` at its top.
    fn show_main(&self, book: &Book, views: &mut BTreeMap<SessionId, View>, p: &Seen, status: &str) {
        let (view, rows) = match book.of(p.public) {
            Some((g, rank)) => {
                let here: BTreeSet<u32> = self.players.iter().map(|p| p.public).collect();
                window_inside(g, rank, self.set, &here, held_by(self.points, g.id), self.wall, status)
            }
            None => (window_outside(book, self.set, self.held(p.s), book.invited(p.public, self.now), status), Vec::new()),
        };
        views.insert(p.s, View { rows, pending: None });
        super::scripting::send_window(self.link, p.s, &repl::Window::Show(paged(view, T_MAIN, book.of(p.public).is_some())));
    }

    /// The page `tab` of the main window for `p` (the first one for any other id).
    fn show_page(&self, book: &Book, views: &mut BTreeMap<SessionId, View>, p: &Seen, tab: &str) {
        let mine = book.of(p.public).map(|(g, _)| g);
        let view = match (tab, mine) {
            (T_STATS, Some(g)) => window_stats(g, held_by(self.points, g.id)),
            (T_TOP, _) => window_top(book, self.points),
            (T_MAP, _) => window_map(book, self.points, mine.map(|g| g.id), self.wall),
            _ => return self.show_main(book, views, p, ""),
        };
        views.insert(p.s, View::default());
        super::scripting::send_window(self.link, p.s, &repl::Window::Show(paged(view, tab, mine.is_some())));
    }

    fn show_confirm(&self, views: &mut BTreeMap<SessionId, View>, p: &Seen, pending: Pending, question: &str) {
        views.insert(p.s, View { rows: Vec::new(), pending: Some(pending) });
        super::scripting::send_window(self.link, p.s, &repl::Window::Show(window_confirm(question)));
    }

    /// The players `p` may invite, as a list to pick from.
    fn show_invite(&self, book: &Book, views: &mut BTreeMap<SessionId, View>, p: &Seen, status: &str) {
        let free: Vec<&Seen> = self.players.iter().filter(|o| o.public != p.public && book.of(o.public).is_none()).take(repl::WINDOW_LINES_MAX).collect();
        let mut text = if status.is_empty() { String::new() } else { format!("{status}\n\n") };
        let mut buttons = Vec::new();
        if free.is_empty() {
            text += "No player of no faction is in the world now.";
        } else {
            text += "Pick the player to invite (those of no faction, in the world now).";
            buttons.push(("pick".to_string(), "Invite".to_string()));
        }
        buttons.push(("back".into(), "Back".into()));
        views.insert(p.s, View { rows: free.iter().map(|o| o.public).collect(), pending: None });
        let view = repl::WindowView { id: W_INVITE.into(), title: "Factions: invite".into(), text, list: free.iter().map(|o| o.name.clone()).collect(), buttons, ..Default::default() };
        super::scripting::send_window(self.link, p.s, &repl::Window::Show(view));
    }

    /// `by` invites `to`: its words for `by`.
    fn invite(&self, book: &mut Book, by: &Seen, to: &Seen) -> String {
        match book.invite(by.public, to.public, &to.name, self.now, self.set.max_members) {
            Ok(done) => {
                info!("factions: {} invites {} to {}", by.name, to.name, done.name);
                self.notice(to.s, &format!("{} invites you to the faction {}: press F6 (or /faction accept, /faction decline)", by.name, done.name));
                format!("{} is invited (it has {} minutes to answer).", to.name, (INVITE_SECONDS / 60.0) as u32)
            }
            Err(why) => why,
        }
    }

    /// `p` answers the invitation it holds: its words for `p`.
    fn answer(&self, book: &mut Book, p: &Seen, yes: bool) -> String {
        match book.answer(p.public, &p.name, yes, self.now, self.wall, self.set.max_members) {
            Ok(done) if yes => {
                info!("factions: {} joined {}", p.name, done.name);
                self.store(done.store);
                if let Some(g) = book.group(done.faction) {
                    self.tell(g, p.public, &format!("{}: {} joined the faction", g.name, p.name));
                }
                format!("You are of {} now.", done.name)
            }
            Ok(done) => format!("You declined {}'s invitation.", done.name),
            Err(why) => why,
        }
    }

    /// The button `button` of a factions' window pressed by `p`.
    fn pressed(&mut self, book: &mut Book, views: &mut BTreeMap<SessionId, View>, p: &Seen, press: Press) {
        let Press { window, button, selected, input } = press;
        let (window, button) = (window.as_str(), button.as_str());
        let view = views.remove(&p.s).unwrap_or_default();
        let picked = selected.and_then(|i| view.rows.get(i as usize).copied());
        let name_of = |book: &Book, c: u32| book.of(c).and_then(|(g, _)| g.member(c).map(|m| m.name.clone())).unwrap_or_default();
        let status: String = match (window, button) {
            (W_MAIN, tab @ (T_MAIN | T_STATS | T_TOP | T_MAP)) => return self.show_page(book, views, p, tab),
            (_, "close") if window != W_CONFIRM && window != W_INVITE => return,
            (W_MAIN, "found") => match book.may_found(p.public, input.as_deref().unwrap_or("")) {
                Ok(name) if self.held(p.s) < i64::from(self.set.price) => format!("Founding {name} costs {} caps: you carry {}.", self.set.price, self.held(p.s)),
                Ok(name) => {
                    let q = format!("Found the faction {name} for {} caps?\n\nThe caps are not given back.", self.set.price);
                    return self.show_confirm(views, p, Pending::Found(name), &q);
                }
                Err(why) => why,
            },
            (W_MAIN, "join") => self.answer(book, p, true),
            (W_MAIN, "decline") => self.answer(book, p, false),
            (W_MAIN, "invite") => return self.show_invite(book, views, p, ""),
            (W_MAIN, "promote" | "demote") => match picked.ok_or_else(|| "Pick a member first.".to_string()).and_then(|t| book.set_rank(p.public, t, button == "promote")) {
                Ok((done, m)) => {
                    info!("factions: {}: {} makes {} {}", done.name, p.name, m.name, rank_name(m.rank));
                    self.store(done.store);
                    if let Some(s) = self.session_of(m.character) {
                        self.notice(s, &format!("{}: you are {} now", done.name, rank_name(m.rank)));
                    }
                    format!("{} is {} now.", m.name, rank_name(m.rank))
                }
                Err(why) => why,
            },
            (W_MAIN, "kick") => match picked.filter(|t| *t != p.public && book.of(*t).is_some()) {
                Some(t) => {
                    let q = format!("Remove {} from the faction?", name_of(book, t));
                    return self.show_confirm(views, p, Pending::Kick(t), &q);
                }
                None => "Pick another member first.".into(),
            },
            (W_MAIN, "leader") => match picked.filter(|t| *t != p.public && book.of(*t).is_some()) {
                Some(t) => {
                    let q = format!("Hand the faction over to {}?\n\nIt leads the faction then, and you are an officer of it.", name_of(book, t));
                    return self.show_confirm(views, p, Pending::HandOver(t), &q);
                }
                None => "Pick another member first.".into(),
            },
            (W_MAIN, "leave") => match book.of(p.public) {
                Some((g, _)) => {
                    let q = format!("Leave the faction {}?", g.name);
                    return self.show_confirm(views, p, Pending::Leave, &q);
                }
                None => String::new(),
            },
            (W_MAIN, "disband") => match book.of(p.public) {
                Some((g, LEADER)) if !self.vault_banks(g.id).is_empty() => format!("Empty the faction's vault first (at {}).", self.vault_banks(g.id).join(", ")),
                Some((g, LEADER)) => {
                    let q = format!("Disband the faction {}?\n\nIts {} members are of no faction then, and the caps it was founded for are not given back.{}", g.name, g.members.len(), if g.treasury > 0 { format!(" The {} caps of its treasury come to you.", g.treasury) } else { String::new() });
                    return self.show_confirm(views, p, Pending::Disband, &q);
                }
                _ => "Only the leader disbands the faction.".into(),
            },
            (W_INVITE, "pick") => match picked.and_then(|t| self.players.iter().find(|o| o.public == t)) {
                Some(to) => {
                    let said = self.invite(book, p, to);
                    return self.show_invite(book, views, p, &said);
                }
                None => return self.show_invite(book, views, p, "Pick a player first (it may have left the world)."),
            },
            (W_INVITE, _) => String::new(),
            (W_CONFIRM, "yes") => match view.pending {
                Some(Pending::Found(name)) => self.found(book, p, &name),
                Some(Pending::Leave) => match book.leave(p.public) {
                    Ok(done) => {
                        info!("factions: {} left {}", p.name, done.name);
                        self.store(done.store);
                        if let Some(g) = book.group(done.faction) {
                            self.tell(g, 0, &format!("{}: {} left the faction", g.name, p.name));
                        }
                        format!("You left {}.", done.name)
                    }
                    Err(why) => why,
                },
                Some(Pending::Disband) => {
                    // Its treasury comes to the leader that disbands it; its vault is
                    // emptied first.
                    let (caps, id) = book.of(p.public).map_or((0, 0), |(g, _)| (g.treasury, g.id));
                    let held = self.vault_banks(id);
                    let out = if held.is_empty() { book.disband(p.public) } else { Err(format!("Empty the faction's vault first (at {}).", held.join(", "))) };
                    match out {
                        Ok((done, members)) => {
                            let given = self.give_caps(p.s, caps, "faction-disband");
                            info!("factions: {} disbanded {} ({} members; the treasury's {caps} caps given to it: {given})", p.name, done.name, members.len());
                            self.store(done.store);
                            for m in members.iter().filter(|m| m.character != p.public) {
                                if let Some(s) = self.session_of(m.character) {
                                    self.notice(s, &format!("The faction {} is disbanded by {}", done.name, p.name));
                                }
                            }
                            if caps > 0 && given {
                                format!("The faction {} is disbanded: the {caps} caps of its treasury are yours.", done.name)
                            } else {
                                format!("The faction {} is disbanded.", done.name)
                            }
                        }
                        Err(why) => why,
                    }
                }
                Some(Pending::Kick(t)) => match book.kick(p.public, t) {
                    Ok((done, m)) => {
                        info!("factions: {}: {} removes {}", done.name, p.name, m.name);
                        self.store(done.store);
                        if let Some(s) = self.session_of(m.character) {
                            self.notice(s, &format!("You are removed from the faction {} by {}", done.name, p.name));
                        }
                        format!("{} is of the faction no more.", m.name)
                    }
                    Err(why) => why,
                },
                Some(Pending::HandOver(t)) => match book.hand_over(p.public, t) {
                    Ok((done, m)) => {
                        info!("factions: {}: {} hands it over to {}", done.name, p.name, m.name);
                        self.store(done.store);
                        if let Some(g) = book.group(done.faction) {
                            self.tell(g, p.public, &format!("{}: {} leads the faction now", g.name, m.name));
                        }
                        format!("{} leads the faction now.", m.name)
                    }
                    Err(why) => why,
                },
                None => String::new(),
            },
            _ => String::new(),
        };
        self.show_main(book, views, p, &status);
    }

    /// `p` founds the faction `name`, the price taken: its words for `p`.
    fn found(&mut self, book: &mut Book, p: &Seen, name: &str) -> String {
        if let Err(why) = book.may_found(p.public, name) {
            return why;
        }
        let price = self.set.price;
        if !self.take_caps(p.s, price, "faction-found") {
            return format!("Founding {name} costs {price} caps: you carry {}.", self.held(p.s));
        }
        match book.found(p.public, &p.name, name, self.wall) {
            Ok(mut done) => {
                info!("factions: {} founded {} for {price} caps", p.name, done.name);
                done.store.push(FactionOp::Log { faction: done.faction, character: p.public, action: "found".into(), detail: format!("{price} caps") });
                self.store(done.store);
                if let Some(s) = self.chars.characters.store() {
                    s.audit("faction-found", &p.name, &format!("{} for {price} caps", done.name));
                }
                format!("The faction {} is founded: you lead it.", done.name)
            }
            Err(why) => {
                warn!("factions: {}'s {price} caps were taken and {name} was not founded: {why}", p.name);
                why
            }
        }
    }
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn factions_server(
    time: Res<Time<Real>>,
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut factions: ResMut<Factions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
) {
    let now = time.elapsed_secs();
    // The factions' own windows' presses, before the scripts take the others'.
    let mut presses = Vec::new();
    online_state.repl.window_in.retain(|(s, m)| match m {
        repl::Window::Press { id, button, selected, input } if id.starts_with(WINDOW) => {
            presses.push((*s, Press { window: id.clone(), button: button.clone(), selected: *selected, input: input.clone() }));
            false
        }
        _ => true,
    });
    let mut opens: Vec<SessionId> = std::mem::take(&mut online_state.repl.faction_in).into_iter().filter(|(_, m)| *m == repl::Faction::Open).map(|(s, _)| s).collect();
    opens.dedup();
    let online_state = &*online_state;
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let f = &mut *factions;
    let lines = std::mem::take(&mut f.lines);
    let said = std::mem::take(&mut f.said);
    let set = settings();
    if !set.enabled {
        for s in lines.iter().chain(&said).map(|l| l.0).chain(opens) {
            link.send_to(s, repl::pack_notice("Factions are off on this server"));
        }
        return;
    }
    let chars = &mut *chars;
    // The database's rows first (`characters` reads them as it opens the database).
    if !chars.characters.store_opened() {
        f.lines = lines;
        return;
    }
    if f.book.is_none() {
        let rows = chars.characters.faction_rows.take().unwrap_or_default();
        let (mut book, notes) = Book::read(rows.factions, rows.members);
        for n in notes {
            warn!("factions: {n}");
        }
        for (id, caps, ledger) in rows.treasuries {
            book.kept_treasury(id, caps, ledger);
        }
        info!("factions: {} kept, {} members in all, {} caps in their treasuries; {}", book.groups().count(), book.groups().map(|g| g.members.len()).sum::<usize>(), book.groups().map(|g| g.treasury).sum::<i64>(), shown(&set));
        f.book = Some(book);
        f.kept_points = rows.points;
    }
    let Factions { book, last, views, told, dirty, tells, points, counted, .. } = f;
    let Some(book) = book.as_mut() else { return };
    // The players in the world.
    let players: Vec<Seen> = sessions
        .iter()
        .filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing))
        .filter_map(|e| Some(Seen { s: e.id, public: chars.characters.public_of(e.id)?, name: online_state.peers.of(e.id)?.name.clone() }))
        .collect();
    let seen = |s: SessionId| players.iter().find(|p| p.s == s);
    views.retain(|s, _| players.iter().any(|p| p.s == *s));
    let wall = now_secs();
    let mut frame = Frame { link, online_state, sessions: &sessions, chars, persist: &mut persist, sim: sim.as_deref_mut(), set: &set, players: &players, points, now, wall };

    // The kills and deaths since the last frame.
    for c in COUNTS.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default() {
        let (s, death) = match c {
            Count::Kill(s) => (s, false),
            Count::Death(s, _) => (s, true),
        };
        if let Some(id) = seen(s).and_then(|p| book.count(p.public, death)) {
            dirty.insert(id);
        }
        // Killed by another player: that one's faction's, once in a while a victim.
        let Count::Death(_, Some(by)) = c else { continue };
        let (Some(victim), Some(killer)) = (seen(s), seen(by)) else { continue };
        counted.retain(|_, until| *until > now);
        let Some(id) = book.of(killer.public).map(|(g, _)| g.id) else { continue };
        if counted.contains_key(&(id, victim.public)) {
            continue;
        }
        if let Some(id) = book.count_player(killer.public, victim.public) {
            info!("factions: {} killed {}: counted for {}", killer.name, victim.name, book.group(id).map_or("?", |g| g.name.as_str()));
            counted.insert((id, victim.public), now + REPEAT);
            dirty.insert(id);
        }
    }

    // The operator's asks.
    for words in ASKED.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default() {
        let (verb, name) = words.trim().split_once(char::is_whitespace).map_or((words.trim(), ""), |(v, n)| (v, n.trim()));
        let Some(g) = book.named(name) else {
            super::admin::reply(format!("no faction {name:?} (factions lists them); {USAGE}"));
            continue;
        };
        match verb.to_ascii_lowercase().as_str() {
            "info" => {
                super::admin::reply(format!("{} (#{}): founded {}, strength {}, players killed: {} of no faction, {} of others; {} captures, NPCs and creatures killed {}, deaths {}, {} caps in its treasury", line_of(g), g.id, ago(wall, g.founded), strength(g, held_by(frame.points, g.id)), g.loners, g.rivals, g.captures, g.kills, g.deaths, g.treasury));
                for m in &g.members {
                    super::admin::reply(format!("  {} - {} (character {}), joined {}{}", m.name, rank_name(m.rank), m.character, ago(wall, m.joined), if frame.session_of(m.character).is_some() { ", in the world" } else { "" }));
                }
            }
            "disband" => {
                // Its treasury goes to its leader, when that one is in the world.
                let (id, caps) = (g.id, g.treasury);
                let leader = g.leader().and_then(|m| frame.session_of(m.character));
                if let Some((done, members)) = book.drop_group(id, 0) {
                    let given = caps > 0 && leader.is_some_and(|s| frame.give_caps(s, caps, "faction-disband"));
                    info!("factions: the operator disbanded {} ({} members; the treasury's {caps} caps given to its leader: {given})", done.name, members.len());
                    if caps > 0 {
                        super::admin::reply(if given { format!("its treasury's {caps} caps are given to its leader") } else { format!("its leader is not in the world: its treasury's {caps} caps are gone") });
                    }
                    frame.store(done.store);
                    for m in &members {
                        if let Some(s) = frame.session_of(m.character) {
                            frame.notice(s, &format!("The faction {} is disbanded by the server", done.name));
                        }
                    }
                    let kept = vault_banks(&frame.chars.characters.banks, id);
                    if !kept.is_empty() {
                        warn!("factions: {}'s vault still holds items at {}: kept under account {}", done.name, kept.join(", "), vault_account(id));
                        super::admin::reply(format!("its vault still holds items at {}: they stay kept (account {})", kept.join(", "), vault_account(id)));
                    }
                    super::admin::reply(format!("{} is disbanded ({} members)", done.name, members.len()));
                }
            }
            _ => super::admin::reply(USAGE),
        }
    }

    // What the players ask: the window, the chat's words, the windows' buttons.
    for s in opens {
        if let Some(p) = seen(s) {
            frame.show_main(book, views, p, "");
        }
    }
    for (s, words) in lines {
        let Some(p) = seen(s) else { continue };
        let (verb, rest) = words.trim().split_once(char::is_whitespace).map_or((words.trim(), ""), |(v, r)| (v, r.trim()));
        match verb.to_ascii_lowercase().as_str() {
            "accept" | "join" => {
                let said = frame.answer(book, p, true);
                frame.notice(s, &said);
            }
            "decline" => {
                let said = frame.answer(book, p, false);
                frame.notice(s, &said);
            }
            "deposit" | "withdraw" | "treasury" | "vault" => frame.notice(s, "The faction's treasury and vault are kept at a bank: a bank terminal or a banker"),
            "invite" => {
                let said = match named(rest, &players) {
                    Some(to) if to.public != p.public => frame.invite(book, p, to),
                    _ => format!("No player {rest:?} in the world (/faction invite <player>)"),
                };
                frame.notice(s, &said);
            }
            _ => frame.show_main(book, views, p, ""),
        }
    }
    for (s, press) in presses {
        if let Some(p) = seen(s) {
            frame.pressed(book, views, p, press);
        }
    }
    for (s, text) in said {
        if let Some(p) = seen(s) {
            frame.say(book, p, &text);
        }
    }
    for (id, but, text) in std::mem::take(tells) {
        if let Some(g) = book.group(id) {
            frame.tell(g, but, &text);
        }
    }

    // Once a round: the names kept, the figures written, each player's faction told.
    if now - *last < EVERY {
        return;
    }
    *last = now;
    book.expire(now);
    for p in &players {
        if let Some(op) = book.seen(p.public, &p.name) {
            frame.store(vec![op]);
        }
    }
    let rows: Vec<FactionOp> = std::mem::take(dirty).into_iter().filter_map(|id| book.group(id).map(|g| FactionOp::Put(g.row()))).collect();
    frame.store(rows);
    told.retain(|s, _| players.iter().any(|p| p.s == *s));
    let tags: BTreeMap<u32, &str> = players.iter().map(|p| (p.public, book.of(p.public).map_or("", |(g, _)| g.name.as_str()))).collect();
    for viewer in &players {
        let t = told.entry(viewer.s).or_default();
        // One gone from the world: its faction forgotten by this player's game too.
        t.retain(|public, name| {
            let stays = tags.contains_key(public);
            if !stays && !name.is_empty() {
                link.send_to(viewer.s, repl::pack_faction(&repl::Faction::Tag { player: *public, name: String::new() }));
            }
            stays
        });
        for (&public, &name) in &tags {
            if t.get(&public).map_or(name.is_empty(), |was| was == name) {
                continue;
            }
            link.send_to(viewer.s, repl::pack_faction(&repl::Faction::Tag { player: public, name: name.to_string() }));
            t.insert(public, name.to_string());
        }
    }
    if let Ok(mut s) = SHOWN.lock() {
        *s = book.groups().map(line_of).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(k: &str, v: &str) -> (String, crate::server_config::Val) {
        (k.to_string(), crate::server_config::Val::One(v.to_string()))
    }

    #[test]
    fn the_settings_read_their_keys() {
        assert_eq!(settings_from(&[]), Ok(Settings::default()));
        assert_eq!(settings_from(&[one("price", "12000"), one("max_members", "10"), one("enabled", "off")]), Ok(Settings { enabled: false, price: 12000, max_members: 10, withdraw_rank: OFFICER }));
        assert_eq!(settings_from(&[one("treasury_withdraw", "Leader")]).map(|s| s.withdraw_rank), Ok(LEADER));
        assert_eq!(settings_from(&[one("treasury-withdraw", "member")]).map(|s| s.withdraw_rank), Ok(MEMBER));
        assert!(settings_from(&[one("treasury-withdraw", "nobody")]).is_err());
        assert!(shown(&Settings::default()).ends_with("taken out by the leader and the officers"));
        assert!(settings_from(&[one("max-members", "1")]).is_err());
        assert!(settings_from(&[one("price", "-5")]).is_err());
        assert!(settings_from(&[one("cost", "5")]).is_err());
        assert!(shown(&Settings::default()).starts_with("founded for 5000 caps"));
    }

    #[test]
    fn a_name_is_latin_and_of_a_length() {
        assert_eq!(clean_name("  Desert   Rangers "), Ok("Desert Rangers".to_string()));
        assert_eq!(clean_name("Vault-13 Boys"), Ok("Vault-13 Boys".to_string()));
        assert!(clean_name("ab").is_err());
        assert!(clean_name(&"x".repeat(25)).is_err());
        assert!(clean_name("Рейнджеры").is_err());
        assert!(clean_name("-dash").is_err());
        assert!(clean_name("<b>bold").is_err());
    }

    fn founded() -> Book {
        let mut b = Book::default();
        b.found(1, "Ann", "Desert Rangers", 100).unwrap();
        for (c, n) in [(2, "Bob"), (3, "Cy")] {
            b.invite(1, c, n, 0.0, 10).unwrap();
            b.answer(c, n, true, 1.0, 110, 10).unwrap();
        }
        b
    }

    #[test]
    fn a_faction_is_founded_once_a_name_and_once_a_character() {
        let mut b = Book::default();
        let done = b.found(1, "Ann", "Desert  Rangers", 100).unwrap();
        assert_eq!((done.name.as_str(), done.store.len()), ("Desert Rangers", 2));
        assert_eq!(b.of(1).map(|(g, r)| (g.name.as_str(), r)), Some(("Desert Rangers", LEADER)));
        assert!(b.found(1, "Ann", "Other", 100).is_err(), "of a faction already");
        assert!(b.found(2, "Bob", "desert rangers", 100).is_err(), "the name is taken whatever its case");
        assert!(b.found(2, "Bob", "Khans", 100).is_ok());
        assert_ne!(b.of(1).unwrap().0.id, b.of(2).unwrap().0.id);
    }

    #[test]
    fn an_invitation_is_answered_in_time_and_within_the_size() {
        let mut b = Book::default();
        b.found(1, "Ann", "Rangers", 100).unwrap();
        assert!(b.invite(2, 3, "Cy", 0.0, 10).is_err(), "of no faction");
        b.invite(1, 2, "Bob", 0.0, 2).unwrap();
        assert!(b.invited(2, 10.0).is_some() && b.invited(2, INVITE_SECONDS + 1.0).is_none());
        assert!(b.answer(2, "Bob", true, INVITE_SECONDS + 1.0, 100, 2).is_err(), "run out");
        b.invite(1, 2, "Bob", 0.0, 2).unwrap();
        assert!(b.answer(2, "Bob", false, 1.0, 100, 2).unwrap().store.is_empty());
        assert!(b.of(2).is_none());
        b.invite(1, 2, "Bob", 0.0, 2).unwrap();
        b.answer(2, "Bob", true, 1.0, 100, 2).unwrap();
        assert_eq!(b.of(2).map(|(_, r)| r), Some(MEMBER));
        assert!(b.invite(2, 3, "Cy", 0.0, 2).is_err(), "a member does not invite");
        assert!(b.invite(1, 3, "Cy", 0.0, 2).is_err(), "full");
        assert!(b.invite(1, 2, "Bob", 0.0, 9).is_err(), "of it already");
    }

    #[test]
    fn ranks_are_the_leaders_and_an_officer_removes_members() {
        let mut b = founded();
        assert!(b.set_rank(2, 3, true).is_err(), "only the leader");
        assert_eq!(b.set_rank(1, 2, true).unwrap().1.rank, OFFICER);
        assert!(b.set_rank(1, 2, true).is_err(), "an officer already");
        assert!(b.kick(3, 2).is_err(), "a member removes nobody");
        assert!(b.kick(2, 1).is_err(), "an officer does not remove the leader");
        assert!(b.kick(2, 2).is_err(), "not itself");
        b.kick(2, 3).unwrap();
        assert!(b.of(3).is_none());
        assert_eq!(b.set_rank(1, 2, false).unwrap().1.rank, MEMBER);
        assert!(b.kick(1, 9).is_err(), "not a member");
        b.kick(1, 2).unwrap();
        assert_eq!(b.of(1).unwrap().0.members.len(), 1);
    }

    #[test]
    fn the_leader_hands_over_or_disbands_and_the_others_leave() {
        let mut b = founded();
        assert!(b.leave(1).is_err(), "the leader does not just leave");
        assert!(b.disband(2).is_err() && b.hand_over(2, 3).is_err());
        b.hand_over(1, 3).unwrap();
        let g = b.of(1).unwrap().0;
        assert_eq!((g.leader().map(|m| m.character), g.members[0].character, b.of(1).map(|(_, r)| r)), (Some(3), 3, Some(OFFICER)));
        b.leave(1).unwrap();
        assert!(b.of(1).is_none());
        b.invite(3, 1, "Ann", 0.0, 10).unwrap();
        let (done, members) = b.disband(3).unwrap();
        assert_eq!((members.len(), matches!(done.store[0], FactionOp::Drop { .. })), (2, true));
        assert!(b.of(2).is_none() && b.of(3).is_none() && b.groups().next().is_none());
        assert!(b.invited(1, 1.0).is_none(), "its invitations go with it");
    }

    #[test]
    fn what_was_kept_is_read_back_with_one_leader() {
        let b = founded();
        let g = b.groups().next().unwrap().clone();
        let mut members: Vec<FactionMemberRow> = g.members.iter().map(|m| g.member_row(m)).collect();
        members.push(FactionMemberRow { character: 9, faction: 77, rank: 0, joined: 0, name: "Lost".into() });
        members[1].rank = LEADER;
        let (mut read, notes) = Book::read(vec![g.row()], members);
        assert_eq!(notes.len(), 1);
        let got = read.of(1).unwrap().0;
        assert_eq!((got.members.len(), got.members.iter().filter(|m| m.rank == LEADER).count()), (3, 1));
        assert!(read.of(9).is_none());
        // The next faction founded takes a new number.
        assert_ne!(read.found(5, "Eve", "Khans", 1).unwrap().faction, g.id);
        assert_eq!(read.seen(2, "Bobby"), Some(FactionOp::Member(FactionMemberRow { character: 2, faction: g.id, rank: OFFICER, joined: 110, name: "Bobby".into() })));
        assert_eq!(read.seen(2, "Bobby"), None);
        assert_eq!((read.count(2, false), read.count(2, true), read.count(42, true)), (Some(g.id), Some(g.id), None));
        assert_eq!((read.of(2).unwrap().0.kills, read.of(2).unwrap().0.deaths), (1, 1));
    }

    #[test]
    fn the_windows_say_what_a_rank_may_do() {
        let b = founded();
        let set = Settings::default();
        let g = b.groups().next().unwrap();
        let here: BTreeSet<u32> = [1, 3].into();
        let ids = |w: &repl::WindowView| w.buttons.iter().map(|b| b.0.clone()).collect::<Vec<_>>().join(" ");
        let (leader, rows) = window_inside(g, LEADER, &set, &here, 0, 100 + 3 * DAY, "");
        assert_eq!(ids(&leader), "invite promote demote kick leader disband close");
        assert_eq!((rows, leader.list[0].as_str(), leader.list[1].as_str()), (vec![1, 2, 3], "Ann - Leader - here", "Bob - Member"));
        assert!(leader.text.contains("Members: 3 of 30 (2 in the world now)") && leader.text.contains("Founded: 3 days ago"));
        assert_eq!(ids(&window_inside(g, OFFICER, &set, &here, 0, 100, "").0), "invite kick leave close");
        assert_eq!(ids(&window_inside(g, MEMBER, &set, &here, 0, 100, "").0), "leave close");
        assert!(leader.text.contains("Treasury: 0 caps"));
        assert!(leader.buttons.len() <= repl::WINDOW_BUTTONS_MAX);
        let mut b = b;
        b.invite(1, 7, "Guy", 0.0, 10).unwrap();
        let out = window_outside(&b, &set, 120, b.invited(7, 1.0), "Hello.");
        assert_eq!(ids(&out), "found join decline close");
        assert!(out.text.starts_with("Hello.\n\n") && out.text.contains("costs 5000 caps; you carry 120") && out.text.contains("Ann invites you to Desert Rangers"));
        assert_eq!(out.list, ["Desert Rangers - 3 members - leader Ann"]);
        assert_eq!(ids(&window_outside(&Book::default(), &set, 0, None, "")), "found close");
    }

    #[test]
    fn the_treasury_takes_from_any_member_and_gives_by_rank() {
        let mut b = founded();
        b.set_rank(1, 2, true).unwrap();
        assert!(b.deposit(9, 10, 200).is_err(), "of no faction");
        let done = b.deposit(3, 500, 200).unwrap();
        assert_eq!(done.store, vec![FactionOp::Treasury { faction: done.faction, caps: 500 }, FactionOp::Log { faction: done.faction, character: 3, action: "deposit".into(), detail: "500 caps, Cy".into() }]);
        assert!(b.withdraw(3, 100, OFFICER, 210).is_err(), "a member, where the officers take out");
        assert!(b.withdraw(2, 100, LEADER, 210).is_err(), "an officer, where only the leader takes out");
        assert!(b.withdraw(2, 501, OFFICER, 210).is_err(), "more than it holds");
        let done = b.withdraw(2, 120, OFFICER, 210).unwrap();
        assert!(matches!(&done.store[1], FactionOp::Log { action, detail, .. } if action == "withdraw" && detail == "120 caps, Bob"));
        b.withdraw(3, 80, MEMBER, 220).unwrap();
        let g = b.of(1).unwrap().0;
        assert_eq!((g.treasury, g.ledger.iter().map(|e| e.caps).collect::<Vec<_>>()), (300, vec![-80, -120, 500]));
        // A withdrawal whose caps could not be given is as if it never was.
        b.withdraw(1, 300, LEADER, 230).unwrap();
        b.put_back(done.faction, 300);
        let g = b.of(1).unwrap().0;
        assert_eq!((g.treasury, g.ledger.len()), (300, 3));
        assert!(b.may_deposit(1, 1).is_ok());
        b.kept_treasury(done.faction, TREASURY_MAX, []);
        assert!(b.may_deposit(1, 1).is_err(), "full");
        // Only the last ins and outs are held.
        b.kept_treasury(done.faction, 0, []);
        for _ in 0..LEDGER + 5 {
            b.deposit(1, 1, 300).unwrap();
        }
        assert_eq!(b.of(1).unwrap().0.ledger.len(), LEDGER);
        // It goes with its faction, and the log says how much.
        let (gone, _) = b.disband(1).unwrap();
        assert!(matches!(&gone.store[1], FactionOp::Log { detail, .. } if detail.ends_with("25 caps in its treasury")));
    }

    #[test]
    fn the_treasurys_page_reads_the_log_back_and_shows_a_ranks_buttons() {
        let row = |action: &str, detail: &str| nvf_store::PropertyLogRow { at: 100, character: 1, action: action.into(), detail: detail.into() };
        assert_eq!(Entry::of(&row("deposit", "500 caps, Ann Lee")), Some(Entry { at: 100, who: "Ann Lee".into(), caps: 500 }));
        assert_eq!(Entry::of(&row("withdraw", "20 caps, Bob")).map(|e| e.caps), Some(-20));
        assert_eq!((Entry::of(&row("rank", "5 caps, Bob")), Entry::of(&row("deposit", "many caps, Bob")), Entry::of(&row("deposit", "Bob"))), (None, None, None));
        let mut b = founded();
        let set = Settings::default();
        let id = b.of(1).unwrap().0.id;
        b.kept_treasury(id, 480, [Entry { at: 100 + DAY, who: "Bob".into(), caps: -20 }, Entry { at: 100, who: "Ann".into(), caps: 500 }]);
        let g = b.of(1).unwrap().0;
        assert_eq!(g.ledger.iter().map(|e| e.line(100 + DAY)).collect::<Vec<_>>(), ["today - Bob took out 20 caps", "1 day ago - Ann put in 500 caps"]);
        // The factions' window only reads the sum: the treasury is the bank's.
        let (window, _) = window_inside(g, LEADER, &set, &BTreeSet::new(), 0, 100, "");
        assert!(window.text.contains("Treasury: 480 caps (kept at a bank)") && !window.buttons.iter().any(|b| b.0 == "treasury"));
        // What a bank shows of a member's faction, by rank (`treasury-withdraw`: officer).
        b.set_rank(1, 2, true).unwrap();
        let f = Factions { book: Some(b), ..Default::default() };
        let (leader, officer, member) = (f.mine(1).unwrap(), f.mine(2).unwrap(), f.mine(3).unwrap());
        assert_eq!((leader.name.as_str(), leader.treasury, leader.ledger.len()), ("Desert Rangers", 480, 2));
        assert_eq!((leader.may_take, officer.may_take, member.may_take), (true, true, false));
        assert_eq!((officer.rank, member.id), (OFFICER, leader.id));
        assert!(f.mine(9).is_none());
    }

    #[test]
    fn a_factions_vault_is_an_account_no_character_has() {
        assert_eq!(vault_account(1), 0x8000_0001);
        assert_ne!(vault_account(7), 7);
        assert_eq!(vault_account(5) & !VAULT_ACCOUNT, 5);
        let mut banks = super::super::bank::Banks::default();
        let b = banks.bank_no("NVFBankVaultNovac");
        assert!(vault_banks(&banks, 5).is_empty());
        banks.vault_mut(vault_account(5), b).add(fnv_sim::FormId(0x15038), 2);
        banks.vault_mut(5, b).add(fnv_sim::FormId(0x15038), 1);
        assert_eq!(vault_banks(&banks, 5).len(), 1, "the faction's, not character 5's");
        assert!(vault_banks(&banks, 6).is_empty());
    }

    #[test]
    fn a_player_killed_counts_by_whose_it_was() {
        let mut b = founded();
        b.found(7, "Guy", "Khans", 100).unwrap();
        let id = b.of(1).unwrap().0.id;
        assert_eq!(b.count_player(2, 7), Some(id), "of another faction");
        assert_eq!(b.count_player(2, 40), Some(id), "of none");
        assert_eq!(b.count_player(2, 1), None, "one of its own");
        assert_eq!(b.count_player(40, 1), None, "a killer of no faction");
        b.count_capture(id);
        let g = b.group(id).unwrap();
        assert_eq!((g.rivals, g.loners, g.captures, g.kills), (1, 1, 1, 0));
        assert_eq!(strength(g, 2), 3 * WORTH_MEMBER + 2 * WORTH_POINT + WORTH_CAPTURE + WORTH_RIVAL + WORTH_LONER);
        assert_eq!((g.row().rivals, g.row().loners, g.row().captures), (1, 1, 1));
    }

    #[test]
    fn the_pages_show_the_figures_the_rating_and_the_map() {
        let mut b = founded();
        b.found(7, "Guy", "Khans", 100).unwrap();
        let (ours, khans) = (b.of(1).unwrap().0.id, b.of(7).unwrap().0.id);
        let dam = PointSeen { id: "hoover-dam".into(), title: "Hoover Dam".into(), map: Some((1, [10, 20])), owner: Some((khans, 100)), loot: Some((40, 0)), run: Some((ours, 12)) };
        let nellis = PointSeen { id: "nellis".into(), title: "Nellis".into(), map: Some((1, [30, 40])), owner: Some((ours, 100)), loot: Some((7, 0)), run: None };
        let helios = PointSeen { id: "helios".into(), title: "HELIOS One".into(), map: None, owner: None, loot: None, run: None };
        let points = [dam, nellis, helios];
        let stats = paged(window_stats(b.group(ours).unwrap(), held_by(&points, ours)), T_STATS, true);
        assert!(stats.text.starts_with("Strength: 80\n") && stats.text.contains("Points held: 1\n"), "{}", stats.text);
        assert_eq!((stats.tab, stats.tabs.len(), stats.text.len() <= repl::WINDOW_TEXT_MAX), (1, 4, true));
        let top = window_top(&b, &points);
        assert_eq!(top.list, ["1. Desert Rangers - 3 members - 1 point - strength 80", "2. Khans - 1 member - 1 point - strength 60"]);
        let w = paged(window_map(&b, &points, Some(ours), 100), T_MAP, true);
        let map = w.map.unwrap();
        assert_eq!((w.tab, map.world, map.marks.len()), (3, 1, 2));
        assert_eq!(map.marks[0].notes, ["Held by Khans", "since today", "Desert Rangers captures it: 12 min left"]);
        assert_eq!(map.marks[1].notes, ["Held by Desert Rangers", "since today", "Loot in 7 min"]);
        assert_eq!((map.marks[0].tone, map.marks[1].tone), (repl::MarkTone::Other, repl::MarkTone::Own));
        assert_eq!(w.list, ["HELIOS One - Nobody's"], "no place on the map: listed");
        // One of no faction: no figures of its own, and no word of a holder's loot.
        let w = paged(window_map(&b, &points, None, 100), T_MAP, false);
        assert_eq!((w.tab, w.tabs.len()), (2, 3));
        assert!(w.map.unwrap().marks.iter().all(|m| m.notes.len() <= repl::WINDOW_NOTES_MAX && !m.notes.iter().any(|n| n.starts_with("Loot"))));
        assert!(window_map(&b, &[], None, 100).text.contains("no points"));
    }

    #[test]
    fn a_player_is_named_whole_or_by_its_start() {
        let s = |n: u8| SessionId::new(n, 1);
        let players = [Seen { s: s(1), public: 1, name: "Ann".into() }, Seen { s: s(2), public: 2, name: "Anna".into() }, Seen { s: s(3), public: 3, name: "Bob".into() }];
        assert_eq!(named("ann", &players).map(|p| p.public), Some(1));
        assert_eq!(named("bo", &players).map(|p| p.public), Some(3));
        assert!(named("an", &players).is_none() && named("", &players).is_none());
    }
}
