//! The server's side of [`crate::online::standing`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::standing::*;
use crate::online::{roles, OnlineState};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Effect};
use std::collections::BTreeSet;

/// The server, each frame (module notes): its world's Hardcore mode, the stand-ins in
/// godmode, and each player told what changed.
pub fn standing_server(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, sessions: Res<crate::online::Sessions>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut ghosted: Local<BTreeSet<FormId>>) {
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
    // Their hits cost no rounds (`online::server::hits`, §26.281).
    for (id, _) in online_state.peers.slots() {
        if let Some(s) = sessions.session(id).filter(|s| roles::is_god(&sessions, *s)) {
            chars.characters.god_seen(s);
        }
    }
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        if rt.game.online_gods != gods {
            info!("standing: stand-ins in godmode: {gods:?}");
            rt.game.online_gods = gods;
        }
        // An invisible admin's stand-in is a ghost (§26.154): no NPC detects or fights it,
        // shots pass through it. Only the ghosts made here are made plain again (a test's
        // `NVF_SERVER_TEST_UNSEEN` ghosts stay).
        let hidden: BTreeSet<FormId> = online_state.peers.slots().filter(|(id, _)| sessions.session(*id).is_some_and(|s| roles::is_hidden(&sessions, s))).filter_map(|(_, p)| p.actor).collect();
        for &a in hidden.difference(&ghosted) {
            rt.game.extra.entry(a).or_default().ghost = true;
            info!("standing: stand-in {:#010X} is a ghost: its admin is invisible", a.0);
        }
        for &a in ghosted.difference(&hidden) {
            if let Some(x) = rt.game.extra.get_mut(&a) {
                x.ghost = false;
            }
            info!("standing: stand-in {:#010X} is no ghost: its admin is seen again", a.0);
        }
        *ghosted = hidden;
        // A weapon's poison (§26.182) leaves with its player's stand-in.
        if !rt.game.online_weapon_poisons.is_empty() {
            let here: BTreeSet<FormId> = online_state.peers.slots().filter_map(|(_, p)| p.actor).collect();
            rt.game.online_weapon_poisons.retain(|(a, _), _| here.contains(a));
        }
    }
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    for (id, _) in online_state.peers.slots() {
        // Only a player logged in: before, its stream waits (online-server.md §26.2).
        let Some(s) = sessions.session(id).filter(|s| sessions.account(*s).is_some()) else { continue };
        let now = (hardcore, roles::is_god(&sessions, s), roles::fly_speed(&sessions, s).unwrap_or(0), roles::is_hidden(&sessions, s));
        let was = chars.standing_sent.get(&s).copied();
        if was == Some(now) {
            continue;
        }
        chars.standing_sent.insert(s, now);
        // The settings page's rules (§26.163), once when its stream starts: a count, then
        // each rule, in items of their own (a game before them drops them).
        if was.is_none() {
            let rows = super::server_settings();
            let mut effects = vec![Effect::SettingsFrom { count: rows.len().min(usize::from(u16::MAX)) as u16 }];
            effects.extend(rows.iter().map(|(key, value)| Effect::Setting { key: key.clone(), value: value.clone() }));
            for item in repl::pack_effects(&effects, super::replication::ITEM) {
                link.send_reliable(Some(id), item);
            }
            info!("standing: {} is told the settings page's {} rule(s)", online_state.peers[&id.into()].name, rows.len());
        }
        // An admin's modes (§26.154), an item of its own: a game before it drops it. To an
        // admin, and to one that had them (its admin taken away ends them).
        if roles::is_admin(&sessions, s) || now.2 != 0 || now.3 || was.is_some_and(|w| w.2 != 0 || w.3) {
            for item in repl::pack_effects(&[Effect::Admin { fly: now.2, hidden: now.3 }], super::replication::ITEM) {
                link.send_reliable(Some(id), item);
            }
        }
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
        // Which placed things stand still (§26.253), an item of its own too.
        for item in repl::pack_effects(&[Effect::Still { kinds: nvf_play::online::still_things::now() as u8 }], super::replication::ITEM) {
            link.send_reliable(Some(id), item);
        }
        // The voice chat's rule (§26.145), an item of its own too.
        for item in repl::pack_effects(&[super::voice::rule_effect()], super::replication::ITEM) {
            link.send_reliable(Some(id), item);
        }
    }
}
