//! The server's world respawn, per object (private fork, docs/design/online-server.md
//! §26.28, stage R1; owner decision 2026-12-05: a timer per object, not per cell).
//!
//! Every [`EVERY`] seconds the server's game starts and stops its objects' clocks
//! (`fnv_game::object_respawn`: dead actors with Respawn, respawning containers a player
//! changed (`stash`), opened authored locks), and resets each object whose clock ran out.
//! Mobs and loot (dead actors, containers, taken loose items) come back whoever stands by
//! ([`waits_unseen`], §26.197); a lock locks again and a body goes only when no player
//! can see it:
//!
//! - **Who sees what** [design, a start]: an object (its authored place, and for an actor
//!   where its body lies) in an interior is seen while a player is in that interior; one
//!   outdoors while a player in its worldspace stands within `see-distance` units of it.
//!   No line of sight is worked out.
//! - **The clocks' hours**: server.toml's `[respawn]` (`npc-hours`, `container-hours`,
//!   `lock-hours`), each the plugins' `iHoursToRespawnCell` (72 by default) when not
//!   given. The server's `time +<hours>` (`admin`) moves the clock on for a check.
//! - **Which containers** (`containers`, §26.229): `all` (the default), every container of
//!   authored loot a player changed (`fnv_game::Game::container_refills`), whatever its
//!   zone; `plugin`, only those whose base has the Respawns flag, as the original.
//! - **Which zones** (`zones`, §26.257): `all` (the default), the dead, taken items,
//!   bodies and locks follow their clocks in an encounter zone that never resets too (the
//!   vaults 3, 11, 19, 22 and 34 are such zones); `plugin`, they stay as they are there, as
//!   in the original. Containers have their own setting.
//! - **What is kept**: a reset actor's or container's rows in the database (a body or a
//!   container players changed, `stash`) are forgotten, so a restart does not put the old
//!   contents back on the new ones.
//! - **Stage R2** (§26.29): taken authored loose items come back after `item-hours` when
//!   `items = on` (off by default); placed actors without Respawn come back after
//!   `unique-hours` when `unique = on` (the default); bodies that will not come back go after
//!   `corpse-cleanup-hours` game hours (72; 0 keeps them); loose items dropped by players
//!   or by the dead (`player_drop`, `dropped_by`) go after `dropped-minutes` real minutes
//!   (30; 0 keeps them), unseen like the rest. The dropped items' minutes are counted from
//!   when this run first saw them (not saved: a restart counts them again).
//! - **Ash and goo piles** (§26.311): one goes `ash-minutes` real minutes after this run first
//!   saw it lying (10; 0 leaves it until its NPC is back or taken away), one whose NPC has
//!   nothing left after [`EMPTY_PILE_AFTER`], and one whose NPC is alive again or was taken
//!   away (its body cleared, a script's `despawn`, a place reset) at the next round. Whoever
//!   stands by, as with players' bodies (`life`). What is left on the NPC goes with its pile
//!   (the body itself is not seen), so one with a quest item waits for its NPC.
//! - **Zones' levels** (`zone-level`): `min` (the default) gives a zone entered for the
//!   first time its minimum level, not that of the player whose area loaded it; `first`
//!   keeps the original's rule (`fnv_game::Game::zone_level_min`).
//!
//! The original's cell reset still runs for cells nobody is in (`fnv_game::respawn`);
//! the two never reset one object twice (`fnv_game::object_respawn`). An object in a cell
//! no player's area holds is reset by its own clock too (§26.197): it does not wait for
//! the cell reset, which an interior visited often never has.
//!
//! Log: `respawn: ...`, one line a reset.

use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::ash_piles::PileOf;
use fnv_game::object_respawn::{ObjectReset, RespawnHours};
use fnv_sim::respawn_clocks::ClockKind;
use fnv_sim::FormId;
use nvf_net::net::Place;
use std::sync::OnceLock;

/// Seconds between the clocks' rounds.
const EVERY: f32 = 2.0;
/// Units within which a player outdoors sees an object, by default [design: one exterior
/// cell's width].
pub const DEFAULT_SEE_DISTANCE: f32 = 4096.0;

/// Seconds the ash or goo pile of an NPC with nothing left on it lies [design: as an empty
/// player's body, `life::EMPTY_AFTER`].
const EMPTY_PILE_AFTER: f32 = super::life::EMPTY_AFTER;

