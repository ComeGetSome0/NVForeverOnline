//! World respawn per object: an online server's (nvforever docs/design/online-server.md
//! §26.28, stage R1; owner decision 2026-12-05: "a timer per object, not per cell")
//! [design].
//!
//! The original resets a cell when the player's loaded area takes it in again after
//! `iHoursToRespawnCell` game hours away (`crate::respawn`). On a server some players are
//! always somewhere: a busy cell never leaves every player's area and never resets. So the
//! server gives each object a clock of its own (`fnv_sim::respawn_clocks`), started when
//! it leaves its authored state, and resets the object when its clock has run out and no
//! player can see it (the engine decides who sees what):
//!
//! - **An actor that died** in play (not a corpse the plugins lay out, Base Health 0:
//!   500 of those, Respawn ticked on many, would all have come back alive) comes back as a cell reset brings it back ([`Game::recreate`]:
//!   alive, at its authored place, its inventory rolled again), when its base has Respawn
//!   (the same rule as the cell's, [`Game::respawns`]). Merchants and quest NPCs are not
//!   set apart (owner, 2026-12-05: they are mortal); the plugin's flag decides.
//! - **A respawning container** (the Respawns flag, `World::container_respawns`) whose
//!   contents a player changed goes back to its authored contents and lock
//!   (`World::reset_container`).
//! - **A container of authored loot without the flag** (the server's `containers = all`,
//!   [`Game::refill_containers`]; online-server.md §26.229) gets its contents again too.
//!   In FalloutNV.esm 109 of the 6,906 placed containers have the flag, most of them
//!   merchants', and 5,492 are ordinary loot without it [observed: counted in the data], so
//!   by the flag alone next to no loot comes back. [`Game::container_refills`] says which.
//!   Only its contents: its lock has its own clock, and what scripts did to it (enabled,
//!   disabled, moved) stays. Neither the cell reset nor merchants' restock takes part.
//! - **An authored lock** (a door's or a container's, placed locked) that was opened is
//!   locked again at its placed level (`World::relock_as_authored`).
//!
//! Stage R2 (online-server.md §26.29), each a server setting:
//!
//! - **A taken authored loose item** (placed in a plugin, picked up) lies at its placed
//!   spot again (`World::put_back_as_placed`); off by default, as players would farm it.
//!   Never a quest item, a persistent reference or one with a script of its own [design:
//!   a quest may count on it being gone].
//! - **A unique actor comes back** (the server's `unique`, on by default; owner's playtest
//!   2026-12-05: Easy Pete never came back): a placed actor without Respawn that died in
//!   play gets a [`ClockKind::Unique`] clock and comes back as a Respawn actor does, its
//!   factions, script and packages as authored [hypothesis: as `Game::recreate` makes any
//!   actor anew]. Never a corpse the plugins lay out, never a run-time actor. The cell
//!   reset does not bring these back, so they do not wait for it.
//! - **A body that will not come back** (with `unique` off, or a run-time actor) (an actor that died in play whose base has no
//!   Respawn) goes ([`ClockKind::Corpse`]), its loot with it. Not a player's stand-in (its
//!   own rule, the server's `corpse-minutes`), not a persistent reference [design: a named
//!   NPC's body may hold what a quest needs].
//!
//! What stays the original's:
//!
//! - A cell whose encounter zone has "Never Resets" resets nothing ([`Game::cell_never_resets`]),
//!   unless the server's `zones = all` ([`Game::respawn_in_every_zone`]; online-server.md
//!   §26.255): then its actors, taken items and bodies follow their clocks as anywhere, and
//!   only its locks stay as they are. In FalloutNV.esm the vaults 3, 11, 19, 22 and 34 are
//!   such zones, HELIOS One and REPCONN too [observed: counted in the data].
//! - A cell reset stops the clocks of what it made anew (`Game::recreate`,
//!   `World::reset_containers`), so the two never reset one object twice. Locks are only
//!   ever reset here (the cell reset leaves them as they are).
//! - An object whose cell is outside every player's loaded area is reset by its own clock
//!   all the same (online-server.md §26.197; owner's report 2026-12-18: in his plugins'
//!   interiors nothing came back). It used to wait for the cell reset there, and the cell
//!   reset counts its hours from the last visit: an interior players came back to more
//!   often than `iHoursToRespawnCell` never had one, and inside it every player sees every
//!   object, so a dead actor with Respawn and a changed container stayed as they were for
//!   good [design].
//! - The object's own script runs its OnReset block after its reset [hypothesis: the cell
//!   reset's OnReset (`Game::cell_reset_blocks`) for the one object reset].

