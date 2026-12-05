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
//! - [`ClockKind::Unlocked`]: an authored lock was opened.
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
}

impl ClockKind {
    pub const ALL: [ClockKind; 3] = [ClockKind::Died, ClockKind::Opened, ClockKind::Unlocked];

    /// A word for the log and the server's `respawn` command.
    pub fn word(self) -> &'static str {
        match self {
            ClockKind::Died => "died",
            ClockKind::Opened => "opened",
            ClockKind::Unlocked => "unlocked",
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
}

impl RespawnClock {
    /// When `kind`'s clock started.
    pub fn since(&self, kind: ClockKind) -> Option<f32> {
        match kind {
            ClockKind::Died => self.died,
            ClockKind::Opened => self.opened,
            ClockKind::Unlocked => self.unlocked,
        }
    }

    fn slot(&mut self, kind: ClockKind) -> &mut Option<f32> {
        match kind {
            ClockKind::Died => &mut self.died,
            ClockKind::Opened => &mut self.opened,
            ClockKind::Unlocked => &mut self.unlocked,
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
