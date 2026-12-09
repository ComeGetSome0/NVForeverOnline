//! The server's world revisions (private fork, docs/design/online-server.md §26.54, stage 8):
//! one rule for what a start puts back, whatever moment the server fell at.
//!
//! **Who is the truth**, by kind of data:
//!
//! - A character (its items, level, XP, everything): its row in the database (`characters`).
//!   Its items change only by operations (`server::ops`), each kept with its other side in
//!   one transaction; the rest is saved by the server from its stand-in every minute, a
//!   couple of seconds after XP or a level comes ([`SAVE_SOON`]), as it leaves, and with
//!   every snapshot.
//! - A container's contents, a body's, a merchant's: its rows (`items`), when it has any;
//!   none: the snapshot's (never touched since the plugins, or reset).
//! - What lies loose by a player's hand, a placed container, a stake: their rows (`loose`,
//!   `placed`, `stakes`, §26.45-26.46).
//! - Everything else of the world (where the NPCs stand, doors, scripts, quests, the
//!   respawn clocks): the newest snapshot, which names its revision, then the **facts** of
//!   the revisions after it, in the order they were kept ([`nvf_store::FactRow`]): an actor
//!   that died, a lock opened, a respawn clock started, an object reset; a door opened or
//!   shut, a quest's stage done, a quest started, completed or failed, a quest script's
//!   variable (§26.60, [`Seen`]). A clock's fact is kept
//!   within [`super::respawn`]'s round (2 s) of its happening, with a dead actor's body
//!   as it lies (its contents as rows, so a weapon it dropped and a player took is not
//!   in it again); a snapshot of revision `n` takes the facts of `n` and before away in
//!   its own transaction.
//! - The world's clock: the snapshot's, moved on to the days kept with the characters
//!   (meta `world-days`) when that is later.
//!
//! **A revision** is a number the server counts up: every fact kept is of the current one;
//! a snapshot asked for holds the current one, and the next begins. At a start the server
//! goes on from the highest the database names. A snapshot's bytes go to the database only
//! once every operation applied before it is kept (`Snapshots::held`): a snapshot never
//! holds an operation's world side the database does not have.
//!
//! **Putting it back** ([`apply`], at a start, on the restored snapshot before the rows):
//! each fact newer than the snapshot, in order. Each is safe to put on a world that has it
//! already (a fact kept in the frames between a snapshot's asking and its taking): a dead
//! actor is not killed again, a lock open stays open, a clock running keeps its start, a
//! reset object is reset again only as its reset would (an actor alive is not made anew; a
//! container's contents come from the plugins again, as after its reset, unless rows say
//! otherwise).
//!
//! **Operations never half kept**: an operation's sides are one transaction
//! (`nvf_store::Store::commit`); a server that falls before it is committed has neither
//! side (the world comes from a snapshot that does not hold it, the rows from the database
//! that does not either), after it both. A start needs nothing to finish.

use fnv_sim::respawn_clocks::{ClockKind, RespawnClock};
use fnv_sim::FormId;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

/// How long after XP, a level or a death a character is saved (seconds) [design: a few
/// frames' worth together, not one save a kill].
pub(in crate::online) const SAVE_SOON: Duration = Duration::from_secs(2);

/// The revision facts are kept in now (module notes).
static CURRENT: AtomicI64 = AtomicI64::new(1);
/// The revision of the snapshot this server's world came from (0: none, or a new world).
static RESTORED: AtomicI64 = AtomicI64::new(0);

/// The current revision.
pub(in crate::online) fn current() -> i64 {
    CURRENT.load(Ordering::Relaxed)
}

/// A snapshot is asked for: it holds the current revision, and the next begins. The one
/// it holds.
pub(in crate::online) fn snapshot_asked() -> i64 {
    CURRENT.fetch_add(1, Ordering::Relaxed)
}

/// A start goes on after the highest revision the database names.
pub(in crate::online) fn go_on_from(top: i64) {
    CURRENT.store(top + 1, Ordering::Relaxed);
}