use crate::game::Game;
use crate::respawn::CellReset;
use fnv_sim::respawn_clocks::ClockKind;
use fnv_sim::FormId;

/// Game hours each kind of clock runs before its object may be reset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RespawnHours {
    pub died: f64,
    pub opened: f64,
    pub unlocked: f64,
    pub taken: f64,
    pub corpse: f64,
    pub unique: f64,
}

impl RespawnHours {
    /// All three the same.
    pub fn all(hours: f64) -> RespawnHours {
        RespawnHours { died: hours, opened: hours, unlocked: hours, taken: hours, corpse: hours, unique: hours }
    }

    pub fn of(&self, kind: ClockKind) -> f64 {
        match kind {
            ClockKind::Died => self.died,
            ClockKind::Opened => self.opened,
            ClockKind::Unlocked => self.unlocked,
            ClockKind::Taken => self.taken,
            ClockKind::Corpse => self.corpse,
            ClockKind::Unique => self.unique,
        }
    }
}

/// Which of stage R2's clocks run ([`Game::scan_respawn_clocks`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanRules {
    /// Taken authored loose items come back.
    pub items: bool,
    /// Bodies that will not come back go.
    pub corpses: bool,
    /// Placed actors without Respawn come back too (before `corpses`).
    pub unique: bool,
}

/// A running clock, for the server's `respawn` command.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub reference: FormId,
    pub kind: ClockKind,
    /// Game hours since it started.
    pub hours: f64,
    /// Game hours left (0 once run out).
    pub left: f64,
}

/// Why an object whose clock ran out is not reset now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// Its encounter zone never resets.
    NeverResets,
    /// The server keeps its cell as it is (a player's house).
    KeptCell,
    /// A container without the Respawns flag that holds a quest item now.
    QuestItem,
}

impl Wait {
    pub fn word(self) -> &'static str {
        match self {
            Wait::NeverResets => "its zone never resets",
            Wait::KeptCell => "its cell is kept as it is",
            Wait::QuestItem => "a quest item is in it",
        }
    }
}

/// What a per-object reset did.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectReset {
    pub reference: FormId,
    pub kind: ClockKind,
    /// Game hours its clock ran.
    pub hours: f64,
    /// Its authored cell.
    pub cell: Option<FormId>,
}

/// What [`Game::reset_dungeon`] made anew.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DungeonReset {
    /// Dead placed actors back alive at their places.
    pub actors: Vec<FormId>,
    /// Containers back to their authored contents and locks.
    pub containers: Vec<FormId>,
    /// Taken authored loose items lying at their places again.
    pub items: Vec<FormId>,
    /// Authored locks locked again.
    pub locks: Vec<FormId>,
    /// Loose items dropped there (by players or the dead) taken away.
    pub cleared: Vec<FormId>,
}

impl DungeonReset {
    /// Everything made anew, for its database rows (actors' and containers').
    pub fn kept(&self) -> impl Iterator<Item = FormId> + '_ {
        self.actors.iter().chain(&self.containers).copied()
    }
}