/// server.toml's `[respawn]` (main, at start).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub npc_hours: Option<f64>,
    pub container_hours: Option<f64>,
    /// Containers of authored loot come back without the Respawns flag too
    /// (`containers = all`, §26.229).
    pub containers_all: bool,
    /// Zones that never reset hold back no actor, taken item, body or lock (`zones = all`,
    /// §26.257).
    pub zones_all: bool,
    pub lock_hours: Option<f64>,
    pub see_distance: f32,
    /// Zones take their minimum level (`zone-level = min`).
    pub zone_min: bool,
    /// Taken authored loose items come back (`items = on`), after `item_hours`.
    pub items: bool,
    pub item_hours: Option<f64>,
    /// Real minutes a dropped item lies before it goes (0: never).
    pub dropped_minutes: f32,
    /// Real minutes an ash or goo pile lies before it goes (0: as long as its NPC's body).
    pub ash_minutes: f32,
    /// Game hours a body that will not come back lies before it goes (0: never).
    pub corpse_hours: f64,
    /// Placed actors without Respawn come back too (`unique = on`), after `unique_hours`.
    pub unique: bool,
    pub unique_hours: f64,
}

/// `dropped-minutes` by default.
pub const DEFAULT_DROPPED_MINUTES: f32 = 30.0;
/// `ash-minutes` by default [design: as a player's body, `corpse-minutes`].
pub const DEFAULT_ASH_MINUTES: f32 = 10.0;
/// `unique-hours` by default.
pub const DEFAULT_UNIQUE_HOURS: f64 = 72.0;
/// `corpse-cleanup-hours` by default.
pub const DEFAULT_CORPSE_HOURS: f64 = 72.0;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            npc_hours: None,
            container_hours: None,
            containers_all: true,
            zones_all: true,
            lock_hours: None,
            see_distance: DEFAULT_SEE_DISTANCE,
            zone_min: true,
            items: false,
            item_hours: None,
            dropped_minutes: DEFAULT_DROPPED_MINUTES,
            ash_minutes: DEFAULT_ASH_MINUTES,
            corpse_hours: DEFAULT_CORPSE_HOURS,
            unique: true,
            unique_hours: DEFAULT_UNIQUE_HOURS,
        }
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

/// `dropped-minutes`.
pub(in crate::online) fn dropped_minutes() -> f32 {
    settings().dropped_minutes
}

/// `ash-minutes`.
pub(in crate::online) fn ash_minutes() -> f32 {
    settings().ash_minutes
}

/// Units within which a player outdoors sees an object.
pub(in crate::online) fn see_distance() -> f32 {
    settings().see_distance
}

/// Whether zones take their minimum level on this server (`server_setup`).
pub(in crate::online) fn zone_level_min() -> bool {
    settings().zone_min
}

/// Whether containers without the Respawns flag come back too (`server_setup`, §26.229).
pub(in crate::online) fn containers_all() -> bool {
    settings().containers_all
}

/// Whether the dead come back in zones that never reset too (`server_setup`, §26.257).
pub(in crate::online) fn zones_all() -> bool {
    settings().zones_all
}

/// The hours each kind of clock runs: the settings', else the plugins' cell respawn delay.
pub(in crate::online) fn hours(game: &fnv_game::Game<'_>) -> RespawnHours {
    let s = settings();
    let cell = f64::from(game.world.respawn_hours());
    RespawnHours { died: s.npc_hours.unwrap_or(cell), opened: s.container_hours.unwrap_or(cell), unlocked: s.lock_hours.unwrap_or(cell), taken: s.item_hours.unwrap_or(cell), corpse: s.corpse_hours, unique: s.unique_hours }
}

/// Which of stage R2's clocks run.
fn rules() -> fnv_game::object_respawn::ScanRules {
    let s = settings();
    fnv_game::object_respawn::ScanRules { items: s.items, corpses: s.corpse_hours > 0.0, unique: s.unique }
}

/// The dropped items seen lying, by reference, with when each was first seen (module
/// notes); read by the `respawn` command.
static LITTER: std::sync::Mutex<std::collections::BTreeMap<FormId, std::time::Instant>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The dropped items counted and the oldest one's minutes, for `respawn`.
pub(in crate::online) fn litter_summary() -> (usize, f32) {
    let l = LITTER.lock().map(|l| l.clone()).unwrap_or_default();
    (l.len(), l.values().map(|t| t.elapsed().as_secs_f32() / 60.0).fold(0.0, f32::max))
}

/// The piles seen lying, by reference, with when each was first seen (module notes).
static PILES: std::sync::Mutex<std::collections::BTreeMap<FormId, std::time::Instant>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The piles counted and the oldest one's minutes, for `respawn`.
pub(in crate::online) fn piles_summary() -> (usize, f32) {
    let l = PILES.lock().map(|l| l.clone()).unwrap_or_default();
    (l.len(), l.values().map(|t| t.elapsed().as_secs_f32() / 60.0).fold(0.0, f32::max))
}