/// The snapshot restored names revision `rev` (`server::snapshot::restore`).
pub(in crate::online) fn restored_from(rev: i64) {
    RESTORED.store(rev, Ordering::Relaxed);
}

/// The restored snapshot's revision.
pub(in crate::online) fn restored_rev() -> i64 {
    RESTORED.load(Ordering::Relaxed)
}

/// A clock kind's word in a fact.
pub(in crate::online) fn word(kind: ClockKind) -> &'static str {
    match kind {
        ClockKind::Died => "died",
        ClockKind::Opened => "opened",
        ClockKind::Unlocked => "unlocked",
        ClockKind::Taken => "taken",
        ClockKind::Corpse => "corpse",
        ClockKind::Unique => "unique",
    }
}

fn kind_of(w: &str) -> Option<ClockKind> {
    ClockKind::ALL.into_iter().find(|k| word(*k) == w)
}

/// Whether a kind of clock starts on a death.
pub(in crate::online) fn on_death(kind: ClockKind) -> bool {
    matches!(kind, ClockKind::Died | ClockKind::Unique | ClockKind::Corpse)
}

/// What a fact says (module notes).
#[derive(Debug, Clone, PartialEq)]
pub(in crate::online) enum Fact {
    /// `kind`'s clock started at GameDaysPassed `days`; for a death, where the body lay.
    Started { kind: ClockKind, days: f32, body: Option<(Option<FormId>, [f32; 3])> },
    /// The object was reset by its `kind` clock.
    Reset(ClockKind),
    /// A door (no load door) stands open or shut (§26.60).
    Open(bool),
    /// A quest's stage was done (§26.60).
    Stage(i32),
    /// A quest's running, completed and failed flags (§26.60).
    Quest { running: bool, completed: bool, failed: bool },
    /// A quest script's variable `index` holds `value` (§26.60).
    Var { index: u16, value: fnv_script::vm::Value },
}

impl Fact {
    /// As kept: its kind and detail.
    pub(in crate::online) fn row(&self, reference: FormId, rev: i64) -> nvf_store::FactRow {
        let (kind, detail) = match self {
            Fact::Started { kind, days, body } => {
                let mut d = format!("days={days}");
                if let Some((cell, pos)) = body {
                    d.push_str(&format!(";cell={};pos={},{},{}", cell.map_or(0, |c| c.0), pos[0], pos[1], pos[2]));
                }
                (word(*kind).to_string(), d)
            }
            Fact::Reset(kind) => (format!("reset:{}", word(*kind)), String::new()),
            Fact::Open(open) => ("open".to_string(), format!("open={}", u8::from(*open))),
            Fact::Stage(stage) => ("stage".to_string(), format!("stage={stage}")),
            Fact::Quest { running, completed, failed } => ("quest".to_string(), format!("flags={},{},{}", u8::from(*running), u8::from(*completed), u8::from(*failed))),
            Fact::Var { index, value } => (
                "qvar".to_string(),
                match value {
                    fnv_script::vm::Value::Num(n) => format!("i={index};num={n}"),
                    fnv_script::vm::Value::Ref(r) => format!("i={index};ref={r}"),
                },
            ),
        };
        nvf_store::FactRow { reference: reference.0, kind, rev, detail }
    }

