//! The server's side of [`crate::online::standing`]: what only an online server runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::standing::*;
use crate::online::{roles, OnlineState};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Effect};
use std::collections::BTreeSet;

/// The server, each frame (module notes): its world's Hardcore mode, the stand-ins in
/// godmode, and each player told what changed.
pub fn standing_server(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, sessions: Res<crate::online::Sessions>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let hardcore = super::server_hardcore();
    if let Some(sim) = sim.as_deref_mut() {
        if sim.world.config().hardcore != hardcore {
            sim.world.set_hardcore(hardcore);
            info!("standing: the server's world plays in Hardcore mode {}", if hardcore { "on" } else { "off" });
        }
    }
    let gods: BTreeSet<FormId> = online_state.peers.slots().filter(|(id, _)| sessions.session(*id).is_some_and(|s| roles::is_god(&sessions, s))).filter_map(|(_, p)| p.actor).collect();
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        if rt.game.online_gods != gods {
            info!("standing: stand-ins in godmode: {gods:?}");
            rt.game.online_gods = gods;
        }
    }
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    for (id, _) in online_state.peers.slots() {
        // Only a player logged in: before, its stream waits (online-server.md §26.2).
        let Some(s) = sessions.session(id).filter(|s| sessions.account(*s).is_some()) else { continue };
        let now = (hardcore, roles::is_god(&sessions, s));
        if chars.standing_sent.get(&s) == Some(&now) {
            continue;
        }
        chars.standing_sent.insert(s, now);
        info!("standing: {} is told: Hardcore mode {}, godmode {}", online_state.peers[&id.into()].name, if now.0 { "on" } else { "off" }, if now.1 { "on" } else { "off" });
        for item in repl::pack_effects(&[Effect::Standing { hardcore: now.0, god: now.1 }], super::replication::ITEM) {
            link.send_reliable(Some(id), item);
        }
        // An item of its own: a game before §26.38 drops it and keeps the one above.
        for item in repl::pack_effects(&[Effect::TagRange { units: super::server_tag_range() }], super::replication::ITEM) {
            link.send_reliable(Some(id), item);
        }
        // So is this one (§26.141).
        let q = super::quick_use_rules();
        for item in repl::pack_effects(&[Effect::QuickUse { ap: q.ap.round().clamp(0.0, f32::from(u16::MAX)) as u16, cooldown_ms: (q.heal_cooldown * 1000.0).round().clamp(0.0, u32::MAX as f32) as u32 }], super::replication::ITEM) {
            link.send_reliable(Some(id), item);
        }
        // The voice chat's rule (§26.145), an item of its own too.
        for item in repl::pack_effects(&[super::voice::rule_effect()], super::replication::ITEM) {
            link.send_reliable(Some(id), item);
        }
    }
}