/// Why a pile that has lain `lain` seconds goes now, if it does (module notes).
fn pile_goes(of: PileOf, lain: f32, minutes: f32) -> Option<&'static str> {
    match of {
        PileOf::Gone(_) => Some("its NPC is alive again or gone"),
        PileOf::Body { empty: true, .. } if lain >= EMPTY_PILE_AFTER => Some("nothing is left in it"),
        PileOf::Body { quest: true, .. } => None,
        _ if minutes > 0.0 && lain >= minutes * 60.0 => Some("its time is over"),
        _ => None,
    }
}

/// Take away the ash and goo piles whose time is over (module notes).
fn clear_piles(game: &mut fnv_game::Game<'_>) {
    let Ok(mut seen_at) = PILES.lock() else { return };
    let lying = game.ash_piles_lying();
    let keep: std::collections::BTreeSet<FormId> = lying.iter().map(|x| x.0).collect();
    seen_at.retain(|id, _| keep.contains(id));
    for (pile, of) in lying {
        let lain = seen_at.entry(pile).or_insert_with(std::time::Instant::now).elapsed().as_secs_f32();
        let Some(why) = pile_goes(of, lain, settings().ash_minutes) else { continue };
        if game.clear_ash_pile(pile) {
            seen_at.remove(&pile);
            let whose = match of {
                PileOf::Body { actor, .. } | PileOf::Gone(actor) => format!(" of {actor}"),
                PileOf::Unknown => String::new(),
            };
            info!("respawn: ash pile {pile}{whose} cleared, {:.1} min after it was first seen lying: {why}", lain / 60.0);
        }
    }
}

/// Whether `s` is a loose item a player or a dead actor dropped.
fn litter(world: &fnv_sim::World<'_>, id: FormId, s: &fnv_sim::world::RefState) -> bool {
    id.is_dynamic() && !s.deleted() && !s.shot && (s.player_drop || s.dropped_by.is_some()) && world.forms.item(s.base).is_some()
}

