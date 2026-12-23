//! Who knows of each player, told its game (docs/design/online-server.md §26.252).
//!
//! A player's game runs no actor's AI, so none of its actors measures the player: every hit
//! made crouched was a sneak attack there, and the HUD's word was `[HIDDEN]` in front of an
//! enemy's eyes, while the server judged the same hit by its own detection (`hits`, §26.37)
//! and took less. So the server tells it: the living actors that detect its stand-in now, and
//! those it fought lately ([`Hits::knows_of`], the rule the server's own judgement goes by).
//! No player is among them: another player is never sneak attacked.
//!
//! Looked at every [`EVERY`]; told when the list changes, and every [`AGAIN_EVERY`] while the
//! player sneaks (a list lost with a stream that started again, a hit its game counted that
//! the server did not take).
//!
//! [`Hits::knows_of`]: super::hits::Hits::knows_of

use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::detection::Band;
use fnv_sim::FormId;
use nvf_net::net::flag;
use nvf_net::repl::{self, Effect};
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};

/// How often the lists are looked at (seconds) [design: about a detection measurement].
const EVERY: f32 = 0.25;
/// How often a sneaking player is told its list again (seconds) [design].
const AGAIN_EVERY: f32 = 5.0;

/// What each player was last told, and when.
pub(super) type Told = BTreeMap<SessionId, (Vec<u32>, f32)>;

/// Whether list `now_by` is to be told, `told` the last and when: a change, or a while since
/// while it sneaks. One never told has an empty list to hear of too: its game goes by the
/// server's word from then on.
fn due(told: Option<&(Vec<u32>, f32)>, now_by: &[u32], sneaking: bool, now: f32) -> bool {
    told.is_none_or(|(by, at)| by != now_by || (sneaking && now - at >= AGAIN_EVERY))
}

/// The server (module notes).
pub(super) fn tell_noticed(time: Res<Time>, online_state: Res<OnlineState>, vet: Res<crate::online::ServerChecks>, sessions: Res<crate::online::Sessions>, sim: Option<Res<nvf_play::sim::SimState>>, script: Option<Res<nvf_play::script::ScriptState>>, mut last: Local<(f32, Told)>) {
    let now = time.elapsed_secs();
    let (at, told) = &mut *last;
    if now - *at < EVERY {
        return;
    }
    *at = now;
    told.retain(|s, _| sessions.live(*s));
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let (Some(sim), Some(rt)) = (sim.as_deref(), script.as_deref().and_then(|s| s.rt.as_ref())) else { return };
    let g = &rt.game;
    // Who detects each player's stand-in, in one pass over the pairs.
    let mut by: BTreeMap<FormId, BTreeSet<FormId>> = BTreeMap::new();
    for ((detector, target), (d, _)) in &g.detection.pairs {
        if d.band == Band::Detected && g.is_online_actor(*target) {
            by.entry(*target).or_default().insert(*detector);
        }
    }
    let actor = |r: FormId| sim.world.peek(r).is_some_and(|s| matches!(sim.world.forms.sig(s.base).as_ref().map(|s| &s[..]), Some(b"NPC_" | b"CREA")));
    for e in sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()) {
        let Some(p) = online_state.peers.of(e.id) else { continue };
        let Some(me) = p.actor else { continue };
        let mut list = by.remove(&me).unwrap_or_default();
        list.extend(vet.hits.foes(me, now));
        let list: Vec<u32> = list.into_iter().filter(|&r| !g.is_any_player(r) && !g.is_dead(r) && actor(r)).map(|r| r.0).take(repl::NOTICED_MAX).collect();
        let sneaking = p.samples.back().is_some_and(|(_, s)| s.has(flag::SNEAKING));
        if !due(told.get(&e.id), &list, sneaking, now) {
            continue;
        }
        for item in repl::pack_effects(&[Effect::Noticed { by: list.clone() }], super::replication::ITEM) {
            link.send_to(e.id, item);
        }
        told.insert(e.id, (list, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_told_when_it_changes_and_again_to_who_sneaks() {
        assert!(due(None, &[], false, 0.0), "never told: that nobody knows of it too");
        let told = (vec![7], 10.0);
        assert!(!due(Some(&told), &[7], false, 60.0));
        assert!(due(Some(&told), &[], false, 10.25));
        assert!(due(Some(&told), &[7, 8], false, 10.25));
        assert!(!due(Some(&told), &[7], true, 12.0));
        assert!(due(Some(&told), &[7], true, 15.0));
    }
}
