//! Containers in the world filled by loot presets on their own (private fork,
//! docs/design/online-server.md §26.161; owner, 2026-12-17: the containers they put along the
//! trails in his plugin, Editor IDs beginning `MPtrailscontainer`, "need their loot").
//!
//! A preset of the loot file (§26.33) that has `containers = ['<Editor ID beginning>', ...]`
//! fills every placed container whose Editor ID, or its base's, begins with one of them
//! (any case), by Editor ID, never by FormID, so a plugin's new containers need no number:
//!
//! - **When**: a container still as its plugin made it (no contents of its own in the
//!   server's world: never filled, or made anew since) is emptied and given a roll of its
//!   preset, at the server's start and again whenever it is made anew. A container a player
//!   took from keeps what is left until then.
//! - **Made anew**: the world respawn's container clock (`respawn`, §26.28: `[respawn]`
//!   `container-hours`, the plugins' `iHoursToRespawnCell` when none, 72 game hours), out of
//!   every player's sight, or the original's cell reset. The bases of the containers found
//!   respawn on the server (`SetContainerRespawns 1`, for the run) whatever their plugin's
//!   Respawns flag, so their clock runs.
//! - **Kept**: each fill is one operation of the database (the container's rows as they
//!   are, §26.45), so a restart neither loses nor rolls it again.
//! - A container two presets name takes the first. Log: `world loot: ...`.

use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;

/// Seconds between the rounds.
const EVERY: f32 = 5.0;

/// The containers the world respawn made anew since the last round (`respawn::after_reset`):
/// each is filled at the next round, at once, whatever state it has by then. Since §26.197 a
/// container is made anew with a player beside it, and what that player is told of it (the
/// containers near, their windows) gives it a state with no contents before the round
/// comes: it stayed empty for good (found in batch 25's live check, §26.201).
static ANEW: std::sync::Mutex<Vec<FormId>> = std::sync::Mutex::new(Vec::new());

/// The world respawn made container `r` anew: its preset's roll is due.
pub(in crate::online) fn made_anew(r: FormId) {
    // Bounded: a server with no such preset never takes them.
    if let Ok(mut a) = ANEW.lock() {
        if a.len() < 4096 {
            a.push(r);
        }
    }
}

/// The server's state of it.
#[derive(Resource, Default)]
pub struct WorldLoot {
    last: f32,
    /// The containers found (once, the world there): each with its preset's place in the
    /// loot file.
    found: Option<Vec<(FormId, usize)>>,
    rng: Option<super::loot::Rng>,
    /// Which reading of the loot file `found` is of (`rules`).
    turn: u32,
}

/// Whether Editor ID `edid` begins with one of `starts` (any case).
fn named(starts: &[String], edid: &str) -> bool {
    starts.iter().any(|s| edid.len() >= s.len() && edid.is_char_boundary(s.len()) && edid[..s.len()].eq_ignore_ascii_case(s))
}

/// The placed containers each preset names (module notes), their bases made to respawn.
fn find(game: &mut fnv_game::Game<'_>, presets: &[super::loot::Preset]) -> Vec<(FormId, usize)> {
    let placed = game.world.placed;
    let forms = game.world.forms;
    let mut out = Vec::new();
    let mut per = vec![0usize; presets.len()];
    let mut bases = std::collections::BTreeSet::new();
    for (r, p) in &placed.refs {
        if &p.sig != b"REFR" || forms.sig(p.base).as_ref() != Some(b"CONT") {
            continue;
        }
        let base_edid = game.data.edid_of.get(&p.base);
        let Some(i) = presets.iter().position(|x| !x.containers.is_empty() && (p.edid.as_deref().is_some_and(|e| named(&x.containers, e)) || base_edid.is_some_and(|e| named(&x.containers, e)))) else { continue };
        out.push((*r, i));
        per[i] += 1;
        bases.insert(p.base);
    }
    for &b in &bases {
        game.world.set_container_respawns(b, true);
    }
    for (i, x) in presets.iter().enumerate().filter(|(_, x)| !x.containers.is_empty()) {
        if per[i] == 0 {
            warn!("world loot: [{}]: no placed container's Editor ID, nor its base's, begins with {} (is its plugin loaded?)", x.name, x.containers.join(" or "));
        } else {
            info!("world loot: [{}]: {} containers ({}), filled while as their plugin made them", x.name, per[i], x.containers.join(", "));
        }
    }
    out.sort();
    out
}

