//! The server's operations on items (docs/design/online-server.md §26.44, stage 4): every
//! change of who holds what goes one way.
//!
//! **A network handler makes a [`Command`] and hands it to [`Ops::execute`]**; it never
//! changes a container, a player's stand-in or the database itself. One way for each:
//!
//! 1. *The authorized session*: the caller's (`nvf_net::sessions`, stage 3); a command
//!    that carries the client's own number (a barter's or a steal's serial) is keyed by
//!    session, kind and number ([`Key`]).
//! 2. *Seen before?* A key the [`Journal`] knows is not applied again: the caller is told
//!    ([`Outcome::Repeat`]) and sends the first answer again, if any.
//! 3. *The current state checked*: the command's [`Plan`] (lines made whole first,
//!    `fnv_game::online::ops::normalize`) against what each holder holds now: every form
//!    an item, every holder there, no holder giving more of a form than it holds.
//! 4. *Applied whole*: every take, then every give, in the same call, so no frame and no
//!    session's end ever finds one side changed and the other not. Units keep their
//!    condition and mods as they move ([`How`]).
//! 5. *The result*: [`Outcome::Done`] with the groups taken (a drop's reference gets
//!    them), for the caller's replication (views, the player's answer).
//! 6. *Saved*: the rows of every container and character the operation changed, as they
//!    are after it, and its line, go to the database as one (`nvf_store::Store::commit`)
//!    on its thread; the frame never waits.
//!
//! **Applied and saved** (what an answer to a player means):
//!
//! - *Applied*: the server's world holds it (every player sees it, a later command is
//!   checked against it). A move in a shared container or a pocket's failure, a drop, a
//!   pickup, a stake and a win are answered (or not refused) when applied: the player's
//!   game made them already, and the server only says no.
//! - *Saved*: the database committed the operation. A barter, a recipe and a steal that
//!   came off are answered (`Trade::Done`, `Stash::Stolen`) only once saved ([`Ops::poll`]
//!   sends them); a player's game that waits for them waits for the database.
//! - A write that fails is tried again ([`RETRY`], doubling up to [`RETRY_MAX`]) with the
//!   rows as the world holds them then, under the same key, until it is kept: what was
//!   applied is never lost by the database's failure, and never kept twice. A player whose
//!   session ended meanwhile is no longer written by the operation (its character was
//!   saved whole as it left); its answer is not sent (to nobody else in its slot either).
//!
//! Log: `ops: ...`.

use crate::online::server::characters::Kept;
use bevy::prelude::*;
use fnv_game::online::ops::{Journal, Plan, Refusal};
use fnv_sim::inventory::{Extra, Inventory};
use fnv_sim::FormId;
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A failed write is tried again after this long, doubled each time up to [`RETRY_MAX`]
/// [design].
pub(in crate::online) const RETRY: Duration = Duration::from_secs(1);
pub(in crate::online) const RETRY_MAX: Duration = Duration::from_secs(30);
/// Keys kept in the journal [design: a player's commands of the last minutes].
const JOURNAL: usize = 4096;
/// Keys kept of commands that are no one operation [design: some seconds of 150 players'
/// intents].
const HEARD: usize = 16384;

/// Who holds items in an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::online) enum Holder {
    /// A player's character, by its session (its stand-in, or its last kept character
    /// while it is not on one: `characters::Kept::inventory_mut`).
    Player(SessionId),
    /// A reference's inventory in the server's world (a container, a body, a merchant's
    /// goods, a pocket).
    Container(FormId),
    /// A character's bank account, by its public id (`server::bank`, §26.59): its caps.
    Bank(u32),
    /// A character's vault at one bank (`server::bank`, §26.83): by its public id and the
    /// bank's number (`bank::Banks::bank_no`, its Editor ID).
    Vault(u32, u16),
}

/// A row of units a take is made of ([`Command::units`], §26.200): mod flags, condition,
/// how many.
pub(in crate::online) type UnitRow = (u8, Option<f32>, i32);
/// Each holder's rows of a form.
pub(in crate::online) type UnitRows = BTreeMap<(Holder, u32), Vec<UnitRow>>;

/// Which units a take or a give is (module notes, step 4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::online) enum How {
    /// Taken: the units with these mods first, the nearest in condition among them, then
    /// any (a drop: those of the unit the player's game says it dropped, §26.41).
    Like { mods: u8, condition: Option<f32> },
    /// Given as these (a picked-up reference's condition and mods).
    As(Extra),
}

/// A command's own number ([`Ops::execute`]): its session, kind and the client's serial.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::online) struct Key {
    pub session: SessionId,
    pub kind: &'static str,
    pub serial: u32,
}

/// What an operation came to, kept by key.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) enum State {
    /// In the server's world, its write under way.
    Applied,
    /// The database has it.
    Saved,
    /// Not made.
    Refused(String),
}

/// A journal entry: the state, and the answer sent (or to send once saved).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) struct Entry {
    pub state: State,
    pub reply: Option<Vec<u8>>,
}

/// What an operation does to a loose reference of the world (§26.45), kept with it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) enum Loose {
    /// It lies (a drop): its row as the database keeps it; its condition and mods are the
    /// units the operation took, when it took some of its form.
    Lies(nvf_store::LooseRow),
    /// A dropped item gone (picked up): its row goes.
    Gone(u32),
    /// A reference that is no drop taken off the world: kept as gone.
    Taken(nvf_store::LooseRow),
}

/// A command (module notes).
pub(in crate::online) struct Command {
    pub key: Option<Key>,
    /// What it is, for the database's line and the log ("take", "barter", "stake").
    pub kind: &'static str,
    pub who: String,
    pub detail: String,
    pub plan: Plan<Holder>,
    pub how: BTreeMap<(Holder, u32), How>,
    /// Takes made row by row (a barter's units, §26.200): of each holder's form, so many
    /// units like these mods and condition ([`How::Like`]'s rule), in this order; what a
    /// take asks beyond them is taken as `how` says.
    pub units: UnitRows,
    /// What its session is answered once the operation is saved (a reliable item).
    pub reply: Option<Vec<u8>>,
    /// The loose references it changes (a drop, a pickup), kept in the same operation.
    pub loose: Vec<Loose>,
    /// The stakes it puts up and takes out of the book (`wagers`), kept in the same
    /// operation.
    pub stakes: Vec<nvf_store::StakeRow>,
    pub stakes_gone: Vec<String>,
    /// Holders whose rows it keeps besides those its plan names (a change the game's rules
    /// made, [`Ops::keep`]).
    pub rows: Vec<Holder>,
    /// The bank's journal lines it writes (`server::bank`), kept in the same operation.
    pub ledger: Vec<nvf_store::LedgerRow>,
    /// Messages to other sessions sent with its answer, once kept (a transfer's notice
    /// to its recipient, §26.61); not sent again to a copy heard again.
    pub also: Vec<(SessionId, Vec<u8>)>,
    /// Rows of a script package's store it writes with its items (package, key, value); a try
    /// again leaves them out: the scripts' own writes have kept them by then.
    pub scripts: Vec<(String, String, Option<String>)>,
}

impl Command {
    pub fn new(kind: &'static str, who: &str, detail: String, plan: Plan<Holder>) -> Command {
        Command { key: None, kind, who: who.to_string(), detail, plan, how: BTreeMap::new(), units: BTreeMap::new(), reply: None, loose: Vec::new(), stakes: Vec::new(), stakes_gone: Vec::new(), rows: Vec::new(), ledger: Vec::new(), also: Vec::new(), scripts: Vec::new() }
    }

    /// Keeping holder `h`'s rows as they are once made.
    pub fn rows_of(mut self, h: Holder) -> Command {
        self.rows.push(h);
        self
    }

    /// With loose reference change `l`.
    pub fn loose(mut self, l: Loose) -> Command {
        self.loose.push(l);
        self
    }

    /// With the book's change: stakes up now (`put`, replacing one of the same id) and
    /// out of it (`gone`).
    pub fn book(mut self, put: Vec<nvf_store::StakeRow>, gone: Vec<String>) -> Command {
        self.stakes = put;
        self.stakes_gone = gone;
        self
    }

    /// With the bank's journal lines `lines` (their operation's key is set as it is kept).
    pub fn ledger(mut self, lines: Vec<nvf_store::LedgerRow>) -> Command {
        self.ledger = lines;
        self
    }

    /// With these rows of the scripts' stores.
    pub fn scripts(mut self, rows: Vec<(String, String, Option<String>)>) -> Command {
        self.scripts = rows;
        self
    }

    /// Send `bytes` to `session` too once kept.
    pub fn also(mut self, session: SessionId, bytes: Vec<u8>) -> Command {
        self.also.push((session, bytes));
        self
    }

    pub fn keyed(mut self, key: Option<Key>) -> Command {
        self.key = key;
        self
    }

    /// `h`'s take of `form` is made of these rows of units first ([`Command::units`]).
    pub fn units(mut self, h: Holder, form: u32, mods: u8, condition: Option<f32>, n: i32) -> Command {
        self.units.entry((h, form)).or_default().push((mods, condition, n));
        self
    }

    pub fn how(mut self, h: Holder, form: u32, how: How) -> Command {
        self.how.insert((h, form), how);
        self
    }

    /// Answered with `reply` once saved; the session is the key's.
    pub fn reply(mut self, reply: Vec<u8>) -> Command {
        self.reply = Some(reply);
        self
    }
}

/// A player's command that moves no items (a hit, a respawn) on the operations' path
/// (§26.45): its session first ([`Ops::begin`]), then its checks, its applying and its
/// result ([`Ops::done`], [`Ops::refuse`]), counted by kind. The database keeps no line of
/// it (a hit is too frequent): what it changes is kept as it always was. Its rules, its
/// numbers and its order are the caller's, unchanged.
#[derive(Clone, Copy, Debug)]
pub(in crate::online) struct Act {
    pub kind: &'static str,
    #[allow(dead_code)]
    pub session: SessionId,
}