/// The players' places and feet.
pub(in crate::online) fn players(online_state: &OnlineState) -> Vec<(Place, [f32; 3])> {
    online_state.peers.values().filter(|p| !p.lost).filter_map(|p| p.samples.back()).map(|(_, s)| (s.place, s.feet)).collect()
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

/// Whether a `kind` clock that ran out still waits until no player sees its object
/// (§26.197; owner, 2026-12-18: "loot and mobs must always respawn, even with a player
/// beside them"): mobs back alive, containers' contents and taken loose items do not wait;
/// a lock locking again and a body taken away do.
pub(in crate::online) fn waits_unseen(kind: ClockKind) -> bool {
    matches!(kind, ClockKind::Unlocked | ClockKind::Corpse)
}

/// A reset done: its log line, and its database rows forgotten.
pub(in crate::online) fn after_reset(chars: &crate::online::ServerCharacters, game: &fnv_game::Game<'_>, r: &ObjectReset, why: &str) {
    if super::scripting::on() {
        let reference = game.data.edid_of.get(&r.reference).cloned().unwrap_or_else(|| format!("{:08X}", r.reference.0));
        super::scripting::emit(nvf_lua::Event::ObjectRespawn { reference });
    }
    let what = match r.kind {
        ClockKind::Died | ClockKind::Unique => "back alive at its place",
        ClockKind::Opened => "back to its contents",
        ClockKind::Unlocked => "locked again",
        ClockKind::Taken => "lies at its place again",
        ClockKind::Corpse => "taken away with what it carried",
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
    // A container the loot presets fill is given its roll again (`world_loot`).
    if matches!(r.kind, ClockKind::Opened) {
        super::world_loot::made_anew(r.reference);
    }
    // A start on an older snapshot resets it again (§26.54).
    if let Some(store) = chars.characters.store() {
        store.fact(super::revisions::Fact::Reset(r.kind).row(r.reference, super::revisions::current()));
    }
    if matches!(r.kind, ClockKind::Died | ClockKind::Opened | ClockKind::Corpse | ClockKind::Unique) {
        if let Some(store) = chars.characters.store() {
            store.forget_items(nvf_store::OWNER_CONTAINER, &crate::online::server::stash::owner(r.reference.0));
        }
    }
    // A taken item that lies again is no longer kept as taken (§26.45).
    if r.kind == ClockKind::Taken {
        if let Some(store) = chars.characters.store() {
            store.set_loose(Vec::new(), vec![r.reference.0], false);
        }
    }
}

/// Everything of `cells` (one cell, or a worldspace's: §26.209) with a respawn clock back
/// as authored now, seen or not (a script's `nvf.world.reset_cell`, §26.205): the clocks
/// are looked for first, so what was emptied or killed a moment ago is among them. How
/// many objects were reset.
pub(in crate::online) fn reset_cell(chars: &crate::online::ServerCharacters, game: &mut fnv_game::Game<'_>, cells: &std::collections::BTreeSet<FormId>, why: &str) -> usize {
    game.scan_respawn_clocks(rules());
    let due: Vec<(FormId, ClockKind)> = game.respawn_pending(hours(game)).into_iter().filter(|p| game.respawn_places(p.reference, p.kind).iter().any(|(c, _)| c.is_some_and(|c| cells.contains(&c)))).map(|p| (p.reference, p.kind)).collect();
    let mut n = 0;
    for (r, kind) in due {
        if let Some(done) = game.respawn_object(r, kind) {
            after_reset(chars, game, &done, why);
            n += 1;
        }
    }
    n
}

/// What was made at run time and lies in `cells` goes (a script's `nvf.world.reset_cell`,
/// §26.234): every loose item, whoever dropped it (a player, the dead, a mine laid), the
/// dead, and the bags of dead players with what is in them. `players`: the players'
/// stand-ins, which stay. The rows the database keeps of them go too. How many went.
pub(in crate::online) fn sweep_cell(chars: &crate::online::ServerCharacters, game: &mut fnv_game::Game<'_>, cells: &std::collections::BTreeSet<FormId>, players: &std::collections::BTreeSet<FormId>) -> usize {
    let there: Vec<(FormId, FormId)> = game.world.created().filter(|(_, s)| !s.deleted() && !s.shot && s.cell.is_some_and(|c| cells.contains(&c))).map(|(id, s)| (id, s.base)).collect();
    let mut loose = Vec::new();
    let mut n = 0;
    for (id, base) in there {
        let item = game.world.forms.item(base).is_some();
        let holder = base == crate::online::life::BODY || (!players.contains(&id) && game.is_dead(id));
        if !(item || holder) || game.world.set_deleted(id, true).is_err() {
            continue;
        }
        n += 1;
        if item {
            loose.push(id.0);
        } else if let Some(store) = chars.characters.store() {
            store.forget_items(nvf_store::OWNER_CONTAINER, &crate::online::server::stash::owner(id.0));
        }
    }
    if let Some(store) = chars.characters.store().filter(|_| !loose.is_empty()) {
        store.set_loose(Vec::new(), loose, false);
    }
    n
}

/// Each frame on a server (module notes).
pub(in crate::online) fn world_respawn(time: Res<Time<Real>>, mut online_state: ResMut<OnlineState>, chars: Res<crate::online::ServerCharacters>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, (mut last, mut looked): (Local<f32>, Local<super::revisions::Seen>)) {
    let chars = &*chars;
    let now = time.elapsed_secs();
    if now - *last < EVERY {
        return;
    }
    *last = now;
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) || !super::housing::cells_known() {
        return;
    }
    let players = players(&online_state);
    let distance = settings().see_distance;
    let mut refilled = Vec::new();
    nvf_play::script::with_world(rt, sim, |rt| {
        let game = &mut rt.game;
        let before = game.world.respawn_clocks().clone();
        game.scan_respawn_clocks(rules());
        // The clocks started since the last round are the world's facts (§26.54): a dead
        // actor's with its body as it lies and its contents as rows (a weapon it dropped
        // that a player took is not in it again after a start on an older snapshot).
        if let Some(store) = chars.characters.store() {
            use super::revisions::{current, on_death, started, Fact};
            for (r, kind, days) in started(&before, game.world.respawn_clocks()) {
                let mut body = None;
                if on_death(kind) {
                    if let Some(s) = game.world.peek(r) {
                        body = Some((s.cell, s.pos));
                        if let Some(inv) = s.inventory.as_ref() {
                            store.save_items(nvf_store::OWNER_CONTAINER, &crate::online::server::stash::owner(r.0), crate::online::server::stash::rows_of(inv));
                        }
                    }
                }
                store.fact(Fact::Started { kind, days, body }.row(r, current()));
            }
            // Doors, quests' stages and flags, quest scripts' variables (§26.60): what
            // changed since the last look. Before, up to a snapshot's 5 minutes of them
            // were lost in a fall.
            let facts = looked.look(game, now);
            if !facts.is_empty() {
                debug!("revisions: {} facts of doors, quests and variables kept", facts.len());
            }
            for (r, f) in facts {
                store.fact(f.row(r, current()));
            }
        }
        let hours = hours(game);
        let due: Vec<(FormId, ClockKind)> = game.respawn_pending(hours).into_iter().filter(|p| p.left <= 0.0).map(|p| (p.reference, p.kind)).collect();
        for (r, kind) in due {
            if game.respawn_waits(r, kind).is_some() {
                continue;
            }
            let placed = game.world.placed;
            if waits_unseen(kind) && game.respawn_places(r, kind).into_iter().any(|(cell, pos)| seen(placed, &players, cell, pos, distance)) {
                continue;
            }
            match game.respawn_object(r, kind) {
                Some(done) => {
                    after_reset(chars, game, &done, "");
                    if kind == ClockKind::Opened {
                        refilled.push(r);
                    }
                }
                None => debug!("respawn: {r}'s {} clock stopped: nothing to reset", kind.word()),
            }
        }
        // After the resets: a body taken away just now takes its pile with it.
        clear_piles(game);
    });
    // A player who has it open sees the new contents, rolled now (a container made anew has
    // none until something reads it), not the old ones it could no longer take (§26.229).
    for r in refilled {
        if online_state.stash.watchers.contains_key(&r.0) {
            let _ = sim.world.get(r);
            online_state.stash.touched(r.0, false);
        }
    }
    // Dropped items (module notes).
    let minutes = settings().dropped_minutes;
    let Ok(mut seen_at) = LITTER.lock() else { return };
    if minutes <= 0.0 {
        seen_at.clear();
        return;
    }
    let lying: Vec<(FormId, Option<FormId>, [f32; 3])> = sim.world.changed().filter(|(id, s)| litter(&sim.world, *id, s)).map(|(id, s)| (id, s.cell, s.pos)).collect();
    let keep: std::collections::BTreeSet<FormId> = lying.iter().map(|x| x.0).collect();
    seen_at.retain(|id, _| keep.contains(id));
    for (id, cell, pos) in lying {
        let lain = seen_at.entry(id).or_insert_with(std::time::Instant::now).elapsed().as_secs_f32();
        if lain < minutes * 60.0 || seen(sim.world.placed, &players, cell, pos, distance) {
            continue;
        }
        let base = sim.world.peek(id).map_or(id, |s| s.base);
        if sim.world.set_deleted(id, true).is_ok() {
            seen_at.remove(&id);
            // Its row goes with it (§26.45): a restart does not put it back.
            if let Some(store) = chars.characters.store() {
                store.set_loose(Vec::new(), vec![id.0], false);
            }
            info!("respawn: dropped {} {id} cleared, {:.0} min after it was first seen lying", sim.name(base).unwrap_or("?"), lain / 60.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_default_to_the_plugins_hours_and_zones_minimum() {
        let s = Settings::default();
        assert_eq!((s.npc_hours, s.container_hours, s.lock_hours), (None, None, None));
        assert!(s.zone_min);
        assert!(s.containers_all);
        assert!(s.zones_all);
        assert_eq!(s.see_distance, DEFAULT_SEE_DISTANCE);
        assert_eq!(s.ash_minutes, DEFAULT_ASH_MINUTES);
    }

    #[test]
    fn a_pile_goes_with_its_npc_once_emptied_or_after_its_minutes() {
        let body = |empty| PileOf::Body { actor: FormId(0x0010_0000), empty, quest: false };
        assert!(pile_goes(PileOf::Gone(FormId(0x0010_0000)), 0.0, 10.0).is_some());
        assert!(pile_goes(body(true), EMPTY_PILE_AFTER - 1.0, 10.0).is_none());
        assert!(pile_goes(body(true), EMPTY_PILE_AFTER, 10.0).is_some());
        assert!(pile_goes(body(false), 599.0, 10.0).is_none());
        assert!(pile_goes(body(false), 600.0, 10.0).is_some());
        assert!(pile_goes(PileOf::Unknown, 600.0, 10.0).is_some());
        assert!(pile_goes(PileOf::Body { actor: FormId(0x0010_0000), empty: false, quest: true }, 1.0e6, 10.0).is_none());
        // 0: as long as the body lies.
        assert!(pile_goes(body(false), 1.0e6, 0.0).is_none());
        assert!(pile_goes(PileOf::Gone(FormId(0x0010_0000)), 0.0, 0.0).is_some());
    }
}
