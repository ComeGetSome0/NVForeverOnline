//! The server's world respawn, per object (private fork, docs/design/online-server.md
//! §26.28, stage R1; owner decision 2026-12-05: a timer per object, not per cell).
//!
//! Every [`EVERY`] seconds the server's game starts and stops its objects' clocks
//! (`fnv_game::object_respawn`: dead actors with Respawn, respawning containers a player
//! changed (`stash`), opened authored locks), and resets each object whose clock ran out
//! that no player can see:
//!
//! - **Who sees what** [design, a start]: an object (its authored place, and for an actor
//!   where its body lies) in an interior is seen while a player is in that interior; one
//!   outdoors while a player in its worldspace stands within `see-distance` units of it.
//!   No line of sight is worked out.
//! - **The clocks' hours**: server.ini's `[respawn]` (`npc-hours`, `container-hours`,
//!   `lock-hours`), each the plugins' `iHoursToRespawnCell` (72 by default) when not
//!   given. The server's `time +<hours>` (`admin`) moves the clock on for a check.
//! - **What is kept**: a reset actor's or container's rows in the database (a body or a
//!   container players changed, `stash`) are forgotten, so a restart does not put the old
//!   contents back on the new ones.
//! - **Zones' levels** (`zone-level`): `min` (the default) gives a zone entered for the
//!   first time its minimum level, not that of the player whose area loaded it; `first`
//!   keeps the original's rule (`fnv_game::Game::zone_level_min`).
//!
//! The original's cell reset still runs for cells nobody is in (`fnv_game::respawn`);
//! the two never reset one object twice (`fnv_game::object_respawn`).
//!
//! Log: `respawn: ...`, one line a reset.

use crate::online::Coop;
use bevy::prelude::*;
use fnv_game::object_respawn::{ObjectReset, RespawnHours};
use fnv_sim::respawn_clocks::ClockKind;
use fnv_sim::FormId;
use nvf_coop::net::Place;
use std::sync::OnceLock;

/// Seconds between the clocks' rounds.
const EVERY: f32 = 2.0;
/// Units within which a player outdoors sees an object, by default [design: one exterior
/// cell's width].
pub const DEFAULT_SEE_DISTANCE: f32 = 4096.0;

/// server.ini's `[respawn]` (main, at start).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub npc_hours: Option<f64>,
    pub container_hours: Option<f64>,
    pub lock_hours: Option<f64>,
    pub see_distance: f32,
    /// Zones take their minimum level (`zone-level = min`).
    pub zone_min: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { npc_hours: None, container_hours: None, lock_hours: None, see_distance: DEFAULT_SEE_DISTANCE, zone_min: true }
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// Note the server's respawn settings (main, at start).
pub fn set_settings(s: Settings) {
    let _ = SETTINGS.set(s);
}

fn settings() -> Settings {
    SETTINGS.get().copied().unwrap_or_default()
}

/// Units within which a player outdoors sees an object.
pub(in crate::online) fn see_distance() -> f32 {
    settings().see_distance
}

/// Whether zones take their minimum level on this server (`server_setup`).
pub(in crate::online) fn zone_level_min() -> bool {
    settings().zone_min
}

/// The hours each kind of clock runs: the settings', else the plugins' cell respawn delay.
pub(in crate::online) fn hours(game: &fnv_game::Game<'_>) -> RespawnHours {
    let s = settings();
    let cell = f64::from(game.world.respawn_hours());
    RespawnHours { died: s.npc_hours.unwrap_or(cell), opened: s.container_hours.unwrap_or(cell), unlocked: s.lock_hours.unwrap_or(cell) }
}

/// The players' places and feet.
pub(in crate::online) fn players(coop: &Coop) -> Vec<(Place, [f32; 3])> {
    coop.peers.values().filter(|p| !p.lost).filter_map(|p| p.samples.back()).map(|(_, s)| (s.place, s.feet)).collect()
}

/// Whether a player sees `pos` in `cell` (module notes). A place with no cell is taken as
/// seen: nothing is reset where it cannot be told.
pub(in crate::online) fn seen(placed: &fnv_sim::refs::RefTable, players: &[(Place, [f32; 3])], cell: Option<FormId>, pos: [f32; 3], distance: f32) -> bool {
    let Some(cell) = cell else { return true };
    match placed.world_of(cell) {
        None => players.iter().any(|(p, _)| *p == Place::Interior(cell.0)),
        Some(w) => players.iter().any(|(p, f)| *p == Place::Exterior(w.0) && (f[0] - pos[0]).hypot(f[1] - pos[1]) <= distance),
    }
}

/// A reset done: its log line, and its database rows forgotten.
pub(in crate::online) fn after_reset(coop: &Coop, game: &fnv_game::Game<'_>, r: &ObjectReset, why: &str) {
    let what = match r.kind {
        ClockKind::Died => "back alive at its place",
        ClockKind::Opened => "back to its contents",
        ClockKind::Unlocked => "locked again",
    };
    info!(
        "respawn: {} {} ({}) {what}, {:.1} h after it {}{}",
        game.data.name(game.world.placed.get(r.reference).map_or(r.reference, |p| p.base)),
        r.reference,
        r.cell.map_or_else(|| "?".into(), |c| game.data.name(c)),
        r.hours,
        r.kind.word(),
        if why.is_empty() { String::new() } else { format!(" ({why})") }
    );
    if r.kind != ClockKind::Unlocked {
        if let Some(store) = coop.characters.store() {
            store.forget_items(nvf_store::OWNER_CONTAINER, &crate::online::stash::owner(r.reference.0));
        }
    }
}

/// Each frame on a server (module notes).
pub(in crate::online) fn world_respawn(time: Res<Time<Real>>, coop: Res<Coop>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut last: Local<f32>) {
    let now = time.elapsed_secs();
    if now - *last < EVERY {
        return;
    }
    *last = now;
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    if !coop.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    let players = players(&coop);
    let distance = settings().see_distance;
    nvf_play::script::with_world(rt, sim, |rt| {
        let game = &mut rt.game;
        game.scan_respawn_clocks();
        let hours = hours(game);
        let due: Vec<(FormId, ClockKind)> = game.respawn_pending(hours).into_iter().filter(|p| p.left <= 0.0).map(|p| (p.reference, p.kind)).collect();
        for (r, kind) in due {
            if game.respawn_waits(r, kind).is_some() {
                continue;
            }
            let placed = game.world.placed;
            if game.respawn_places(r, kind).into_iter().any(|(cell, pos)| seen(placed, &players, cell, pos, distance)) {
                continue;
            }
            match game.respawn_object(r, kind) {
                Some(done) => after_reset(&coop, game, &done, ""),
                None => debug!("respawn: {r}'s {} clock stopped: nothing to reset", kind.word()),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_default_to_the_plugins_hours_and_zones_minimum() {
        let s = Settings::default();
        assert_eq!((s.npc_hours, s.container_hours, s.lock_hours), (None, None, None));
        assert!(s.zone_min);
        assert_eq!(s.see_distance, DEFAULT_SEE_DISTANCE);
    }
}