    /// Read back; `None` for a row this build does not know.
    pub(in crate::online) fn of(row: &nvf_store::FactRow) -> Option<Fact> {
        if let Some(k) = row.kind.strip_prefix("reset:") {
            return kind_of(k).map(Fact::Reset);
        }
        let field = |key: &str| row.detail.split(';').find_map(|p| p.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v));
        match row.kind.as_str() {
            "open" => return field("open").map(|v| Fact::Open(v == "1")),
            "stage" => return field("stage")?.parse().ok().map(Fact::Stage),
            "quest" => {
                let f: Vec<bool> = field("flags")?.split(',').map(|x| x == "1").collect();
                return (f.len() == 3).then(|| Fact::Quest { running: f[0], completed: f[1], failed: f[2] });
            }
            "qvar" => {
                let index = field("i")?.parse().ok()?;
                let value = match (field("num"), field("ref")) {
                    (Some(n), _) => fnv_script::vm::Value::Num(n.parse().ok()?),
                    (None, Some(r)) => fnv_script::vm::Value::Ref(r.parse().ok()?),
                    _ => return None,
                };
                return Some(Fact::Var { index, value });
            }
            _ => {}
        }
        let kind = kind_of(&row.kind)?;
        let mut days = None;
        let (mut cell, mut pos) = (None, None);
        for part in row.detail.split(';') {
            match part.split_once('=') {
                Some(("days", v)) => days = v.parse::<f32>().ok(),
                Some(("cell", v)) => cell = v.parse::<u32>().ok(),
                Some(("pos", v)) => {
                    let p: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
                    pos = <[f32; 3]>::try_from(p).ok();
                }
                _ => {}
            }
        }
        let body = pos.map(|p| (cell.filter(|c| *c != 0).map(FormId), p));
        Some(Fact::Started { kind, days: days?, body })
    }
}

/// The clocks started between two looks at them ([`super::respawn`]'s round): the facts to
/// keep (dead actors' bodies are filled in by the caller).
pub(in crate::online) fn started(before: &BTreeMap<FormId, RespawnClock>, after: &BTreeMap<FormId, RespawnClock>) -> Vec<(FormId, ClockKind, f32)> {
    let mut out = Vec::new();
    for (r, c) in after {
        let was = before.get(r);
        for kind in ClockKind::ALL {
            if let (Some(days), None) = (c.since(kind), was.and_then(|w| w.since(kind))) {
                out.push((*r, kind, days));
            }
        }
    }
    out
}

/// A world facts are put back on ([`apply`]).
pub(in crate::online) trait FactWorld {
    fn is_dead(&self, r: FormId) -> bool;
    /// The actor dies (its OnDeath, no killer), its body laid at `body` when known.
    fn kill(&mut self, r: FormId, body: Option<(Option<FormId>, [f32; 3])>);
    fn unlock(&mut self, r: FormId) -> bool;
    fn start_clock(&mut self, r: FormId, kind: ClockKind, days: f32) -> bool;
    /// The reset of `kind` on `r` (`fnv_game::Game::respawn_object`); whether it did one.
    fn reset(&mut self, r: FormId, kind: ClockKind) -> bool;
    /// GameDaysPassed now.
    fn days(&self) -> Option<f64>;
    fn advance_hours(&mut self, hours: f64) -> bool;
    /// A door's open flag; whether it changed.
    fn set_open(&mut self, r: FormId, open: bool) -> bool;
    /// Quest `q`'s stage marked done, its result scripts not run again (their effects on
    /// variables come back as [`Fact::Var`]s); whether it was not done.
    fn stage_done(&mut self, q: FormId, stage: i32) -> bool;
    /// Quest `q`'s flags; whether they changed.
    fn quest_flags(&mut self, q: FormId, running: bool, completed: bool, failed: bool) -> bool;
    /// Quest `q`'s script variable; whether it changed.
    fn quest_var(&mut self, q: FormId, index: u16, value: fnv_script::vm::Value) -> bool;
}

/// What [`apply`] did, for the log.
#[derive(Debug, Default, PartialEq)]
pub(in crate::online) struct Applied {
    pub newer: usize,
    pub killed: usize,
    pub unlocked: usize,
    pub clocks: usize,
    pub reset: usize,
    /// Doors, stages, quests' flags and variables put back (§26.60).
    pub doors: usize,
    pub stages: usize,
    pub quests: usize,
    pub vars: usize,
    pub unknown: usize,
    /// Hours the clock was moved on.
    pub hours: f64,
}