/// What [`Ops::execute`] came to.
#[derive(Debug)]
pub(in crate::online) enum Outcome {
    /// Applied: the groups each take took (by holder and form).
    Done(BTreeMap<(Holder, u32), Vec<(Extra, i32)>>),
    /// The key was seen before: nothing applied again. Its entry (read by the tests and,
    /// through `Debug`, the log lines; the handlers answer from [`Ops::seen`]).
    Repeat(#[allow(dead_code)] Entry),
    /// Refused: why (read in the log lines, through `Debug`).
    Refused(#[allow(dead_code)] Refusal<Holder>),
}

#[cfg(test)]
impl Outcome {
    pub fn done(&self) -> bool {
        matches!(self, Outcome::Done(_))
    }
}

/// Where an operation's items are, as the server's world (or a test) holds them.
pub(in crate::online) trait Holdings {
    /// `h`'s inventory, if `h` is there.
    fn inventory(&mut self, h: Holder) -> Option<&mut Inventory>;
    /// Whether `form` is an item (not a leveled list, not nothing).
    fn known(&self, form: u32) -> bool;
    /// `h`'s owner in the database: a container's reference (`stash::owner`), a player's
    /// character's name (none: no character known for it).
    fn owner(&self, h: Holder) -> Option<String>;
    /// Keep `op` in the database: its answer, or `None` with no database.
    fn commit(&self, op: nvf_store::Operation) -> Option<Receiver<nvf_store::CommitAnswer>>;
    /// Whether loose reference `r` lies in the world now (there, not deleted, enabled).
    fn lies(&self, r: u32) -> bool;
    /// `h`'s row as a container the server made at run time (§26.46), kept with its items.
    fn placed(&self, h: Holder) -> Option<nvf_store::PlacedRow>;
}

/// The server's world and its players' characters as [`Holdings`].
pub(in crate::online) struct Live<'w, 'a> {
    pub world: &'w mut fnv_sim::World<'a>,
    pub kept: &'w mut Kept,
    /// Each player's stand-in, by session.
    pub actors: BTreeMap<SessionId, Option<FormId>>,
}

impl Live<'_, '_> {
    /// The stand-ins of the live sessions (`OnlineState::stand_ins`).
    pub fn actors_of(peers: &crate::online::Peers, sessions: &nvf_net::sessions::Sessions) -> BTreeMap<SessionId, Option<FormId>> {
        peers.stand_ins(sessions).into_iter().map(|(s, (a, _))| (s, a)).collect()
    }
}

impl Holdings for Live<'_, '_> {
    fn inventory(&mut self, h: Holder) -> Option<&mut Inventory> {
        match h {
            Holder::Player(id) => {
                let actor = self.actors.get(&id).copied().flatten();
                self.kept.inventory_mut(self.world, id, actor)
            }
            Holder::Container(c) => self.world.inventory_mut(c).ok(),
            Holder::Bank(a) => Some(self.kept.banks.account_mut(a)),
            Holder::Vault(a, b) => Some(self.kept.banks.vault_mut(a, b)),
        }
    }

    fn known(&self, form: u32) -> bool {
        self.world.forms.item(FormId(form)).is_some()
    }

    fn owner(&self, h: Holder) -> Option<String> {
        match h {
            Holder::Player(id) => self.kept.character_of(id).map(str::to_string),
            Holder::Container(c) => Some(crate::online::server::stash::owner(c.0)),
            Holder::Bank(a) => Some(a.to_string()),
            Holder::Vault(a, b) => Some(self.kept.banks.vault_owner(a, b)),
        }
    }

    fn commit(&self, op: nvf_store::Operation) -> Option<Receiver<nvf_store::CommitAnswer>> {
        self.kept.store().map(|s| s.commit(op))
    }

    fn lies(&self, r: u32) -> bool {
        self.world.peek(FormId(r)).is_some_and(|s| !s.deleted() && s.enabled())
    }

    fn placed(&self, h: Holder) -> Option<nvf_store::PlacedRow> {
        match h {
            Holder::Container(c) => crate::online::server::placed::row_of(self.world, c),
            Holder::Player(_) | Holder::Bank(_) | Holder::Vault(..) => None,
        }
    }
}

/// A write under way or to try again.
struct Pending {
    op: nvf_store::Operation,
    /// Its loose references' changes as made (a try again keeps only those the world still
    /// bears out: a drop picked up meanwhile is not kept lying again).
    loose: Vec<Loose>,
    /// Its number among this run's operations: a stake's change is kept on a try again
    /// only while no later operation changed that stake (`Ops::book`).
    seq: u64,
    /// The holders it writes: a player's with the name it had (its rows are written again
    /// only while the same character is in the slot).
    holders: Vec<(Holder, Option<String>)>,
    key: Option<Key>,
    reply: Option<(SessionId, Vec<u8>)>,
    also: Vec<(SessionId, Vec<u8>)>,
    /// In a mutex: the server's state is shared between systems' threads.
    answer: Option<Mutex<Receiver<nvf_store::CommitAnswer>>>,
    tries: u32,
    again_at: Option<Instant>,
}

/// The server's operations (module notes).
pub(in crate::online) struct Ops {
    /// This run's mark in the database's keys, and the number of the next operation with
    /// no key of its own.
    run: u64,
    next: u64,
    journal: Journal<Key, Entry>,
    /// The keys of commands that are no one operation ([`Ops::first`]).
    heard: Journal<Key, ()>,
    /// [`Act`]s by kind: applied, refused.
    acts: BTreeMap<&'static str, (u64, u64)>,
    pending: Vec<Pending>,
    /// The newest operation (its `seq`) that changed each stake not yet kept.
    book: BTreeMap<String, u64>,
    /// The server's gifts ([`give_player`]) to a player whose character is not here yet:
    /// given once it is, dropped with its session.
    waiting: Vec<Gift>,
    /// For the log and the status: operations applied, refused, saved, writes failed.
    pub applied: u64,
    pub refused: u64,
    pub saved: u64,
    pub failed: u64,
}

impl Default for Ops {
    fn default() -> Self {
        Ops { run: nvf_net::net::new_token(), next: 0, book: BTreeMap::new(), journal: Journal::new(JOURNAL), heard: Journal::new(HEARD), acts: BTreeMap::new(), pending: Vec::new(), waiting: Vec::new(), applied: 0, refused: 0, saved: 0, failed: 0 }
    }
}

/// A gift waiting for its player's character (a kit at the first spawn comes before the
/// player's game sends the character it made, or the database's copy is read).
struct Gift {
    session: SessionId,
    kind: &'static str,
    items: Vec<(u32, i32)>,
}

/// `inv`'s rows as the database keeps them.
fn rows(inv: &Inventory) -> Vec<nvf_store::ItemRow> {
    crate::online::server::stash::rows_of(inv)
}

impl Ops {
    /// The entry kept for `key`.
    pub fn seen(&self, key: &Key) -> Option<&Entry> {
        self.journal.get(key)
    }

    /// A numbered command heard before (§26.46: a container's take or put, a drop, a
    /// pickup): the answer to send again (`Some(None)`: none, it came off whole); nothing is
    /// checked or made again. `None`: heard for the first time (or no number).
    pub fn replay(&self, key: Option<Key>) -> Option<Option<Vec<u8>>> {
        let k = key?;
        let e = self.journal.get(&k)?;
        info!("ops: {} #{} of {} heard again: {:?}, answered as the first", k.kind, k.serial, k.session, e.state);
        Some(e.reply.clone())
    }

    /// The answer sent to numbered command `key` (`None`: none, it came off whole), kept so
    /// a copy heard again gets the same ([`Ops::replay`]). One refused before any
    /// operation (out of reach, locked) is kept as refused (`why`).
    pub fn answered(&mut self, key: Option<Key>, why: &str, reply: Option<Vec<u8>>) {
        let Some(k) = key else { return };
        match self.journal.get_mut(&k) {
            Some(e) => e.reply = reply,
            // No operation was made for it: done in the world (no reason given) or refused.
            None => self.journal.record(k, Entry { state: if why.is_empty() { State::Applied } else { State::Refused(why.to_string()) }, reply }),
        }
    }

    /// Keep `key`'s answer when it made no operation (a steal noticed, a refusal found
    /// before a plan): heard again, it is answered the same.
    pub fn remember(&mut self, key: Key, why: String, reply: Option<Vec<u8>>) {
        self.journal.record(key, Entry { state: State::Refused(why), reply });
    }

    /// A command that moves no items begins ([`Act`]): only from a live session (`live`,
    /// the slot's session now).
    pub fn begin(&mut self, live: Option<SessionId>, kind: &'static str) -> Result<Act, String> {
        match live {
            Some(session) => Ok(Act { kind, session }),
            None => {
                self.acts.entry(kind).or_default().1 += 1;
                Err("its player's session is over".into())
            }
        }
    }

    /// [`Act`] applied.
    pub fn done(&mut self, a: Act) {
        self.acts.entry(a.kind).or_default().0 += 1;
    }

    /// [`Act`] refused by its checks.
    pub fn refuse(&mut self, a: Act) {
        self.acts.entry(a.kind).or_default().1 += 1;
    }

    /// [`Act`]s by kind: applied, refused.
    #[cfg(test)]
    pub fn acts(&self) -> &BTreeMap<&'static str, (u64, u64)> {
        &self.acts
    }

    /// Writes not yet kept.
    pub fn unsaved(&self) -> usize {
        self.pending.len()
    }

    /// The keys of the writes not yet kept (§26.54: a snapshot waits for those applied
    /// before it).
    pub fn unsaved_keys(&self) -> BTreeSet<String> {
        self.pending.iter().map(|p| p.op.op.clone()).collect()
    }

    /// The containers written by operations not yet kept (§26.55: their views wait for the
    /// operation's answer).
    pub fn unsaved_containers(&self) -> BTreeSet<u32> {
        self.pending.iter().flat_map(|p| p.holders.iter()).filter_map(|(h, _)| match h {
            Holder::Container(c) => Some(c.0),
            Holder::Player(_) | Holder::Bank(_) | Holder::Vault(..) => None,
        }).collect()
    }

    /// The vaults an operation changed whose write is not answered yet (their views wait,
    /// as a container's: [`Ops::unsaved_containers`]).
    pub fn unsaved_vaults(&self) -> BTreeSet<(u32, u16)> {
        self.pending.iter().flat_map(|p| p.holders.iter()).filter_map(|(h, _)| match h {
            Holder::Vault(a, b) => Some((*a, *b)),
            _ => None,
        }).collect()
    }

    /// Gifts waiting for their players' characters.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// A closed session's share (`sessions::release`): its keys and the gifts waiting for
    /// it. Its writes go on.
    pub fn forget(&mut self, s: SessionId) {
        self.journal.retain(|k| k.session != s);
        self.heard.retain(|k| k.session != s);
        let before = self.waiting.len();
        self.waiting.retain(|g| g.session != s);
        if self.waiting.len() < before {
            info!("ops: {s} ended before its character came: {} gift(s) not given", before - self.waiting.len());
        }
    }

    /// Check, apply and save `cmd` (module notes, steps 2-6).
    pub fn execute(&mut self, h: &mut impl Holdings, cmd: Command) -> Outcome {
        if let Some(e) = self.repeat(&cmd) {
            return e;
        }
        if let Err(why) = self.check(h, &cmd) {
            return Outcome::Refused(why);
        }
        let taken = apply(h, &cmd.plan, &cmd.how, &cmd.units);
        // The Lua scripts hear each player's change (`item_op`, §26.63).
        if super::scripting::on() {
            let mut by: BTreeMap<SessionId, Vec<(u32, i64)>> = BTreeMap::new();
            for ((h, f), n) in cmd.plan.net() {
                if let Holder::Player(s) = h {
                    by.entry(s).or_default().push((f, n));
                }
            }
            for (s, lines) in by {
                super::scripting::item_op(s, cmd.kind, lines);
            }
        }
        self.saving(h, cmd, taken)
    }

    /// A command whose change the game's own rules made already (an item used by
    /// `Game::consume`, a merchant's restock, a container given its loot preset): checked
    /// by the caller, applied by the rules; only its journal, its line and the rows of every
    /// holder it names (as they are now) go the operations' way (steps 2, 5 and 6). A plan
    /// with nothing in it may carry only the book's or the loose references' change.
    pub fn keep(&mut self, h: &mut impl Holdings, cmd: Command) -> Outcome {
        if let Some(e) = self.repeat(&cmd) {
            return e;
        }
        self.saving(h, cmd, BTreeMap::new())
    }

    /// Step 3 alone: whether `cmd` can be applied now (a refusal counted, logged and kept
    /// under its key).
    pub fn check(&mut self, h: &mut impl Holdings, cmd: &Command) -> Result<(), Refusal<Holder>> {
        let forms: BTreeSet<u32> = cmd.plan.takes().chain(cmd.plan.gives()).map(|(_, f, _)| f).collect();
        let unknown: BTreeSet<u32> = forms.into_iter().filter(|f| !h.known(*f)).collect();
        if let Err(why) = cmd.plan.check(|f| !unknown.contains(&f), |hd, f| h.inventory(*hd).map(|i| i64::from(i.free_count(FormId(f))))) {
            self.refused += 1;
            info!("ops: {}'s {} refused: {why}", cmd.who, cmd.kind);
            if let Some(k) = cmd.key {
                self.journal.record(k, Entry { state: State::Refused(why.to_string()), reply: None });
            }
            return Err(why);
        }
        Ok(())
    }

    /// Step 2: `cmd`'s key seen before.
    fn repeat(&self, cmd: &Command) -> Option<Outcome> {
        let e = cmd.key.and_then(|k| self.journal.get(&k))?;
        info!("ops: {} {} #{} heard again: {:?}, not made again", cmd.who, cmd.kind, cmd.key.map_or(0, |k| k.serial), e.state);
        Some(Outcome::Repeat(e.clone()))
    }

    /// Steps 5 and 6 of an applied command.
    fn saving(&mut self, h: &mut impl Holdings, cmd: Command, taken: BTreeMap<(Holder, u32), Vec<(Extra, i32)>>) -> Outcome {
        self.applied += 1;
        let mut named = cmd.plan.holders();
        named.extend(cmd.rows.iter().copied());
        let holders: Vec<(Holder, Option<String>)> = named.into_iter().map(|hd| (hd, h.owner(hd))).collect();
        let key = match cmd.key {
            Some(k) => format!("{:x}:{}:{}:{}:{}", self.run, k.session.slot(), k.session.generation, k.kind, k.serial),
            None => {
                self.next += 1;
                format!("{:x}:{}", self.run, self.next)
            }
        };
        // A drop's row takes the units the operation took (§26.41).
        let loose: Vec<Loose> = cmd
            .loose
            .into_iter()
            .map(|l| match l {
                Loose::Lies(mut row) => {
                    if let Some((e, _)) = taken.iter().find(|((_, f), _)| *f == row.form).and_then(|(_, g)| g.first()) {
                        row.condition = e.condition;
                        row.mods = e.mods;
                    }
                    Loose::Lies(row)
                }
                other => other,
            })
            .collect();
        let seq = self.next + self.applied;
        for id in cmd.stakes.iter().map(|s| &s.id).chain(&cmd.stakes_gone) {
            self.book.insert(id.clone(), seq);
        }
        let mut op = nvf_store::Operation { op: key, kind: cmd.kind.to_string(), who: cmd.who, detail: cmd.detail, stakes: cmd.stakes, stakes_gone: cmd.stakes_gone, ledger: cmd.ledger, scripts: cmd.scripts, ..Default::default() };
        fill(h, &mut op, &holders, &loose, false);
        let answer = h.commit(op.clone()).map(Mutex::new);
        let saved = answer.is_none();
        let reply = cmd.reply.and_then(|r| cmd.key.map(|k| (k.session, r)));
        if let Some(k) = cmd.key {
            self.journal.record(k, Entry { state: if saved { State::Saved } else { State::Applied }, reply: reply.as_ref().map(|r| r.1.clone()) });
        }
        if saved {
            // No database: applied is all there is; answered at the next poll.
            self.saved += 1;
        }
        self.pending.push(Pending { op, loose, seq, holders, key: cmd.key, reply, also: cmd.also, answer, tries: 1, again_at: None });
        Outcome::Done(taken)
    }

    /// Whether `key` is heard for the first time (a command that is no one operation: a
    /// player's intents, each taken by its own rules): kept so a copy heard again is not
    /// made again. In a journal of its own, so many players' frequent messages do not push
    /// the operations' keys out.
    pub fn first(&mut self, key: Key) -> bool {
        if self.heard.get(&key).is_some() {
            return false;
        }
        self.heard.record(key, ());
        true
    }

    /// Each frame (module notes): writes kept are marked saved and their answers sent
    /// (`send`, to a session `live` says is still the one in its slot); failed ones are
    /// tried again in time.
    pub fn poll(&mut self, h: &mut impl Holdings, live: impl Fn(SessionId) -> bool, mut send: impl FnMut(SessionId, Vec<u8>)) {
        let now = Instant::now();
        let mut keep = Vec::new();
        for mut p in std::mem::take(&mut self.pending) {
            // `None`: no answer yet.
            let result: Option<Result<(), Option<String>>> = match p.answer.as_mut() {
                // No database, or waiting to try again.
                None if p.again_at.is_none() => Some(Ok(())),
                None => Some(Err(None)),
                Some(rx) => match rx.get_mut().unwrap_or_else(|e| e.into_inner()).try_recv() {
                    Ok(Ok(_)) => Some(Ok(())),
                    Ok(Err(e)) => Some(Err(Some(e))),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err(Some("the database's thread is gone".into()))),
                },
            };
            let Some(result) = result else {
                keep.push(p);
                continue;
            };
            match result {
                Ok(()) => {
                    for id in p.op.stakes.iter().map(|s| &s.id).chain(&p.op.stakes_gone) {
                        if self.book.get(id) == Some(&p.seq) {
                            self.book.remove(id);
                        }
                    }
                    if p.answer.is_some() {
                        self.saved += 1;
                        if p.tries > 1 {
                            info!("ops: operation {} ({} of {}) kept at try {}", p.op.op, p.op.kind, p.op.who, p.tries);
                        }
                    }
                    if let Some(k) = p.key {
                        if let Some(e) = self.journal.get_mut(&k) {
                            e.state = State::Saved;
                        }
                    }
                    if let Some((s, bytes)) = p.reply.take() {
                        if live(s) {
                            send(s, bytes);
                        } else {
                            info!("ops: {} ({}) saved; {s} has gone, not told", p.op.kind, p.op.who);
                        }
                    }
                    for (s, bytes) in std::mem::take(&mut p.also) {
                        if live(s) {
                            send(s, bytes);
                        }
                    }
                }
                Err(why) => {
                    if let Some(e) = why {
                        self.failed += 1;
                        let wait = RETRY.saturating_mul(1 << p.tries.min(5)).min(RETRY_MAX);
                        warn!("ops: operation {} ({} of {}) not kept ({e}): tried again in {} s", p.op.op, p.op.kind, p.op.who, wait.as_secs());
                        p.answer = None;
                        p.again_at = Some(now + wait);
                        keep.push(p);
                        continue;
                    }
                    if p.again_at.is_some_and(|t| now < t) {
                        keep.push(p);
                        continue;
                    }
                    // Again, with the rows as they are now.
                    let mut op = nvf_store::Operation { containers: Vec::new(), characters: Vec::new(), loose: Vec::new(), loose_gone: Vec::new(), placed: Vec::new(), banks: Vec::new(), scripts: Vec::new(), ..p.op.clone() };
                    fill(h, &mut op, &p.holders, &p.loose, true);
                    let book = &self.book;
                    op.stakes.retain(|s| book.get(&s.id) == Some(&p.seq));
                    op.stakes_gone.retain(|id| book.get(id) == Some(&p.seq));
                    p.op = op.clone();
                    p.tries += 1;
                    p.again_at = None;
                    p.answer = h.commit(op).map(Mutex::new);
                    if p.answer.is_none() {
                        // The database is gone: nothing to keep it in.
                        continue;
                    }
                    keep.push(p);
                }
            }
        }
        self.pending = keep;
    }
}

