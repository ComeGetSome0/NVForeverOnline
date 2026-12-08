//! Per-object respawn clocks: when a placed object last left its authored state, in
//! GameDaysPassed (an online server's world respawn, nvforever
//! docs/design/online-server.md §26.28) [design].
//!
//! The original resets a whole cell once the player has been away from it for
//! `iHoursToRespawnCell` game hours (`World::detach_cell`, `fnv_game::respawn`). An online
//! server's busy cells are never away from every player, so they would never reset; its
//! world resets each object on a clock of its own instead, started when the object leaves
//! its authored state:
//!
//! - [`ClockKind::Died`]: an actor reference died;
//! - [`ClockKind::Opened`]: a respawning container's contents were changed;
//! - [`ClockKind::Unlocked`]: an authored lock was opened;
//! - [`ClockKind::Taken`]: an authored loose item was taken (stage R2, off by default);
//! - [`ClockKind::Corpse`]: an actor that will not come back died; its body goes when the
//!   clock runs out (stage R2);
//! - [`ClockKind::Unique`]: a placed actor without Respawn died; it comes back all the same
//!   (an online server's `unique`, stage R2).
//!
//! This module only keeps the clocks (saved with the world, [`crate::Snapshot`]); the game
//! layer decides when one has run out and what a reset does (`fnv_game::object_respawn`).
//! A container the cell reset makes anew (`World::reset_containers`) loses its clocks.

use crate::world::World;
use crate::FormId;
use serde::{Deserialize, Serialize};

/// What left its authored state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ClockKind {
    /// An actor reference died.
    Died,
    /// A respawning container's contents changed.
    Opened,
    /// An authored lock was opened.
    Unlocked,
    /// An authored loose item was taken.
    Taken,
    /// A body that will not come back lies there.
    Corpse,
    /// A placed actor without Respawn died (an online server's `unique`, R2).
    Unique,
}

impl ClockKind {
    pub const ALL: [ClockKind; 6] = [ClockKind::Died, ClockKind::Opened, ClockKind::Unlocked, ClockKind::Taken, ClockKind::Corpse, ClockKind::Unique];

    /// A word for the log and the server's `respawn` command.
    pub fn word(self) -> &'static str {
        match self {
            ClockKind::Died => "died",
            ClockKind::Opened => "opened",
            ClockKind::Unlocked => "unlocked",
            ClockKind::Taken => "was taken",
            ClockKind::Corpse => "lay dead",
            ClockKind::Unique => "died (no Respawn)",
        }
    }
}

/// One object's clocks: GameDaysPassed when each started (`None`: not running).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RespawnClock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub died: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corpse: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique: Option<f32>,
}

impl RespawnClock {
    /// When `kind`'s clock started.
    pub fn since(&self, kind: ClockKind) -> Option<f32> {
        match kind {
            ClockKind::Died => self.died,
            ClockKind::Opened => self.opened,
            ClockKind::Unlocked => self.unlocked,
            ClockKind::Taken => self.taken,
            ClockKind::Corpse => self.corpse,
            ClockKind::Unique => self.unique,
        }
    }

    fn slot(&mut self, kind: ClockKind) -> &mut Option<f32> {
        match kind {
            ClockKind::Died => &mut self.died,
            ClockKind::Opened => &mut self.opened,
            ClockKind::Unlocked => &mut self.unlocked,
            ClockKind::Taken => &mut self.taken,
            ClockKind::Corpse => &mut self.corpse,
            ClockKind::Unique => &mut self.unique,
        }
    }

    fn idle(&self) -> bool {
        ClockKind::ALL.iter().all(|&k| self.since(k).is_none())
    }
}

impl World<'_> {
    /// Start `id`'s `kind` clock now, unless it runs already (the first event counts).
    /// `false` without the time globals (synthetic data) or when it ran already.
    pub fn start_respawn_clock(&mut self, id: FormId, kind: ClockKind) -> bool {
        let Ok(now) = self.calendar().map(|c| c.days_passed) else { return false };
        let slot = self.respawn_clocks.entry(id).or_default().slot(kind);
        if slot.is_some() {
            return false;
        }
        *slot = Some(now);
        true
    }

    /// Start `id`'s `kind` clock as of GameDaysPassed `days` (an online server putting a
    /// clock kept in its database back on an older snapshot), unless it runs already.
    pub fn start_respawn_clock_at(&mut self, id: FormId, kind: ClockKind, days: f32) -> bool {
        let slot = self.respawn_clocks.entry(id).or_default().slot(kind);
        if slot.is_some() {
            return false;
        }
        *slot = Some(days);
        true
    }

    /// Stop `id`'s `kind` clock (the object is back as authored); `true` when it ran.
    pub fn stop_respawn_clock(&mut self, id: FormId, kind: ClockKind) -> bool {
        let Some(c) = self.respawn_clocks.get_mut(&id) else { return false };
        let ran = c.slot(kind).take().is_some();
        if c.idle() {
            self.respawn_clocks.remove(&id);
        }
        ran
    }

    /// Every running clock, by object.
    pub fn respawn_clocks(&self) -> &std::collections::BTreeMap<FormId, RespawnClock> {
        &self.respawn_clocks
    }

    /// `id`'s placed lock is locked again at its authored level (read as an untouched
    /// placement's is, `World::lock_of`), its key as placed, and a door it closes stands
    /// as placed (open or shut by default). `false` when `id` has no placed lock.
    pub fn relock_as_authored(&mut self, id: FormId) -> bool {
        let Some(l) = self.placed.get(id).and_then(|p| p.lock) else { return false };
        let level = l.level_at(self.lock_read_level(id));
        let open = self.default_open(id);
        let forms = self.forms;
        let Ok(s) = self.get(id) else { return false };
        s.lock = Some(crate::world::LockState { level, key: l.key, locked: true });
        if forms.sig(s.base).as_ref() == Some(b"DOOR") {
            s.open = open;
        }
        let _ = self.lock(id, Some(level));
        self.stop_respawn_clock(id, ClockKind::Unlocked);
        true
    }

    /// The authored loose item `id`, taken, lies at its placed spot again, its placed count
    /// (a stack of one when the placement names none). `false` when it is no placed item.
    pub fn put_back_as_placed(&mut self, id: FormId) -> bool {
        let Some(p) = self.placed.get(id) else { return false };
        if self.forms.item(p.base).is_none() {
            return false;
        }
        let (cell, pos, rot, count) = (p.cell, p.pos, p.rot, self.forms.placed_count(p.base, p.count));
        let Ok(s) = self.get(id) else { return false };
        (s.cell, s.pos, s.rot, s.count) = (cell, pos, rot, count);
        let _ = self.set_deleted(id, false);
        self.stop_respawn_clock(id, ClockKind::Taken);
        true
    }

    /// Game hours since `id`'s `kind` clock started, if it runs.
    pub fn respawn_clock_hours(&self, id: FormId, kind: ClockKind) -> Option<f64> {
        let since = self.respawn_clocks.get(&id)?.since(kind)?;
        let now = self.calendar().ok()?.days_passed;
        Some((f64::from(now) - f64::from(since)).max(0.0) * 24.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_keeps_its_first_start_and_goes_when_every_kind_stops() {
        let mut c = RespawnClock::default();
        *c.slot(ClockKind::Died) = Some(1.0);
        assert_eq!(c.since(ClockKind::Died), Some(1.0));
        assert!(!c.idle());
        c.slot(ClockKind::Died).take();
        assert!(c.idle());
    }
}
