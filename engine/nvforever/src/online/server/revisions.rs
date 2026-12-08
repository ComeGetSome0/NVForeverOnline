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
//!   that died, a lock opened, a respawn clock started, an object reset. A fact is kept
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
        };
        nvf_store::FactRow { reference: reference.0, kind, rev, detail }
    }

    /// Read back; `None` for a row this build does not know.
    pub(in crate::online) fn of(row: &nvf_store::FactRow) -> Option<Fact> {
        if let Some(k) = row.kind.strip_prefix("reset:") {
            return kind_of(k).map(Fact::Reset);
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
}

/// What [`apply`] did, for the log.
#[derive(Debug, Default, PartialEq)]
pub(in crate::online) struct Applied {
    pub newer: usize,
    pub killed: usize,
    pub unlocked: usize,
    pub clocks: usize,
    pub reset: usize,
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
}