/// `op`'s rows: every holder's as `h` holds them now (a player only while the same
/// character is in its slot), and its loose references' (on a try `again`, only what the
/// world still bears out: a drop that lies no more is not kept lying, a pickup's reference
/// lying again is not kept gone).
fn fill(h: &mut impl Holdings, op: &mut nvf_store::Operation, holders: &[(Holder, Option<String>)], loose: &[Loose], again: bool) {
    for l in loose {
        match l {
            Loose::Lies(row) if !again || h.lies(row.reference) => op.loose.push(row.clone()),
            Loose::Gone(r) if !again || !h.lies(*r) => op.loose_gone.push(*r),
            Loose::Taken(row) if !again || !h.lies(row.reference) => op.loose.push(nvf_store::LooseRow { lies: false, ..row.clone() }),
            _ => {}
        }
    }
    for (hd, name) in holders {
        let Some(name) = name else { continue };
        if h.owner(*hd).as_ref() != Some(name) {
            continue;
        }
        let placed = h.placed(*hd);
        let Some(inv) = h.inventory(*hd) else { continue };
        let rows = rows(inv);
        match hd {
            Holder::Player(_) => op.characters.push((name.clone(), rows)),
            Holder::Bank(a) => op.banks.push((*a, rows)),
            Holder::Vault(..) => op.vaults.push((name.clone(), rows)),
            Holder::Container(_) => {
                op.containers.push((name.clone(), rows));
                // A container the server made: its row with its items (§26.46).
                op.placed.extend(placed);
            }
        }
    }
}