/// The server, every few seconds (module notes).
pub(in crate::online) fn world_loot_server(time: Res<Time>, mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, mut st: ResMut<WorldLoot>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let now = time.elapsed_secs();
    if now - st.last < EVERY && ANEW.lock().is_ok_and(|a| a.is_empty()) {
        return;
    }
    st.last = now;
    let turn = super::loot::PRESETS.turn();
    if st.turn != turn {
        st.turn = turn;
        st.found = None;
    }
    let presets = super::loot::presets();
    if !presets.iter().any(|p| !p.containers.is_empty()) {
        return;
    }
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    // After the containers the database keeps are on the world: a fill is not undone, and
    // a container kept is not filled again.
    if !online_state.stash.kept_put() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let st = &mut *st;
    if st.found.is_none() {
        st.found = Some(nvf_play::script::with_world(rt, sim, |rt| find(&mut rt.game, presets)));
    }
    let Some(found) = st.found.as_ref() else { return };
    // Still as their plugin made them (no contents of their own in the world), or made anew
    // by the world respawn since the last round.
    let anew: Vec<FormId> = ANEW.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    let due: Vec<(FormId, usize)> = found.iter().copied().filter(|(r, _)| sim.world.peek(*r).is_none_or(|s| !s.deleted() && (s.inventory.is_none() || anew.contains(r)))).collect();
    if due.is_empty() {
        return;
    }
    let rng = st.rng.get_or_insert_with(super::loot::Rng::new);
    let due: Vec<(FormId, &super::loot::Preset)> = due.into_iter().map(|(r, i)| (r, &presets[i])).collect();
    fill(&mut online_state, &mut chars, &mut persist, sim, rt, &due, rng, "world loot");
}

/// Every placed container whose Editor ID begins with `start` is emptied and given a roll of
/// `preset` now (a script's `nvf.world.fill`, package `who`); how many there are. With
/// `cells` those in them alone, where an empty `start` is all of them, named or not.
#[allow(clippy::too_many_arguments)]
pub(super) fn fill_now(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, start: &str, cells: Option<&std::collections::BTreeSet<FormId>>, preset: &super::loot::Preset, who: &str) -> usize {
    let starts = [start.to_string()];
    let due: Vec<(FormId, &super::loot::Preset)> = sim.world.placed.refs.iter().filter(|(_, p)| &p.sig == b"REFR" && cells.is_none_or(|c| p.cell.is_some_and(|at| c.contains(&at))) && ((start.is_empty() && cells.is_some()) || p.edid.as_deref().is_some_and(|e| named(&starts, e))) && sim.forms.sig(p.base).as_ref() == Some(b"CONT")).map(|(r, _)| (*r, preset)).collect();
    if !due.is_empty() {
        fill(online_state, chars, persist, sim, rt, &due, &mut super::loot::Rng::new(), &format!("lua[{who}]"));
    }
    due.len()
}

/// A roll of `preset` put into container `r` beside what it holds (a capture point's chest,
/// `captures`), kept as one operation.
#[allow(clippy::too_many_arguments)]
pub(super) fn add_to(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, r: FormId, preset: &super::loot::Preset, rng: &mut super::loot::Rng, who: &str) {
    put(online_state, chars, persist, sim, rt, &[(r, preset)], rng, who, false);
}

/// Empty each container and give it a roll of its preset; each fill kept as one operation.
#[allow(clippy::too_many_arguments)]
pub(super) fn fill(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, due: &[(FormId, &super::loot::Preset)], rng: &mut super::loot::Rng, who: &str) {
    put(online_state, chars, persist, sim, rt, due, rng, who, true);
}

/// Give each container a roll of its preset, emptied first with `empty`; each kept as one
/// operation.
#[allow(clippy::too_many_arguments)]
fn put(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, due: &[(FormId, &super::loot::Preset)], rng: &mut super::loot::Rng, who: &str, empty: bool) {
    let filled: Vec<FormId> = nvf_play::script::with_world(rt, sim, |rt| {
        let game = &mut rt.game;
        let mut filled = Vec::new();
        for &(r, preset) in due {
            if empty {
                let _ = game.world.remove_all_items(r);
            }
            let got = super::loot::give(game, r, preset, rng, who);
            // One made at run time (`stocks`) is in the world's states alone.
            let (base, cell) = game.world.placed.get(r).map(|p| (p.base, p.cell)).or_else(|| game.world.peek(r).map(|s| (s.base, s.cell))).unwrap_or((r, None));
            info!("{who}: {} {r} ({}) from [{}]: {}", game.data.name(base), cell.map_or_else(|| "?".into(), |c| game.data.name(c)), preset.name, if got.is_empty() { "nothing this time".into() } else { got.join(", ") });
            filled.push(r);
        }
        filled
    });
    // Each fill kept as one operation, the container's rows as they are now (§26.45), and
    // a player who has it open sees it anew.
    use super::ops::{Command, Holder, Live};
    for r in filled {
        online_state.stash.touched(r.0, false);
        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Default::default() };
        persist.ops.keep(&mut live, Command::new("loot", "server", format!("{:#010X}: {who}", r.0), fnv_game::online::ops::Plan::new()).rows_of(Holder::Container(r)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_editor_id_is_named_by_its_beginning_in_any_case() {
        let starts = vec!["MPtrailscontainer".to_string()];
        assert!(named(&starts, "MPtrailscontainer"));
        assert!(named(&starts, "MPtrailscontainer01"));
        assert!(named(&starts, "mptrailsContainer_Ammo"));
        assert!(!named(&starts, "MPtrails"));
        assert!(!named(&starts, "NVMPtrailscontainer"));
        assert!(!named(&[], "MPtrailscontainer"));
    }
}