impl Game<'_> {
    /// An online server's event dungeon (nvforever online-server.md §26.32) is made anew
    /// at once, whatever the clocks and who sees it (the server moves the players out
    /// first) [design]: every placed actor of `cell` that died in play comes back alive as
    /// authored ([`Game::recreate`], Respawn flag or not; never a corpse the plugins lay
    /// out), every container it holds goes back to its authored contents and lock, taken
    /// authored loose items (not quest items) lie at their places again, opened authored
    /// locks are locked again, and the loose items players or the dead dropped there go.
    /// The objects' clocks stop; the references' OnReset blocks run as a cell reset's.
    pub fn reset_dungeon(&mut self, cell: FormId) -> DungeonReset {
        let placed = self.world.placed;
        let forms = self.world.forms;
        let refs: Vec<FormId> = placed.by_cell.get(&cell).into_iter().flatten().copied().collect();
        let mut done = DungeonReset::default();
        for r in refs {
            let Some(p) = placed.get(r) else { continue };
            let sig = forms.sig(p.base);
            if matches!(&p.sig, b"ACHR" | b"ACRE") {
                if self.is_dead(r) && !self.starts_dead(r) {
                    self.recreate(r);
                    done.actors.push(r);
                }
            } else if sig.as_ref() == Some(b"CONT") {
                if self.world.reset_container_any(r) {
                    done.containers.push(r);
                }
            } else if forms.item(p.base).is_some()
                && self.world.peek(r).is_some_and(|s| s.deleted())
                && !self.world.is_quest_item(p.base)
                && self.world.put_back_as_placed(r)
            {
                done.items.push(r);
            }
            if p.lock.is_some() && self.world.peek(r).is_some_and(|s| s.lock.is_some_and(|l| !l.locked)) && self.world.relock_as_authored(r) {
                done.locks.push(r);
            }
            for kind in [ClockKind::Died, ClockKind::Unique, ClockKind::Corpse, ClockKind::Opened, ClockKind::Taken, ClockKind::Unlocked] {
                self.world.stop_respawn_clock(r, kind);
            }
        }
        let litter: Vec<FormId> = self
            .world
            .changed()
            .filter(|(id, s)| id.is_dynamic() && s.cell == Some(cell) && !s.deleted() && (s.player_drop || s.dropped_by.is_some()) && forms.item(s.base).is_some())
            .map(|(id, _)| id)
            .collect();
        for r in litter {
            if self.world.set_deleted(r, true).is_ok() {
                done.cleared.push(r);
            }
        }
        if !done.actors.is_empty() || !done.containers.is_empty() {
            // The engine takes the corpses away on every game (`cell_resets.rs`).
            self.cell_resets.push(CellReset { cell, hours_away: 0.0, respawned: done.actors.clone(), containers: done.containers.clone(), by_object: true });
        }
        self.cell_reset_blocks(cell);
        done
    }
}