/// At most `n` of `item` off `inv`, row by row: of each `(mods, condition, count)` the
/// units like it ([`How::Like`]'s rule). The groups taken. A barter's price is reckoned
/// on a copy of the inventory by this same taking (`trade`).
pub(in crate::online) fn take_rows(inv: &mut Inventory, item: FormId, n: i32, rows: &[UnitRow]) -> Vec<(Extra, i32)> {
    let mut out = Vec::new();
    let mut left = n;
    for &(mods, condition, k) in rows {
        let k = k.clamp(0, left);
        if k == 0 {
            continue;
        }
        let got = crate::online::server::characters::take_like(inv, item, k, mods, condition);
        left -= got.iter().map(|g| g.1).sum::<i32>();
        out.extend(got);
    }
    out
}

/// Apply a checked plan (module notes, step 4): every take, then every give. What is
/// taken goes to the gives of its form first, its units as they were (not worn); the rest
/// of a give is new units (a reward, a win).
fn apply(h: &mut impl Holdings, plan: &Plan<Holder>, how: &BTreeMap<(Holder, u32), How>, units: &UnitRows) -> BTreeMap<(Holder, u32), Vec<(Extra, i32)>> {
    let mut taken = BTreeMap::new();
    let mut pool: BTreeMap<u32, Vec<(Extra, i32)>> = BTreeMap::new();
    for (hd, form, n) in plan.takes() {
        let Some(inv) = h.inventory(*hd) else { continue };
        let n = n.min(i64::from(i32::MAX)) as i32;
        // Row by row first (a barter's units), then the rest as `how` says.
        let mut groups = take_rows(inv, FormId(form), n, units.get(&(*hd, form)).map_or(&[][..], |u| u.as_slice()));
        let left = n - groups.iter().map(|g| g.1).sum::<i32>();
        if left > 0 {
            groups.extend(match how.get(&(*hd, form)) {
                Some(How::Like { mods, condition }) => crate::online::server::characters::take_like(inv, FormId(form), left, *mods, *condition),
                _ => inv.take(FormId(form), left),
            });
        }
        let groups = fnv_sim::inventory::unequipped(groups);
        pool.entry(form).or_default().extend(groups.iter().copied());
        taken.insert((*hd, form), groups);
    }
    for (hd, form, n) in plan.gives() {
        let Some(inv) = h.inventory(*hd) else { continue };
        let mut left = n.min(i64::from(i32::MAX)) as i32;
        if let Some(How::As(extra)) = how.get(&(*hd, form)) {
            inv.add_extra(FormId(form), left, Extra { equipped: false, ..*extra });
            continue;
        }
        let units = pool.entry(form).or_default();
        while left > 0 && !units.is_empty() {
            let (extra, k) = units[0];
            let part = k.min(left);
            inv.add_extra(FormId(form), part, extra);
            left -= part;
            if part == k {
                units.remove(0);
            } else {
                units[0].1 -= part;
            }
        }
        if left > 0 {
            inv.add(FormId(form), left);
        }
    }
    taken
}

/// The server gives player `id` `items` of its own (a starting kit, an event's reward):
/// one operation, on its character at once and kept. Nothing given when it names nothing.
///
/// A player whose character is not here yet gets it once it is, when `wait` ([`give_waiting`]),
/// as one operation then. `actors`: the stand-ins ([`Live::actors_of`]).
pub(in crate::online) fn give_player(ops: &mut Ops, kept: &mut Kept, actors: BTreeMap<SessionId, Option<FormId>>, world: &mut fnv_sim::World<'_>, (id, wait): (SessionId, bool), kind: &'static str, items: &[(u32, i32)]) -> Outcome {
    let who = kept.name_of(id);
    let items: Vec<(u32, i32)> = items.iter().copied().filter(|&(f, n)| f != 0 && n > 0).collect();
    let mut plan = Plan::new();
    if let Ok(whole) = fnv_game::online::ops::normalize::<Holder>(&items) {
        for (f, n) in whole {
            plan.give(Holder::Player(id), f, n);
        }
    }
    if plan.is_empty() {
        return Outcome::Refused(Refusal::Nothing);
    }
    if wait && kept.character_of(id).is_none() {
        info!("ops: {who}'s {kind} waits for its character");
        ops.waiting.push(Gift { session: id, kind, items });
        return Outcome::Refused(Refusal::NoHolder(Holder::Player(id)));
    }
    let mut live = Live { world, kept, actors };
    let out = ops.execute(&mut live, Command::new(kind, &who, format!("{items:?}"), plan));
    if let Outcome::Refused(why) = &out {
        warn!("ops: {who}'s {kind} not given: {why}");
    }
    out
}

/// The server takes `items` from player `id` (a script's `p:take`): one operation, kept;
/// refused whole when it holds less of any.
pub(in crate::online) fn take_player(ops: &mut Ops, kept: &mut Kept, actors: BTreeMap<SessionId, Option<FormId>>, world: &mut fnv_sim::World<'_>, id: SessionId, kind: &'static str, items: &[(u32, i32)]) -> Outcome {
    let who = kept.name_of(id);
    let mut plan = Plan::new();
    match fnv_game::online::ops::normalize::<Holder>(items) {
        Ok(whole) => {
            for (f, n) in whole {
                plan.take(Holder::Player(id), f, n);
            }
        }
        Err(why) => return Outcome::Refused(why),
    }
    let mut live = Live { world, kept, actors };
    let out = ops.execute(&mut live, Command::new(kind, &who, format!("{items:?}"), plan));
    if let Outcome::Refused(why) = &out {
        info!("ops: {who}'s {kind} not taken: {why}");
    }
    out
}

/// The gifts whose players' characters came (each frame on the server): given, each one
/// operation; those of sessions no longer live are dropped.
fn give_waiting(ops: &mut Ops, kept: &mut Kept, actors: &BTreeMap<SessionId, Option<FormId>>, world: &mut fnv_sim::World<'_>, live: impl Fn(SessionId) -> bool) {
    for g in std::mem::take(&mut ops.waiting) {
        let id = g.session;
        if !live(g.session) {
            info!("ops: {} ended before its character came: its {} not given", g.session, g.kind);
        } else if kept.character_of(id).is_none() {
            ops.waiting.push(g);
        } else {
            give_player(ops, kept, actors.clone(), world, (id, false), g.kind, &g.items);
        }
    }
}

/// Each frame on the server, after the systems that make commands: writes kept, answers
/// sent, failed writes tried again ([`Ops::poll`]).
pub(in crate::online) fn ops_server(mut online_state: ResMut<crate::online::OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    if persist.ops.unsaved() == 0 && persist.ops.waiting() == 0 {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    let actors = Live::actors_of(&online_state.peers, &sessions);
    if persist.ops.waiting() > 0 {
        let sessions = &sessions;
        give_waiting(&mut persist.ops, &mut chars.characters, &actors, &mut sim.world, |s| sessions.current(s.slot()) == Some(s));
    }
    let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors };
    let sessions = &sessions;
    let link = online_state.link.as_ref();
    persist.ops.poll(&mut live, |s| sessions.current(s.slot()) == Some(s), |s, bytes| {
        if let Some(link) = link {
            link.send_reliable(Some(s.slot()), bytes);
        }
    });
}

#[cfg(test)]
mod tests {
    //! The owner's six checks of stage 4, on inventories and a database on disk.
    use super::*;
    use crate::online::server::loose::{self, LooseWorld};
    use fnv_game::online::ops::normalize;

    const CAPS: u32 = 0x0F;
    const STIMPAK: u32 = 0x0001_5169;
    const PISTOL: u32 = 0x0000_0E3D;
    const BOX: Holder = Holder::Container(FormId(0x0010_4C40));
    const A: Holder = Holder::Player(SessionId::new(1, 1));
    const B: Holder = Holder::Player(SessionId::new(2, 1));

