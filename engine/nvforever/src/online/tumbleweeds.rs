//! No tumbleweeds online (online-server.md §26.240, the owner's word of 2026-12-22).
//!
//! The wind rolls a placed tumbleweed on for ever (`crate::tumble`), so the server sent
//! each one's place to every player near some 15 times a second, and each player's game
//! built its collision again as often [observed: a player's log, 20,280 times in 12
//! minutes, half of its lines]. They are scenery only, so they are taken out of the world
//! on both sides: disabled, which stops their drawing, their collision and their sending.
//!
//! On the server and in each player's game: the server's word of them comes only with
//! their cell, and until then a player would see them stand. Looked at each frame, since a
//! world restored (the server's snapshot, a join) brings its own flags. A game that leaves
//! its server gets them back. Offline play is as it was.

use super::*;

/// What the Editor ID of a tumbleweed's base starts with (lower case, as
/// `GameData::edids` has them): `TumbleweedNV` and `TumbleweedRanch01`
/// (docs/spec-notes/wind.md §1). By Editor ID, never by FormID.
const TUMBLEWEED: &str = "tumbleweed";

/// The placed tumbleweeds of the load order, found once, and those this game took out (all
/// but the ones disabled already).
#[derive(Default)]
pub(super) struct Tumbleweeds {
    found: Option<Vec<FormId>>,
    out: Vec<FormId>,
}

/// Online: every placed tumbleweed is disabled (module notes); a player's game that is on
/// no server any more enables those it disabled.
pub(super) fn no_tumbleweeds(online_state: Res<OnlineState>, script: Option<Res<nvf_play::script::ScriptState>>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut weeds: Local<Tumbleweeds>) {
    let (Some(rt), Some(sim)) = (script.as_deref().and_then(|s| s.rt.as_ref()), sim.as_mut()) else { return };
    if !(server() || online_state.server_heard()) {
        for r in std::mem::take(&mut weeds.out) {
            let _ = sim.world.set_enabled(r, true);
        }
        return;
    }
    if weeds.found.is_none() {
        let bases: std::collections::BTreeSet<FormId> = rt.game.data.edids.iter().filter(|(e, _)| e.starts_with(TUMBLEWEED)).map(|(_, id)| *id).collect();
        let found: Vec<FormId> = sim.world.placed.refs.iter().filter(|(_, p)| bases.contains(&p.base)).map(|(r, _)| *r).collect();
        info!("online: {} placed tumbleweeds are taken out of the world (none online)", found.len());
        weeds.found = Some(found);
    }
    let Tumbleweeds { found, out } = &mut *weeds;
    for &r in found.iter().flatten() {
        if !sim.world.is_enabled(r).unwrap_or(false) {
            continue;
        }
        // An enable parent would win over its own flag.
        if sim.world.placed.get(r).is_some_and(|p| p.enable_parent.is_some()) {
            sim.world.keep_own_enable(r);
        }
        if sim.world.set_enabled(r, false).is_ok() && !out.contains(&r) {
            out.push(r);
        }
    }
}