/// Put `facts` newer than revision `snapshot` on `w` (module notes), then move its clock on
/// to `days` when that is later.
pub(in crate::online) fn apply(w: &mut impl FactWorld, facts: &[nvf_store::FactRow], snapshot: i64, days: Option<f64>) -> Applied {
    let mut a = Applied::default();
    for row in facts.iter().filter(|f| f.rev > snapshot) {
        a.newer += 1;
        let r = FormId(row.reference);
        match Fact::of(row) {
            None => a.unknown += 1,
            Some(Fact::Started { kind, days, body }) => {
                if on_death(kind) && !w.is_dead(r) {
                    w.kill(r, body);
                    a.killed += 1;
                }
                if kind == ClockKind::Unlocked && w.unlock(r) {
                    a.unlocked += 1;
                }
                if w.start_clock(r, kind, days) {
                    a.clocks += 1;
                }
            }
            Some(Fact::Reset(kind)) => {
                if w.reset(r, kind) {
                    a.reset += 1;
                }
            }
            Some(Fact::Open(open)) => a.doors += usize::from(w.set_open(r, open)),
            Some(Fact::Stage(stage)) => a.stages += usize::from(w.stage_done(r, stage)),
            Some(Fact::Quest { running, completed, failed }) => a.quests += usize::from(w.quest_flags(r, running, completed, failed)),
            Some(Fact::Var { index, value }) => a.vars += usize::from(w.quest_var(r, index, value)),
        }
    }
    if let (Some(kept), Some(now)) = (days, w.days()) {
        let hours = (kept - now) * 24.0;
        // Under a game minute is no time to move on.
        if hours > 1.0 / 60.0 && w.advance_hours(hours) {
            a.hours = hours;
        }
    }
    a
}

/// [`FactWorld`] on the server's game.
pub(in crate::online) struct Live<'g, 'a> {
    pub game: &'g mut fnv_game::Game<'a>,
}

impl FactWorld for Live<'_, '_> {
    fn is_dead(&self, r: FormId) -> bool {
        self.game.is_dead(r)
    }

    fn kill(&mut self, r: FormId, body: Option<(Option<FormId>, [f32; 3])>) {
        if let (Some((cell, pos)), Ok(s)) = (body, self.game.world.get(r)) {
            if cell.is_some() {
                s.cell = cell;
            }
            s.pos = pos;
        }
        self.game.kill(r, None);
    }

    fn unlock(&mut self, r: FormId) -> bool {
        self.game.world.peek(r).and_then(|s| s.lock).is_some_and(|l| l.locked) && self.game.world.unlock(r).is_ok()
    }

    fn start_clock(&mut self, r: FormId, kind: ClockKind, days: f32) -> bool {
        self.game.world.start_respawn_clock_at(r, kind, days)
    }

    fn reset(&mut self, r: FormId, kind: ClockKind) -> bool {
        self.game.respawn_object(r, kind).is_some()
    }

    fn days(&self) -> Option<f64> {
        self.game.world.calendar().ok().map(|c| f64::from(c.days_passed))
    }

    fn advance_hours(&mut self, hours: f64) -> bool {
        self.game.world.advance_hours(hours).is_ok()
    }

    fn set_open(&mut self, r: FormId, open: bool) -> bool {
        match self.game.world.get(r) {
            Ok(s) if s.open != open => {
                s.open = open;
                true
            }
            _ => false,
        }
    }

    fn stage_done(&mut self, q: FormId, stage: i32) -> bool {
        self.game.data.quests.contains_key(&q) && self.game.quests.entry(q).or_default().stages_done.insert(stage)
    }

    fn quest_flags(&mut self, q: FormId, running: bool, completed: bool, failed: bool) -> bool {
        if !self.game.data.quests.contains_key(&q) {
            return false;
        }
        let st = self.game.quests.entry(q).or_default();
        let was = (st.running, st.completed, st.failed);
        (st.running, st.completed, st.failed) = (running, completed, failed);
        was != (running, completed, failed)
    }