    /// Inventories by holder, character names, and a real database.
    struct World {
        inv: BTreeMap<Holder, Inventory>,
        names: BTreeMap<SessionId, String>,
        store: Option<nvf_store::StoreThread>,
        /// Loose references by number (the world's snapshot is a copy of it).
        ground: loose::tests::Ground,
    }

    impl Holdings for World {
        fn inventory(&mut self, h: Holder) -> Option<&mut Inventory> {
            self.inv.get_mut(&h)
        }
        fn known(&self, form: u32) -> bool {
            [CAPS, STIMPAK, PISTOL].contains(&form)
        }
        fn owner(&self, h: Holder) -> Option<String> {
            match h {
                Holder::Player(id) => self.names.get(&id).cloned(),
                Holder::Container(c) => Some(crate::online::server::stash::owner(c.0)),
                Holder::Bank(a) => Some(a.to_string()),
                Holder::Vault(a, b) => Some(format!("{a}:{b}")),
            }
        }
        fn commit(&self, op: nvf_store::Operation) -> Option<Receiver<nvf_store::CommitAnswer>> {
            self.store.as_ref().map(|s| s.commit(op))
        }
        fn lies(&self, r: u32) -> bool {
            self.ground.0.get(&r).is_some_and(|g| g.lying)
        }
        fn placed(&self, _: Holder) -> Option<nvf_store::PlacedRow> {
            None
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nvf-ops-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("server.sqlite3")
    }

    /// Two players (A, B, their characters kept) and a box: A holds 100 caps and 2
    /// Stimpaks, B 50 caps, the box 1 pistol (half worn) and 10 caps.
    fn world(path: &std::path::Path) -> World {
        let mut store = nvf_store::Store::open(path).unwrap();
        let caps = |n| nvf_store::ItemRow { form: CAPS, count: n, ..Default::default() };
        for name in ["Arcade", "Boone"] {
            store.save_character(name, &nvf_store::CharacterRow { state: b"{}".to_vec(), items: vec![caps(1)], ..Default::default() }).unwrap();
        }
        let mut inv = BTreeMap::new();
        let mut a = Inventory::new();
        a.add(FormId(CAPS), 100);
        a.add(FormId(STIMPAK), 2);
        let mut b = Inventory::new();
        b.add(FormId(CAPS), 50);
        let mut bx = Inventory::new();
        bx.add_extra(FormId(PISTOL), 1, Extra { condition: Some(0.5), ..Default::default() });
        bx.add(FormId(CAPS), 10);
        inv.insert(A, a);
        inv.insert(B, b);
        inv.insert(BOX, bx);
        World { inv, names: BTreeMap::from([(SessionId::new(1, 1), "Arcade".into()), (SessionId::new(2, 1), "Boone".into())]), store: Some(nvf_store::StoreThread::spawn(store)), ground: loose::tests::Ground(BTreeMap::new(), 0xFF00_0100) }
    }

    fn session(slot: u8, generation: u32) -> SessionId {
        SessionId::new(slot, generation)
    }

    fn take(from: Holder, to: Holder, lines: &[(u32, i32)]) -> Result<Plan<Holder>, Refusal<Holder>> {
        let mut p = Plan::new();
        p.moving(from, to, &normalize(lines)?);
        Ok(p)
    }

    fn count(w: &World, h: Holder, f: u32) -> i32 {
        w.inv[&h].count(FormId(f))
    }

    /// The database's count of `f` for a container or a character.
    fn kept(path: &std::path::Path, h: Holder, f: u32) -> i32 {
        let s = nvf_store::Store::open(path).unwrap();
        let (kind, owner) = match h {
            A => (nvf_store::OWNER_CHARACTER, "Arcade".to_string()),
            Holder::Player(_) => (nvf_store::OWNER_CHARACTER, "Boone".to_string()),
            Holder::Container(c) => (nvf_store::OWNER_CONTAINER, crate::online::server::stash::owner(c.0)),
            Holder::Bank(a) => (nvf_store::OWNER_BANK, a.to_string()),
            Holder::Vault(a, b) => (nvf_store::OWNER_VAULT, format!("{a}:{b}")),
        };
        s.items_of(kind, &owner).unwrap().iter().filter(|r| r.form == f).map(|r| r.count).sum()
    }

    /// Poll until every write is kept (or `tries` frames), the answers sent collected.
    fn settle(ops: &mut Ops, w: &mut World, live: impl Fn(SessionId) -> bool + Copy) -> Vec<(SessionId, Vec<u8>)> {
        let mut sent = Vec::new();
        for _ in 0..500 {
            ops.poll(w, live, |s, b| sent.push((s, b)));
            if ops.unsaved() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        sent
    }

    /// Check 1: Items that do not exist: a form that is no item, a holder that is not there,
    /// and more than is held are refused, and nothing changes in the world or the base.
    #[test]
    fn items_that_do_not_exist_are_refused_and_nothing_changes() {
        let path = temp("unknown");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let before = w.inv.clone();
        for plan in [take(A, BOX, &[(0x00AB_CDEF, 1)]).unwrap(), take(A, Holder::Container(FormId(0xFF00_0001)), &[(CAPS, 1)]).unwrap(), take(BOX, A, &[(STIMPAK, 1)]).unwrap()] {
            assert!(matches!(ops.execute(&mut w, Command::new("put", "Arcade", String::new(), plan)), Outcome::Refused(_)));
        }
        assert_eq!(w.inv, before);
        assert!(take(A, BOX, &[(CAPS, 0)]).is_err(), "a line of nothing is refused before any plan");
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((ops.applied, ops.refused), (0, 3));
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 0);
        assert_eq!(kept(&path, A, CAPS), 1, "the character as it was kept");
    }

    /// Check 2: A trade's lines that repeat are one total: 2 lines of 2 Stimpaks from a player
    /// that holds 2 are refused whole; 2 lines of 1 are taken as 2.
    #[test]
    fn repeated_lines_are_one_total() {
        let path = temp("lines");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let sell = |lines: &[(u32, i32)]| {
            let mut p = take(A, BOX, lines).unwrap();
            p.take(BOX, CAPS, 10).give(A, CAPS, 10);
            p
        };
        let o = ops.execute(&mut w, Command::new("barter", "Arcade", String::new(), sell(&[(STIMPAK, 2), (STIMPAK, 2)])));
        assert!(matches!(o, Outcome::Refused(Refusal::Short { wanted: 4, held: 2, .. })), "{o:?}");
        assert_eq!((count(&w, A, STIMPAK), count(&w, BOX, STIMPAK), count(&w, A, CAPS)), (2, 0, 100));
        assert!(ops.execute(&mut w, Command::new("barter", "Arcade", String::new(), sell(&[(STIMPAK, 1), (STIMPAK, 1)]))).done());
        assert_eq!((count(&w, A, STIMPAK), count(&w, BOX, STIMPAK), count(&w, A, CAPS), count(&w, BOX, CAPS)), (0, 2, 110, 0));
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((kept(&path, A, STIMPAK), kept(&path, BOX, STIMPAK), kept(&path, A, CAPS), kept(&path, BOX, CAPS)), (0, 2, 110, 0));
    }

    /// Check 3: Two players take the last item: one has it, the other is refused; the world and
    /// the database hold one pistol, its condition kept.
    #[test]
    fn two_players_take_the_last_item() {
        let path = temp("last");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let a = ops.execute(&mut w, Command::new("take", "Arcade", String::new(), take(BOX, A, &[(PISTOL, 1)]).unwrap()));
        let b = ops.execute(&mut w, Command::new("take", "Boone", String::new(), take(BOX, B, &[(PISTOL, 1)]).unwrap()));
        assert!(a.done());
        assert!(matches!(b, Outcome::Refused(Refusal::Short { held: 0, .. })));
        assert_eq!((count(&w, A, PISTOL), count(&w, B, PISTOL), count(&w, BOX, PISTOL)), (1, 0, 0));
        assert_eq!(w.inv[&A].groups().find(|g| g.0 .0 == PISTOL).map(|g| g.1.condition), Some(Some(0.5)), "its condition moves with it");
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((kept(&path, A, PISTOL), kept(&path, B, PISTOL), kept(&path, BOX, PISTOL)), (1, 0, 0));
        let s = nvf_store::Store::open(&path).unwrap();
        assert_eq!(s.items_of(nvf_store::OWNER_CHARACTER, "Arcade").unwrap().iter().find(|r| r.form == PISTOL).and_then(|r| r.condition), Some(0.5));
        assert_eq!(s.operations().unwrap().len(), 1);
    }

    /// Check 4: The same command again (its session and number): answered as the first, never
    /// applied again; a new number is a new command.
    #[test]
    fn a_command_heard_again_is_not_made_again() {
        let path = temp("again");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let key = Key { session: session(1, 7), kind: "barter", serial: 3 };
        let buy = || {
            let mut p = take(A, BOX, &[(CAPS, 10)]).unwrap();
            p.take(BOX, PISTOL, 1).give(A, PISTOL, 1);
            p
        };
        let first = Command::new("barter", "Arcade", String::new(), buy()).keyed(Some(key)).reply(b"done 3".to_vec());
        assert!(ops.execute(&mut w, first).done());
        let sent = settle(&mut ops, &mut w, |_| true);
        assert_eq!(sent, vec![(key.session, b"done 3".to_vec())], "answered once saved");
        // The box gets its pistol back from elsewhere; the same barter heard again takes
        // nothing.
        w.inv.get_mut(&BOX).unwrap().add(FormId(PISTOL), 1);
        let again = ops.execute(&mut w, Command::new("barter", "Arcade", String::new(), buy()).keyed(Some(key)).reply(b"done 3".to_vec()));
        assert!(matches!(&again, Outcome::Repeat(Entry { state: State::Saved, reply: Some(r) }) if r == b"done 3"), "{again:?}");
        assert_eq!((count(&w, A, CAPS), count(&w, A, PISTOL), count(&w, BOX, PISTOL)), (90, 1, 1));
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((kept(&path, A, CAPS), kept(&path, A, PISTOL)), (90, 1));
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 1);
        // Another session's number 3 is its own.
        assert!(ops.execute(&mut w, Command::new("barter", "Arcade", String::new(), buy()).keyed(Some(Key { session: session(1, 8), ..key }))).done());
    }