impl Game<'_> {
    /// Start the clocks of what left its authored state and stop those of what is back
    /// (module notes): dead actors with Respawn, opened authored locks. The containers'
    /// clocks are started by whoever changes their contents (the server's shared
    /// containers). Returns the clocks started.
    pub fn scan_respawn_clocks(&mut self, rules: ScanRules) -> usize {
        let placed = self.world.placed;
        let forms = self.world.forms;
        let placed_actor = |r: FormId| placed.get(r).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE"));
        let made_actor = |r: FormId, w: &fnv_sim::World| r.is_dynamic() && w.peek(r).is_some_and(|s| matches!(forms.sig(s.base).as_ref(), Some(b"NPC_" | b"CREA")));
        let dead: Vec<FormId> = self.extra.iter().filter(|(&r, e)| e.dead && (placed_actor(r) || made_actor(r, &self.world))).map(|(&r, _)| r).collect();
        let mut started = 0;
        for r in dead {
            // A corpse the plugins lay out (Base Health 0, `Game::starts_dead`) did not die
            // in play: it stays a corpse here (the cell reset keeps its own rule).
            if self.starts_dead(r) || self.world.peek(r).is_some_and(|s| s.deleted()) {
                continue;
            }
            let kind = if placed_actor(r) && self.respawns(r) {
                ClockKind::Died
            } else if placed_actor(r) && rules.unique {
                ClockKind::Unique
            } else if rules.corpses && !self.is_online_actor(r) && !placed.get(r).is_some_and(|p| p.in_persistent_group) {
                ClockKind::Corpse
            } else {
                continue;
            };
            if self.world.start_respawn_clock(r, kind) {
                started += 1;
            }
        }
        if rules.items {
            let taken: Vec<FormId> = self
                .world
                .changed()
                .filter(|(id, s)| s.deleted() && placed.get(*id).is_some_and(|p| &p.sig == b"REFR" && !p.in_persistent_group && forms.item(p.base).is_some()))
                .map(|(id, _)| id)
                .collect();
            for r in taken {
                let base = placed.get(r).map_or(r, |p| p.base);
                if self.world.is_quest_item(base) || self.ref_script(r).is_some() {
                    continue;
                }
                if self.world.start_respawn_clock(r, ClockKind::Taken) {
                    started += 1;
                }
            }
        }
        let opened: Vec<FormId> = self.world.changed().filter(|(id, s)| placed.get(*id).is_some_and(|p| p.lock.is_some()) && s.lock.is_some_and(|l| !l.locked)).map(|(id, _)| id).collect();
        for r in opened {
            if self.world.start_respawn_clock(r, ClockKind::Unlocked) {
                started += 1;
            }
        }
        // Back by other means (a script's ResurrectActor or Lock): their clocks stop.
        let clocks: Vec<(FormId, fnv_sim::respawn_clocks::RespawnClock)> = self.world.respawn_clocks().iter().map(|(&k, &v)| (k, v)).collect();
        for (r, c) in clocks {
            if c.died.is_some() && (!self.is_dead(r) || self.starts_dead(r)) {
                self.world.stop_respawn_clock(r, ClockKind::Died);
            }
            if c.unlocked.is_some() && self.world.peek(r).is_none_or(|s| s.lock.is_none_or(|l| l.locked)) {
                self.world.stop_respawn_clock(r, ClockKind::Unlocked);
            }
            // A setting turned off stops its clocks; an item back, a body gone or alive too.
            if c.taken.is_some() && (!rules.items || self.world.peek(r).is_none_or(|s| !s.deleted())) {
                self.world.stop_respawn_clock(r, ClockKind::Taken);
            }
            if c.unique.is_some() && (!rules.unique || !self.is_dead(r)) {
                self.world.stop_respawn_clock(r, ClockKind::Unique);
            }
            if c.corpse.is_some() && (!rules.corpses || !self.is_dead(r) || self.world.peek(r).is_some_and(|s| s.deleted())) {
                self.world.stop_respawn_clock(r, ClockKind::Corpse);
            }
        }
        started
    }

    /// Whether the placed container `r`, changed by a player, gets its contents again on its
    /// own clock: its base has the Respawns flag, or with [`Game::refill_containers`] it is
    /// ordinary loot [design]: its base carries something (an empty one is storage), none of
    /// it a quest item nor a leveled list that may give one, it runs no script, and it is
    /// neither a merchant's nor persistent (quests move and fill those by reference).
    pub fn container_refills(&self, r: FormId) -> bool {
        let Some(p) = self.world.placed.get(r).filter(|p| &p.sig == b"REFR") else { return false };
        let base = self.world.peek(r).map_or(p.base, |s| s.base);
        if self.world.container_respawns(base) {
            return true;
        }
        if !self.refill_containers || self.world.forms.sig(base).as_ref() != Some(b"CONT") {
            return false;
        }
        let entries = self.world.forms.entries(base).unwrap_or_default();
        !entries.is_empty()
            && !p.in_persistent_group
            && !self.world.placed.is_merchant_container(r)
            && self.ref_script(r).is_none()
            && !entries.iter().any(|e| self.may_give_quest_item(e.item))
    }

    /// Whether `item` is a quest item, or a leveled list with one in it or in its lists.
    fn may_give_quest_item(&self, item: FormId) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        let mut open = vec![item];
        while let Some(i) = open.pop() {
            if self.world.is_quest_item(i) {
                return true;
            }
            if let Some(l) = self.world.forms.leveled(i).filter(|_| seen.insert(i)) {
                open.extend(l.entries.iter().map(|e| e.item));
            }
        }
        false
    }

    /// Whether container `r` comes back only by the server's `containers = all`, not by its
    /// base's flag.
    fn refills_without_flag(&self, r: FormId) -> bool {
        self.world.peek(r).is_some_and(|s| !self.world.container_respawns(s.base)) && self.container_refills(r)
    }

    fn holds_quest_item(&self, r: FormId) -> bool {
        self.world.peek(r).and_then(|s| s.inventory.as_ref()).is_some_and(|inv| inv.iter().any(|(f, n)| n > 0 && self.world.is_quest_item(f)))
    }

    /// Every running clock with its hours, `hours` the time each kind runs.
    pub fn respawn_pending(&self, hours: RespawnHours) -> Vec<Pending> {
        let mut out = Vec::new();
        for (&r, c) in self.world.respawn_clocks() {
            for kind in ClockKind::ALL {
                if c.since(kind).is_none() {
                    continue;
                }
                let ran = self.world.respawn_clock_hours(r, kind).unwrap_or(0.0);
                // The same slack as the cell reset's (GameDaysPassed is an f32).
                let left = (hours.of(kind) - ran - 1e-3).max(0.0);
                out.push(Pending { reference: r, kind, hours: ran, left });
            }
        }
        out
    }

    /// Where an object's reset would be seen: its authored cell and place and, for an
    /// actor, where its body lies now (the engine asks whether any player sees either).
    pub fn respawn_places(&self, r: FormId, kind: ClockKind) -> Vec<(Option<FormId>, [f32; 3])> {
        let mut out = Vec::new();
        if let Some(p) = self.world.placed.get(r) {
            out.push((p.cell, p.pos));
        }
        if matches!(kind, ClockKind::Died | ClockKind::Corpse | ClockKind::Unique) {
            if let Some(s) = self.world.peek(r) {
                out.push((s.cell, s.pos));
            }
        }
        out
    }

    /// Why `r`'s run-out clock does not reset it now, if anything stops it apart from
    /// being seen (module notes). A cell outside every loaded area stops nothing. With
    /// [`Game::refill_containers`] a zone that never resets does not hold a container back
    /// (1,499 of FalloutNV.esm's loot containers stand in one [observed: counted]); a kept
    /// cell does. With [`Game::respawn_in_every_zone`] it holds back nothing but a lock: a
    /// door a script or a terminal opened once might not be opened again [design].
    pub fn respawn_waits(&self, r: FormId, kind: ClockKind) -> Option<Wait> {
        let cell = self.world.placed.get(r).and_then(|p| p.cell).or_else(|| self.world.peek(r).and_then(|s| s.cell))?;
        if kind == ClockKind::Opened && self.refill_containers {
            if self.world.cell_kept(cell) {
                return Some(Wait::KeptCell);
            }
            return (self.refills_without_flag(r) && self.holds_quest_item(r)).then_some(Wait::QuestItem);
        }
        if self.world.cell_kept(cell) {
            return Some(Wait::KeptCell);
        }
        if self.respawn_in_every_zone && !matches!(kind, ClockKind::Opened | ClockKind::Unlocked) {
            return None;
        }
        self.cell_never_resets(cell).then_some(Wait::NeverResets)
    }

    /// A player's game on a server (a replication guest): the host's actor `r`, dead here,
    /// came back there; it is made anew here as the host made it ([`Game::recreate`],
    /// the corpse taken away by the engine). `false` when it is not dead here or not placed.
    pub fn came_back_on_host(&mut self, r: FormId) -> bool {
        let Some(cell) = self.world.placed.get(r).and_then(|p| p.cell) else { return false };
        if !self.is_dead(r) {
            return false;
        }
        self.recreate(r);
        self.cell_resets.push(CellReset { cell, hours_away: 0.0, respawned: vec![r], containers: Vec::new(), by_object: true });
        true
    }

    /// Reset `r` for its `kind` clock now (module notes), whether or not the clock ran out
    /// (the engine checks that, and who sees it). `None` when there is nothing to reset:
    /// the clock is stopped then (an actor alive again, a container that does not respawn).
    pub fn respawn_object(&mut self, r: FormId, kind: ClockKind) -> Option<ObjectReset> {
        let hours = self.world.respawn_clock_hours(r, kind).unwrap_or(0.0);
        let cell = self.world.placed.get(r).and_then(|p| p.cell).or_else(|| self.world.peek(r).and_then(|s| s.cell));
        let done = match kind {
            ClockKind::Died | ClockKind::Unique => {
                let ok = self.is_dead(r) && (kind == ClockKind::Unique || self.respawns(r)) && cell.is_some();
                if ok {
                    self.recreate(r);
                    // The engine takes the corpse away (`cell_resets.rs`).
                    self.cell_resets.push(CellReset { cell: cell.unwrap_or(r), hours_away: hours, respawned: vec![r], containers: Vec::new(), by_object: true });
                }
                ok
            }
            // Without the flag its contents alone (module notes).
            ClockKind::Opened if self.refills_without_flag(r) => !self.holds_quest_item(r) && self.world.reset_inventory(r).unwrap_or(false),
            ClockKind::Opened => self.world.reset_container(r),
            ClockKind::Unlocked => self.world.relock_as_authored(r),
            ClockKind::Taken => self.world.put_back_as_placed(r),
            // The body goes, what it still carries with it.
            ClockKind::Corpse => self.is_dead(r) && self.world.set_deleted(r, true).is_ok(),
        };
        self.world.stop_respawn_clock(r, kind);
        if !done {
            return None;
        }
        // Its OnReset block (module notes).
        if self.present(r) && self.ref_script(r).is_some() {
            self.ref_event(r, crate::game::event::ON_RESET, Some(fnv_script::vm::Value::Ref(r.0)), None);
        }
        Some(ObjectReset { reference: r, kind, hours, cell })
    }
}