    fn quest_var(&mut self, q: FormId, index: u16, value: fnv_script::vm::Value) -> bool {
        // Only an instance the snapshot holds: a script that never ran has no variables
        // to put back [design].
        match self.game.instances.get_mut(&fnv_game::InstKey::Quest { quest: q }) {
            Some(i) => i.vars.insert(index, value) != Some(value),
            None => false,
        }
    }
}

/// What the server's world showed at the last look, for the facts of doors, quests and
/// quest scripts' variables (§26.60): each changed since is kept as a fact. The first look
/// after a start only takes the world as it is (the snapshot and the facts put back hold
/// it already).
#[derive(Default)]
pub(in crate::online) struct Seen {
    started: bool,
    doors: BTreeMap<FormId, bool>,
    quests: BTreeMap<FormId, (bool, bool, bool, std::collections::BTreeSet<i32>)>,
    vars: BTreeMap<(FormId, u16), fnv_script::vm::Value>,
    vars_at: f32,
}

/// How often quest scripts' variables are looked at (real seconds) [design: a timer
/// variable changes every frame; at most this much of a variable's change is lost in a
/// fall, against up to a snapshot's 5 minutes before].
pub(in crate::online) const VARS_EVERY: f32 = 30.0;

impl Seen {
    /// The facts since the last look (module notes), in the order to put them back: doors,
    /// quests' flags, their stages, then variables.
    pub(in crate::online) fn look(&mut self, game: &fnv_game::Game<'_>, now: f32) -> Vec<(FormId, Fact)> {
        let first = !std::mem::replace(&mut self.started, true);
        let mut out = Vec::new();
        let world = &game.world;
        for (r, s) in world.changed() {
            let Some(p) = world.placed.get(r).filter(|p| p.teleport.is_none()) else { continue };
            let was = self.doors.get(&r).copied().unwrap_or(p.open_by_default);
            if s.open != was {
                self.doors.insert(r, s.open);
                if !first {
                    out.push((r, Fact::Open(s.open)));
                }
            }
        }
        for (&q, st) in &game.quests {
            let flags = (st.running, st.completed, st.failed);
            let kept = self.quests.entry(q).or_insert_with(|| (false, false, false, Default::default()));
            if (kept.0, kept.1, kept.2) != flags {
                (kept.0, kept.1, kept.2) = flags;
                if !first {
                    out.push((q, Fact::Quest { running: flags.0, completed: flags.1, failed: flags.2 }));
                }
            }
            for &stage in st.stages_done.difference(&kept.3.clone()) {
                kept.3.insert(stage);
                if !first {
                    out.push((q, Fact::Stage(stage)));
                }
            }
        }
        if first || now - self.vars_at >= VARS_EVERY {
            self.vars_at = now;
            for (key, inst) in &game.instances {
                let fnv_game::InstKey::Quest { quest } = *key else { continue };
                for (&index, &value) in &inst.vars {
                    if self.vars.insert((quest, index), value) != Some(value) && !first {
                        out.push((quest, Fact::Var { index, value }));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test world: who is dead, which locks are shut, the clocks, the day; what was reset.
    #[derive(Default)]
    struct World {
        dead: std::collections::BTreeSet<FormId>,
        locked: std::collections::BTreeSet<FormId>,
        clocks: BTreeMap<(FormId, ClockKind), f32>,
        resets: Vec<(FormId, ClockKind)>,
        days: f64,
        killed: Vec<FormId>,
        open: std::collections::BTreeSet<FormId>,
        stages: std::collections::BTreeSet<(FormId, i32)>,
        flags: BTreeMap<FormId, (bool, bool, bool)>,
        vars: BTreeMap<(FormId, u16), fnv_script::vm::Value>,
    }

    impl FactWorld for World {
        fn is_dead(&self, r: FormId) -> bool {
            self.dead.contains(&r)
        }
        fn kill(&mut self, r: FormId, _: Option<(Option<FormId>, [f32; 3])>) {
            self.dead.insert(r);
            self.killed.push(r);
        }
        fn unlock(&mut self, r: FormId) -> bool {
            self.locked.remove(&r)
        }
        fn start_clock(&mut self, r: FormId, kind: ClockKind, days: f32) -> bool {
            if self.clocks.contains_key(&(r, kind)) {
                return false;
            }
            self.clocks.insert((r, kind), days);
            true
        }
        fn reset(&mut self, r: FormId, kind: ClockKind) -> bool {
            // As the game's: an actor is made anew only when dead; a lock only when open.
            let done = match kind {
                ClockKind::Died | ClockKind::Unique => self.dead.remove(&r),
                ClockKind::Unlocked => self.locked.insert(r),
                _ => true,
            };
            self.clocks.remove(&(r, kind));
            if done {
                self.resets.push((r, kind));
            }
            done
        }
        fn days(&self) -> Option<f64> {
            Some(self.days)
        }
        fn advance_hours(&mut self, hours: f64) -> bool {
            self.days += hours / 24.0;
            true
        }
        fn set_open(&mut self, r: FormId, open: bool) -> bool {
            if open {
                self.open.insert(r)
            } else {
                self.open.remove(&r)
            }
        }
        fn stage_done(&mut self, q: FormId, stage: i32) -> bool {
            self.stages.insert((q, stage))
        }
        fn quest_flags(&mut self, q: FormId, running: bool, completed: bool, failed: bool) -> bool {
            self.flags.insert(q, (running, completed, failed)) != Some((running, completed, failed))
        }
        fn quest_var(&mut self, q: FormId, index: u16, value: fnv_script::vm::Value) -> bool {
            self.vars.insert((q, index), value) != Some(value)
        }
    }

    fn row(r: u32, f: Fact, rev: i64) -> nvf_store::FactRow {
        f.row(FormId(r), rev)
    }

    #[test]
    fn a_fact_reads_back_as_kept() {
        for f in [
            Fact::Started { kind: ClockKind::Died, days: 12.25, body: Some((Some(FormId(0x1234)), [1.5, -2.0, 3.0])) },
            Fact::Started { kind: ClockKind::Corpse, days: 1.0, body: Some((None, [0.0, 0.0, 0.0])) },
            Fact::Started { kind: ClockKind::Unlocked, days: 3.5, body: None },
            Fact::Reset(ClockKind::Opened),
            Fact::Open(true),
            Fact::Open(false),
            Fact::Stage(-5),
            Fact::Stage(100),
            Fact::Quest { running: true, completed: false, failed: true },
            Fact::Var { index: 3, value: fnv_script::vm::Value::Num(12.625) },
            Fact::Var { index: 4, value: fnv_script::vm::Value::Ref(0x0010_4C3A) },
        ] {
            assert_eq!(Fact::of(&f.row(FormId(7), 3)), Some(f.clone()));
        }
        assert_eq!(Fact::of(&nvf_store::FactRow { kind: "a later build's".into(), ..Default::default() }), None);
    }

    #[test]
    fn the_clocks_started_between_two_looks() {
        let clock = |died: Option<f32>, unlocked: Option<f32>| RespawnClock { died, unlocked, ..Default::default() };
        let before = BTreeMap::from([(FormId(1), clock(Some(1.0), None)), (FormId(2), clock(None, Some(1.0)))]);
        let after = BTreeMap::from([(FormId(1), clock(Some(1.0), Some(2.0))), (FormId(2), clock(None, Some(1.0))), (FormId(3), clock(Some(2.5), None))]);
        assert_eq!(started(&before, &after), vec![(FormId(1), ClockKind::Unlocked, 2.0), (FormId(3), ClockKind::Died, 2.5)]);
    }

    /// The crash points (module notes): the server falls after facts of revisions 3 and 4
    /// were kept, its newest snapshot holding 3. A start puts back only 4's, in order; a
    /// death and the reset that made the actor anew end with it alive; putting them back
    /// twice changes nothing more; the clock moves on to the days kept.
    #[test]
    fn facts_newer_than_the_snapshot_go_back_on_it_once_and_in_order() {
        let (npc, other, door) = (0x100, 0x101, 0x200);
        let facts = vec![
            row(other, Fact::Started { kind: ClockKind::Died, days: 1.0, body: None }, 3),
            row(npc, Fact::Started { kind: ClockKind::Died, days: 1.5, body: None }, 4),
            row(door, Fact::Started { kind: ClockKind::Unlocked, days: 1.5, body: None }, 4),
            row(npc, Fact::Reset(ClockKind::Died), 4),
            row(other, Fact::Started { kind: ClockKind::Unique, days: 1.6, body: None }, 4),
        ];
        // The snapshot of 3: `other` dead in it already, the door shut, the npc alive.
        let mut w = World { dead: [FormId(other)].into(), locked: [FormId(door)].into(), days: 1.4, ..Default::default() };
        let a = apply(&mut w, &facts, 3, Some(1.75));
        assert_eq!(a.newer, 4);
        // The npc died and came back: alive, its died clock gone with the reset.
        assert!(!w.is_dead(FormId(npc)) && w.killed == vec![FormId(npc)]);
        assert_eq!(w.resets, vec![(FormId(npc), ClockKind::Died)]);
        assert!(!w.clocks.contains_key(&(FormId(npc), ClockKind::Died)));
        // `other` was dead in the snapshot: not killed again; its clock kept.
        assert_eq!(w.clocks.get(&(FormId(other), ClockKind::Unique)), Some(&1.6));
        assert!(!w.locked.contains(&FormId(door)));
        assert!((w.days - 1.75).abs() < 1e-9 && (a.hours - 0.35 * 24.0).abs() < 1e-6);
        // Again, on a world that has them already (facts kept between a snapshot's asking
        // and its taking): the same world after.
        let state = |w: &World| (w.dead.clone(), w.locked.clone(), w.clocks.clone(), w.days);
        let was = state(&w);
        apply(&mut w, &facts, 3, Some(1.75));
        assert_eq!(state(&w), was);
        // A snapshot of 4 holds them all: none is put back.
        let mut fresh = World::default();
        assert_eq!(apply(&mut fresh, &facts, 4, None), Applied::default());
    }

    /// §26.60: a door, a quest's stage and flags and a quest variable kept after the
    /// snapshot come back, in order (the door shut again after it was opened stays shut),
    /// and twice changes nothing more.
    #[test]
    fn doors_stages_and_variables_go_back_on_the_snapshot() {
        let (door, quest) = (0x300, 0x400);
        let num = fnv_script::vm::Value::Num;
        let facts = vec![
            row(door, Fact::Open(true), 5),
            row(quest, Fact::Quest { running: true, completed: false, failed: false }, 5),
            row(quest, Fact::Stage(10), 5),
            row(quest, Fact::Var { index: 1, value: num(2.0) }, 5),
            row(door, Fact::Open(false), 6),
            row(quest, Fact::Stage(20), 6),
            row(quest, Fact::Var { index: 1, value: num(3.0) }, 6),
        ];
        let mut w = World::default();
        let a = apply(&mut w, &facts, 4, None);
        assert_eq!((a.doors, a.stages, a.quests, a.vars), (2, 2, 1, 2));
        assert!(!w.open.contains(&FormId(door)), "opened, then shut");
        assert!(w.stages.contains(&(FormId(quest), 10)) && w.stages.contains(&(FormId(quest), 20)));
        assert_eq!(w.vars.get(&(FormId(quest), 1)), Some(&num(3.0)));
        let again = apply(&mut w, &facts, 4, None);
        assert_eq!((again.stages, again.quests), (0, 0));
        assert_eq!(w.vars.get(&(FormId(quest), 1)), Some(&num(3.0)));
    }
}