    /// Check 5: A player gone before its answer: the operation stands in the world and the
    /// database, and its answer goes to nobody (not to a new player in its slot).
    #[test]
    fn a_player_gone_before_its_answer_keeps_the_operation() {
        let path = temp("gone");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let key = Key { session: session(1, 4), kind: "barter", serial: 1 };
        let mut p = take(A, BOX, &[(STIMPAK, 2)]).unwrap();
        p.take(BOX, CAPS, 10).give(A, CAPS, 10);
        assert!(ops.execute(&mut w, Command::new("barter", "Arcade", String::new(), p).keyed(Some(key)).reply(b"done".to_vec())).done());
        // Gone at once: its session closed, a new one in slot 1.
        ops.forget(key.session);
        let sent = settle(&mut ops, &mut w, |s| s == session(1, 5));
        assert!(sent.is_empty(), "nobody is told");
        assert_eq!((count(&w, A, STIMPAK), count(&w, BOX, STIMPAK), count(&w, A, CAPS)), (0, 2, 110));
        assert_eq!((kept(&path, A, STIMPAK), kept(&path, BOX, STIMPAK), kept(&path, A, CAPS), kept(&path, BOX, CAPS)), (0, 2, 110, 0));
    }

    /// Check 6: The database fails to write: the operation stands in the world, is not told
    /// saved, and is kept (once, as the world is then) when the database writes again.
    #[test]
    fn a_failed_write_is_kept_once_the_database_writes_again() {
        let path = temp("fail");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let side = rusqlite_side(&path);
        side.execute_batch("CREATE TRIGGER no_ops BEFORE INSERT ON operations BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        let key = Key { session: session(2, 1), kind: "barter", serial: 9 };
        let mut p = take(B, BOX, &[(CAPS, 50)]).unwrap();
        p.take(BOX, PISTOL, 1).give(B, PISTOL, 1);
        assert!(ops.execute(&mut w, Command::new("barter", "Boone", String::new(), p).keyed(Some(key)).reply(b"done 9".to_vec())).done());
        let mut sent = Vec::new();
        for _ in 0..200 {
            ops.poll(&mut w, |_| true, |s, b| sent.push((s, b)));
            if ops.failed > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(ops.failed, 1);
        assert!(sent.is_empty(), "not told before it is saved");
        assert!(matches!(ops.seen(&key), Some(Entry { state: State::Applied, .. })));
        assert_eq!((count(&w, B, PISTOL), count(&w, B, CAPS), count(&w, BOX, CAPS)), (1, 0, 60), "the world keeps it");
        assert_eq!((kept(&path, B, PISTOL), kept(&path, B, CAPS)), (0, 1), "the database has none of it");
        // Heard again meanwhile: not made again.
        assert!(matches!(ops.execute(&mut w, Command::new("barter", "Boone", String::new(), Plan::new()).keyed(Some(key))), Outcome::Repeat(_)));
        // The player spends a cap meanwhile; the database writes again.
        w.inv.get_mut(&BOX).unwrap().remove(FormId(CAPS), 5);
        side.execute_batch("DROP TRIGGER no_ops;").unwrap();
        // Its try again is due after RETRY doubled.
        let until = Instant::now() + RETRY_MAX;
        while ops.unsaved() > 0 && Instant::now() < until {
            ops.poll(&mut w, |_| true, |s, b| sent.push((s, b)));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(sent, vec![(key.session, b"done 9".to_vec())]);
        assert!(matches!(ops.seen(&key), Some(Entry { state: State::Saved, .. })));
        assert_eq!((kept(&path, B, PISTOL), kept(&path, B, CAPS), kept(&path, BOX, CAPS), kept(&path, BOX, PISTOL)), (1, 0, 55, 0), "kept as the world is now");
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 1);
    }

    /// A container's view waits while an operation that wrote it is unsaved (§26.55).
    #[test]
    fn a_containers_view_waits_while_its_operation_is_unsaved() {
        let path = temp("view-waits");
        let mut w = world(&path);
        let mut ops = Ops::default();
        assert!(ops.keep(&mut w, Command::new("seed", "Arcade", String::new(), Plan::new()).rows_of(A)).done());
        settle(&mut ops, &mut w, |_| true);
        assert!(ops.unsaved_containers().is_empty());
        assert!(ops.execute(&mut w, Command::new("put", "Arcade", String::new(), take(A, BOX, &[(STIMPAK, 1)]).unwrap())).done());
        assert!(ops.unsaved_containers().contains(&0x0010_4C40), "the box's view waits for the put");
        settle(&mut ops, &mut w, |_| true);
        assert!(ops.unsaved_containers().is_empty(), "kept: its view goes");
    }

    /// A snapshot made while an operation's write failed (§26.54): it waits for the write
    /// and goes to the database only after it. Were it kept before, a crash would start
    /// the world from it (the box with the 2 Stimpaks put in) with the character's rows
    /// from before the put (the 2 Stimpaks still on it): 4 where there were 2. Held, a
    /// crash before the write starts from the snapshot before (the box without them) and
    /// the character with them: 2; after the write, the rows of both: 2.
    #[test]
    fn a_snapshot_waits_for_the_operations_made_before_it() {
        let path = temp("hold");
        let mut w = world(&path);
        let mut ops = Ops::default();
        // A's rows as its world: 100 caps, 2 Stimpaks; the box has no rows (as the plugins).
        assert!(ops.keep(&mut w, Command::new("seed", "Arcade", String::new(), Plan::new()).rows_of(A)).done());
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((kept(&path, A, STIMPAK), kept(&path, BOX, STIMPAK)), (2, 0));
        let side = rusqlite_side(&path);
        side.execute_batch("CREATE TRIGGER no_ops BEFORE INSERT ON operations BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        assert!(ops.execute(&mut w, Command::new("put", "Arcade", String::new(), take(A, BOX, &[(STIMPAK, 2)]).unwrap())).done());
        for _ in 0..200 {
            ops.poll(&mut w, |_| true, |_, _| {});
            if ops.failed > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((count(&w, A, STIMPAK), count(&w, BOX, STIMPAK), ops.failed), (0, 2, 1));
        // The snapshot is made now: the box with the 2 in it.
        let mut snaps = crate::online::snapshot::Snapshots::default();
        let rev = crate::online::server::revisions::snapshot_asked();
        snaps.made(count(&w, BOX, STIMPAK).to_le_bytes().to_vec(), rev, ops.unsaved_keys());
        let keep = |snaps: &mut crate::online::snapshot::Snapshots, ops: &Ops| {
            if let Some((bytes, rev)) = snaps.release(&ops.unsaved_keys()) {
                nvf_store::Store::open(&path).unwrap().save_world(&bytes, rev).unwrap();
            }
        };
        keep(&mut snaps, &ops);
        assert!(snaps.holding());
        // A crash now: the database has no snapshot holding the put, and A's 2 rows.
        let box_after_crash = |path: &std::path::Path| {
            let s = nvf_store::Store::open(path).unwrap();
            let rows = s.items_of(nvf_store::OWNER_CONTAINER, &crate::online::server::stash::owner(0x0010_4C40)).unwrap();
            match (rows.is_empty(), s.newest_world().unwrap()) {
                (false, _) => rows.iter().filter(|r| r.form == STIMPAK).map(|r| r.count).sum(),
                (true, Some(b)) => i32::from_le_bytes(b[..4].try_into().unwrap()),
                (true, None) => 0,
            }
        };
        assert_eq!(kept(&path, A, STIMPAK) + box_after_crash(&path), 2, "no Stimpak made by a crash while the write fails");
        // The write goes through: the snapshot after it.
        side.execute_batch("DROP TRIGGER no_ops;").unwrap();
        let until = Instant::now() + RETRY_MAX;
        while snaps.holding() && Instant::now() < until {
            ops.poll(&mut w, |_| true, |_, _| {});
            keep(&mut snaps, &ops);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!snaps.holding());
        assert_eq!((kept(&path, A, STIMPAK), box_after_crash(&path)), (0, 2), "a crash now: both sides kept, once");
        assert_eq!(nvf_store::Store::open(&path).unwrap().newest_world_rev().unwrap(), Some(rev));
    }

    /// The server starts on `w`'s world as its snapshot left it (§26.45): the loose
    /// references brought to the database's rows, and the rows kept as the start leaves
    /// them.
    fn start(path: &std::path::Path, w: &mut World) -> loose::Restored {
        let mut s = nvf_store::Store::open(path).unwrap();
        let rows = s.loose().unwrap();
        let seeded = s.meta(nvf_store::META_LOOSE_SEEDED).unwrap().is_some();
        let out = loose::restore(&mut w.ground, &rows, seeded);
        s.set_loose(&out.put, &out.gone, true).unwrap();
        out
    }

    /// How many units of `f` lie loose in `w`.
    fn lying(w: &World, f: u32) -> i32 {
        w.ground.0.values().filter(|g| g.lying && g.row.form == f).map(|g| g.row.count).sum()
    }

    /// A drop and a pickup, each followed by a crash before the next world snapshot: after
    /// the restart the item is in one place, once (owner's check of item 1, §26.45).
    #[test]
    fn a_drop_and_a_pickup_survive_a_crash_in_one_place() {
        let path = temp("loose");
        let mut w = world(&path);
        let mut ops = Ops::default();
        start(&path, &mut w);
        let snapshot = w.ground.clone();
        // A drops one of its 2 Stimpaks: the reference made, then the operation.
        let row = nvf_store::LooseRow { reference: 0xFF00_0042, lies: true, form: STIMPAK, count: 1, cell: 0x0001_0D0A, pos: [10.0, 20.0, 30.0], ..Default::default() };
        let made = w.ground.place(&row, true).unwrap();
        let mut plan = Plan::new();
        plan.take(A, STIMPAK, 1);
        assert!(ops.execute(&mut w, Command::new("drop", "Arcade", String::new(), plan).loose(Loose::Lies(nvf_store::LooseRow { reference: made, ..row.clone() }))).done());
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((count(&w, A, STIMPAK), lying(&w, STIMPAK)), (1, 1));
        // The server falls: its world is the snapshot before the drop; it starts again.
        w.ground = snapshot;
        let out = start(&path, &mut w);
        assert_eq!(out.placed, 1, "{out:?}");
        assert_eq!((kept(&path, A, STIMPAK), lying(&w, STIMPAK)), (1, 1), "on the ground once, not on the character");
        // A snapshot with it lying, and a fall with nothing done since: still once.
        let snapshot = w.ground.clone();
        w.ground = snapshot.clone();
        let out = start(&path, &mut w);
        assert_eq!((out.kept, out.placed, lying(&w, STIMPAK)), (1, 0, 1), "not twice: the snapshot has it already");
        // A picks it up: the operation, then the reference goes; the server falls again.
        let mut plan = Plan::new();
        plan.give(A, STIMPAK, 1);
        assert!(ops.execute(&mut w, Command::new("pickup", "Arcade", String::new(), plan).loose(Loose::Gone(made))).done());
        w.ground.remove(made);
        settle(&mut ops, &mut w, |_| true);
        w.ground = snapshot;
        assert_eq!(lying(&w, STIMPAK), 1, "the snapshot has it lying");
        let out = start(&path, &mut w);
        assert_eq!(out.picked, 1, "{out:?}");
        assert_eq!((kept(&path, A, STIMPAK), lying(&w, STIMPAK)), (2, 0), "on the character once, not on the ground");
        assert_eq!(nvf_store::Store::open(&path).unwrap().loose().unwrap(), Vec::new());
    }

    /// A stake up when the server falls: given back once at the next start, never twice;
    /// a stake won is not given back (owner's check of item 2, §26.45).
    #[test]
    fn a_stake_up_at_a_fall_is_given_back_once() {
        let path = temp("stake");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let total = |path: &std::path::Path| kept(path, A, CAPS);
        // A puts 40 caps up: off the character and into the book, one operation.
        let stake = nvf_store::StakeRow { id: "r:1".into(), character: "Arcade".into(), form: CAPS, count: 40, detail: "caravan".into() };
        let mut plan = Plan::new();
        plan.take(A, CAPS, 40);
        assert!(ops.execute(&mut w, Command::new("stake", "Arcade", String::new(), plan).book(vec![stake.clone()], Vec::new())).done());
        settle(&mut ops, &mut w, |_| true);
        assert_eq!(total(&path), 60);
        // The server falls with the game open; it starts twice.
        drop(w);
        for _ in 0..2 {
            let back = nvf_store::Store::open(&path).unwrap().return_stakes().unwrap();
            assert!(back.len() <= 1);
            assert_eq!(total(&path), 100, "the 40 back, once");
        }
        // A stake won: out of the book with the win, nothing given back after (the
        // character kept anew with its 100 caps).
        let mut w = world(&path);
        let mut plan = Plan::new();
        plan.take(A, CAPS, 40);
        assert!(ops.execute(&mut w, Command::new("stake", "Arcade", String::new(), plan).book(vec![stake.clone()], Vec::new())).done());
        let mut plan = Plan::new();
        plan.give(A, CAPS, 80);
        assert!(ops.execute(&mut w, Command::new("win", "Arcade", String::new(), plan).book(Vec::new(), vec![stake.id.clone()])).done());
        settle(&mut ops, &mut w, |_| true);
        assert_eq!(total(&path), 140);
        drop(w);
        assert_eq!(nvf_store::Store::open(&path).unwrap().return_stakes().unwrap(), Vec::new());
        assert_eq!(total(&path), 140, "not given back: it was won");
    }

    /// An item used, its message heard twice (item 3, §26.45): taken once, kept at once;
    /// the copy takes nothing (it neither heals twice nor spends twice). As
    /// `characters::server_holdings` does it: the message's key first, the use by its
    /// rules (here the stand-in's count), then the operation that keeps it.
    #[test]
    fn an_item_used_twice_by_one_message_is_used_once() {
        let path = temp("use");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let key = Key { session: session(1, 3), kind: "intents", serial: 12 };
        let mut used = 0;
        for _ in 0..2 {
            if !ops.first(key) {
                continue;
            }
            let inv = w.inventory(A).unwrap();
            assert!(crate::online::server::holdings::apply(inv, nvf_net::net::intent::USE, STIMPAK, 1).is_ok());
            used += 1;
            ops.keep(&mut w, Command::new("use", "Arcade", String::new(), Plan::new()).rows_of(A));
        }
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((used, count(&w, A, STIMPAK), kept(&path, A, STIMPAK)), (1, 1, 1), "one Stimpak used, in the world and the database");
        // The next message is its own.
        assert!(ops.first(Key { serial: 13, ..key }));
        // Another session's number 12 is its own too.
        assert!(ops.first(Key { session: session(1, 4), ..key }));
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 1);
    }

    /// A game master's give (item 3): one operation on the character, kept at once (a fall
    /// before the character's next save loses nothing); what is not an item, or no count,
    /// gives nothing.
    #[test]
    fn a_game_masters_give_is_kept_at_once() {
        let path = temp("give");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let give = |form: u32, n: i64| {
            let mut p = Plan::new();
            p.give(B, form, n);
            Command::new("gm give", "Boone", String::new(), p)
        };
        assert!(ops.execute(&mut w, give(PISTOL, 2)).done());
        assert!(matches!(ops.execute(&mut w, give(0x00AB_CDEF, 1)), Outcome::Refused(Refusal::Unknown { .. })));
        assert!(matches!(ops.execute(&mut w, give(PISTOL, 0)), Outcome::Refused(Refusal::Nothing)));
        settle(&mut ops, &mut w, |_| true);
        drop(w);
        assert_eq!(kept(&path, B, PISTOL), 2, "in the database without the character's save");
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 1);
    }

    /// A dead player's things go to its body as one operation; two players then take the
    /// last of them at once (item 3, loot): one has it, the other is refused, once in the
    /// world and the database.
    #[test]
    fn two_players_take_the_last_item_from_a_body() {
        let path = temp("body");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let body = Holder::Container(FormId(0xFF00_0077));
        w.inv.insert(body, Inventory::new());
        let mut died = Plan::new();
        died.moving(A, body, &BTreeMap::from([(STIMPAK, 2)]));
        assert!(ops.execute(&mut w, Command::new("died", "Arcade", String::new(), died)).done());
        assert!(ops.execute(&mut w, Command::new("take", "Boone", String::new(), take(body, B, &[(STIMPAK, 1)]).unwrap())).done());
        let a = ops.execute(&mut w, Command::new("take", "Boone", String::new(), take(body, B, &[(STIMPAK, 1)]).unwrap()));
        let b = ops.execute(&mut w, Command::new("take", "Arcade", String::new(), take(body, A, &[(STIMPAK, 1)]).unwrap()));
        assert!(a.done());
        assert!(matches!(b, Outcome::Refused(Refusal::Short { held: 0, .. })));
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((count(&w, A, STIMPAK), count(&w, B, STIMPAK), count(&w, body, STIMPAK)), (0, 2, 0));
        assert_eq!((kept(&path, A, STIMPAK), kept(&path, B, STIMPAK), kept(&path, body, STIMPAK)), (0, 2, 0));
    }

    /// A hit and a respawn on the operations' path: only from a live session; counted
    /// applied or refused by kind (item 3).
    #[test]
    fn a_command_of_no_items_needs_its_session() {
        let mut ops = Ops::default();
        assert!(ops.begin(None, "hit").is_err());
        let a = ops.begin(Some(session(2, 1)), "hit").unwrap();
        ops.done(a);
        let r = ops.begin(Some(session(2, 1)), "respawn").unwrap();
        ops.refuse(r);
        assert_eq!(ops.acts().get("hit"), Some(&(1, 1)));
        assert_eq!(ops.acts().get("respawn"), Some(&(0, 1)));
    }

    /// A second connection to the test's database file, as another program would open it.
    fn rusqlite_side(path: &std::path::Path) -> nvf_store::Connection {
        nvf_store::Connection::open(path).unwrap()
    }

    /// A player's numbered command heard again as the handlers take it (§26.46): the
    /// number first ([`Ops::replay`]); new, `make` it and keep its answer.
    fn heard(ops: &mut Ops, w: &mut World, key: Key, make: impl FnOnce(&mut Ops, &mut World) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
        match ops.replay(Some(key)) {
            Some(again) => again,
            None => make(ops, w),
        }
    }

    /// A container's take and put, each heard twice (§26.46): made once, and the copy
    /// answered as the first: nothing for one that came off whole, the same refusal for
    /// one that came short (never a refusal the first did not get, which would make the
    /// player's game undo a move the server made).
    #[test]
    fn a_take_or_a_put_heard_again_is_answered_as_the_first() {
        use crate::online::server::stash::stash_move;
        let path = temp("stash-again");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let s = session(1, 2);
        let take = |serial: u32, item: u32, count: i32| {
            move |ops: &mut Ops, w: &mut World| stash_move(ops, w, Some(Key { session: s, kind: "stash", serial }), "Arcade", (session(1, 1), false), (BOX, 0x0010_4C40, item, count), Ok(())).1
        };
        let put = |serial: u32, item: u32, count: i32| {
            move |ops: &mut Ops, w: &mut World| stash_move(ops, w, Some(Key { session: s, kind: "stash", serial }), "Arcade", (session(1, 1), true), (BOX, 0x0010_4C40, item, count), Ok(())).1
        };
        let key = |serial| Key { session: s, kind: "stash", serial };
        // The pistol taken whole: no answer, twice.
        for _ in 0..2 {
            assert_eq!(heard(&mut ops, &mut w, key(1), take(1, PISTOL, 1)), None);
        }
        assert_eq!((count(&w, A, PISTOL), count(&w, BOX, PISTOL)), (1, 0));
        // 15 caps asked, 10 there: 10 taken, 5 refused; the copy gets the same 5.
        let first = heard(&mut ops, &mut w, key(2), take(2, CAPS, 15));
        let want = nvf_net::repl::pack_stash(&nvf_net::repl::Stash::Refused { container: 0x0010_4C40, item: CAPS, count: 5, put: false, gone: true });
        assert_eq!(first.as_deref(), Some(&want[..]));
        w.inv.get_mut(&BOX).unwrap().add(FormId(CAPS), 7);
        assert_eq!(heard(&mut ops, &mut w, key(2), take(2, CAPS, 15)).as_deref(), Some(&want[..]), "the same refusal");
        assert_eq!((count(&w, A, CAPS), count(&w, BOX, CAPS)), (110, 7), "taken once");
        // 2 Stimpaks put, heard twice: put once.
        for _ in 0..2 {
            assert_eq!(heard(&mut ops, &mut w, key(3), put(3, STIMPAK, 2)), None);
        }
        assert_eq!((count(&w, A, STIMPAK), count(&w, BOX, STIMPAK)), (0, 2));
        // Out of reach: refused, and the copy refused the same without a check.
        let far = |ops: &mut Ops, w: &mut World| stash_move(ops, w, Some(key(4)), "Arcade", (session(1, 1), false), (BOX, 0x0010_4C40, STIMPAK, 1), Err("out of reach".into())).1;
        let refused = heard(&mut ops, &mut w, key(4), far);
        assert!(refused.is_some());
        assert_eq!(heard(&mut ops, &mut w, key(4), |_, _| panic!("made again")), refused);
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((kept(&path, A, PISTOL), kept(&path, A, CAPS), kept(&path, A, STIMPAK), kept(&path, BOX, STIMPAK)), (1, 110, 0, 2), "the database as the world");
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 3, "three operations, none twice");
    }

    /// Stage 5 (§26.47): two players act on one container in one frame (no answer of the
    /// database between them): the first takes what it asked, the second what is left and
    /// is refused the rest; nothing is made twice and the database ends as the world.
    #[test]
    fn two_actions_on_one_container_in_one_frame() {
        use crate::online::server::stash::stash_move;
        let path = temp("one-frame");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let (a, b) = (session(1, 1), session(2, 1));
        let first = stash_move(&mut ops, &mut w, Some(Key { session: a, kind: "stash", serial: 1 }), "Arcade", (session(1, 1), false), (BOX, 0x0010_4C40, CAPS, 6), Ok(()));
        let second = stash_move(&mut ops, &mut w, Some(Key { session: b, kind: "stash", serial: 1 }), "Boone", (session(2, 1), false), (BOX, 0x0010_4C40, CAPS, 6), Ok(()));
        assert_eq!((first.0, second.0), (6, 4), "the first takes 6, the second what is left");
        assert!(first.1.is_none() && second.1.is_some(), "the second is told of the 2 it did not get");
        assert_eq!((count(&w, A, CAPS), count(&w, B, CAPS), count(&w, BOX, CAPS)), (106, 54, 0));
        // The pistol: one takes it, the other's take in the same frame is refused whole.
        let p1 = stash_move(&mut ops, &mut w, Some(Key { session: b, kind: "stash", serial: 2 }), "Boone", (session(2, 1), false), (BOX, 0x0010_4C40, PISTOL, 1), Ok(()));
        let p2 = stash_move(&mut ops, &mut w, Some(Key { session: a, kind: "stash", serial: 2 }), "Arcade", (session(1, 1), false), (BOX, 0x0010_4C40, PISTOL, 1), Ok(()));
        assert_eq!((p1.0, p2.0), (1, 0));
        assert_eq!((count(&w, A, PISTOL), count(&w, B, PISTOL), count(&w, BOX, PISTOL)), (0, 1, 0));
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((kept(&path, A, CAPS), kept(&path, B, CAPS), kept(&path, BOX, CAPS), kept(&path, B, PISTOL)), (106, 54, 0, 1), "the database as the world");
        assert_eq!(nvf_store::Store::open(&path).unwrap().operations().unwrap().len(), 3, "three moves made, the refused one none");
    }

    /// Stage 5 (§26.47): the same players' commands, heard at the same moments, end the same
    /// whether the server runs 30 frames a second or 5 (`--tick-hz`): a frame takes what
    /// came since the last in the order it came, and the database's answers are taken at
    /// each frame's start (the persisted phase), so how many come in one frame changes
    /// nothing but when the answers go.
    #[test]
    fn the_same_commands_end_the_same_at_30_and_5_frames_a_second() {
        use crate::online::server::stash::stash_move;
        // (when heard, slot, serial, put, item, count)
        let heard: [(f32, u8, u32, bool, u32, i32); 8] = [
            (0.010, 1, 1, false, CAPS, 4),
            (0.020, 2, 1, false, CAPS, 4),
            (0.050, 1, 2, true, STIMPAK, 2),
            (0.070, 2, 2, false, CAPS, 3),
            (0.120, 1, 3, false, PISTOL, 1),
            (0.130, 2, 3, false, PISTOL, 1),
            (0.250, 1, 3, false, PISTOL, 1),
            (0.260, 2, 4, false, STIMPAK, 1),
        ];
        let run = |hz: f32| {
            let path = temp(&format!("hz-{hz}"));
            let mut w = world(&path);
            let mut ops = Ops::default();
            let mut answers: Vec<(u8, u32, Option<Vec<u8>>)> = Vec::new();
            let mut next = 0;
            let mut frame = 0u32;
            while next < heard.len() || ops.unsaved() > 0 {
                frame += 1;
                let now = frame as f32 / hz;
                ops.poll(&mut w, |_| true, |_, _| {});
                while next < heard.len() && heard[next].0 <= now {
                    let (_, slot, serial, put, item, n) = heard[next];
                    let key = Key { session: session(slot, 1), kind: "stash", serial };
                    let who = if slot == 1 { "Arcade" } else { "Boone" };
                    let reply = match ops.replay(Some(key)) {
                        Some(again) => again,
                        None => stash_move(&mut ops, &mut w, Some(key), who, (session(slot, 1), put), (BOX, 0x0010_4C40, item, n), Ok(())).1,
                    };
                    answers.push((slot, serial, reply));
                    next += 1;
                }
                std::thread::sleep(Duration::from_millis(2));
                assert!(frame < 5000, "the writes never came back");
            }
            let held: Vec<i32> = [A, B, BOX].iter().flat_map(|h| [CAPS, STIMPAK, PISTOL].map(|f| count(&w, *h, f))).collect();
            let base: Vec<i32> = [A, B, BOX].iter().flat_map(|h| [CAPS, STIMPAK, PISTOL].map(|f| kept(&path, *h, f))).collect();
            (held, base, answers)
        };
        let (fast, slow) = (run(30.0), run(5.0));
        assert_eq!(fast.0, fast.1, "at 30: the database as the world");
        assert_eq!(fast, slow, "30 and 5 frames a second end the same");
    }

    /// A drop and a pickup, each heard twice (§26.46): one operation each, one row; the
    /// copy of the drop gets the same reference's number, the copy of the pickup nothing.
    #[test]
    fn a_drop_or_a_pickup_heard_again_is_answered_as_the_first() {
        use nvf_net::repl::{pack_loose, Loose as Wire};
        let path = temp("loose-again");
        let mut w = world(&path);
        let mut ops = Ops::default();
        let s = session(1, 9);
        let row = nvf_store::LooseRow { reference: 0, lies: true, form: STIMPAK, count: 1, cell: 0x0001_0D0A, pos: [1.0, 2.0, 3.0], ..Default::default() };
        let mut made = Vec::new();
        let drop = Key { session: s, kind: "drop", serial: 1 };
        for _ in 0..2 {
            let answer = heard(&mut ops, &mut w, drop, |ops, w| {
                let r = w.ground.place(&row, false).unwrap();
                made.push(r);
                let mut plan = Plan::new();
                plan.take(A, STIMPAK, 1);
                assert!(ops.execute(w, Command::new("drop", "Arcade", String::new(), plan).keyed(Some(drop)).loose(Loose::Lies(nvf_store::LooseRow { reference: r, ..row.clone() }))).done());
                let bytes = pack_loose(&Wire::Made { local: 0xFF80_0001, host: r });
                ops.answered(Some(drop), "", Some(bytes.clone()));
                Some(bytes)
            });
            assert_eq!(answer, Some(pack_loose(&Wire::Made { local: 0xFF80_0001, host: made[0] })));
        }
        assert_eq!((made.len(), count(&w, A, STIMPAK), lying(&w, STIMPAK)), (1, 1, 1), "dropped once");
        let pickup = Key { session: s, kind: "pickup", serial: 2 };
        for _ in 0..2 {
            let answer = heard(&mut ops, &mut w, pickup, |ops, w| {
                let mut plan = Plan::new();
                plan.give(A, STIMPAK, 1);
                assert!(ops.execute(w, Command::new("pickup", "Arcade", String::new(), plan).keyed(Some(pickup)).loose(Loose::Gone(made[0]))).done());
                w.ground.remove(made[0]);
                ops.answered(Some(pickup), "", None);
                None
            });
            assert_eq!(answer, None);
        }
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((count(&w, A, STIMPAK), lying(&w, STIMPAK), kept(&path, A, STIMPAK)), (2, 0, 2), "picked up once");
        let st = nvf_store::Store::open(&path).unwrap();
        assert_eq!((st.operations().unwrap().len(), st.loose().unwrap().len()), (2, 0));
    }
}
