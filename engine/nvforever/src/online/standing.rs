//! An online server's rules for its players' characters (docs/design/online-server.md
//! §26.25): Hardcore mode, the XP multiplier and an admin's godmode.
//!
//! - **Hardcore** (`--hardcore`, `hardcore` in server.toml): the server's world plays by it
//!   (the weight of ammunition, the effects whose conditions ask for it), and each player's
//!   game is told (`repl::Effect::Standing`) and plays by it whatever its own setting
//!   (`nvf_play::hardcore::force`): the needs (water, food, sleep) are still counted by the
//!   player's game (client-trust-gaps item 8), as before.
//! - **The XP multiplier** (`--xp-multiplier`, `xp-multiplier`): the XP the server's events
//!   give a player is multiplied before its perks (`characters::Kept::earned`); the player's
//!   game takes the server's total as before.
//! - **Godmode** (`online::roles`): an admin's stand-in in godmode takes no damage on the
//!   server (`fnv_game::Game::online_gods`), and its game is told so it takes none either
//!   (the game's own god mode, `tgm`'s: `nvf_play::combat::set_god_mode`).
//!
//! - **Name tags** (`--nametag-range`, `nametag-range`, §26.38): how far away the other
//!   players' name tags (and their bars) are seen at most, told each player with the
//!   above (`repl::Effect::TagRange`, an item of its own) and kept by its game whatever its
//!   own setting (`nvf_play::world_marks::ServerTagRange`).
//!
//! - **Quick slots and healing items** (`quick-use-ap`, `heal-cooldown-seconds`, §26.141):
//!   what an aid item used from a quick slot costs in Action Points and how long healing
//!   items wait between uses, told each player in an item of its own
//!   (`repl::Effect::QuickUse`) and kept by its game (`nvf_play::online::quick_use`); the
//!   server checks the same itself (`characters`).
//! - **Voice chat** (`--voice`, `--voice-range`, §26.145): told each player with the above
//!   (`repl::Effect::Voice`, an item of its own; `voice`).
//!
//! Log: `standing: ...`.

use super::{roles, OnlineState};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Effect};
use std::collections::BTreeSet;

/// What the server last told each player's session: (Hardcore, godmode). By session, not
/// by slot: a new player in a slot is told its own (stage 5).
pub type Sent = std::collections::BTreeMap<nvf_net::sessions::SessionId, (bool, bool)>;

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

/// A player's game, each frame (module notes): the server's Hardcore mode and this
/// player's godmode taken while it plays on a server, and let go when it leaves.
pub fn standing_client(online_state: Res<OnlineState>, mut pres: ResMut<crate::online::ClientPresentation>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut applied: Local<Option<(bool, bool)>>, tag_range: Option<ResMut<nvf_play::world_marks::ServerTagRange>>) {
    let pres = &mut *pres;
    // The server's name-tag range (§26.38), off the server this game's setting alone.
    let range = pres.tag_range.filter(|_| online_state.server_heard()).map(f32::from);
    if let Some(mut t) = tag_range.filter(|t| t.0 != range) {
        match range {
            Some(r) => info!("standing: the other players' name tags are seen out to {r:.0} units at most (the server's word)"),
            None => info!("standing: off the server: the name tags' range is this game's setting again"),
        }
        t.0 = range;
    }
    // The server's quick slots and healing items (§26.141), off the server none.
    let quick = pres.quick_use.filter(|_| online_state.server_heard()).map(|(ap, ms)| nvf_play::online::quick_use::Rules { ap: f32::from(ap), heal_cooldown: ms as f32 / 1000.0 });
    if nvf_play::online::quick_use::rules() != quick {
        nvf_play::online::quick_use::set_rules(quick);
    }
    let now = pres.standing.filter(|_| online_state.server_heard());
    // On a server godmode is its word alone: this game's own setting (kept on in its file,
    // or turned on in its settings page) would leave its Action Points unspent and its
    // hits untaken here while the server counts them (seen live, §26.142).
    if now.is_some_and(|s| !s.1) && nvf_play::combat::god_mode() {
        nvf_play::combat::set_god_mode(false);
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            rt.game.toggles.god_mode = false;
        }
        info!("standing: this game's own godmode is off: the server's word");
    }
    if now == *applied {
        return;
    }
    let god = now.is_some_and(|s| s.1);
    let was_god = applied.is_some_and(|s| s.1);
    if god != was_god {
        // The game's own god mode (`tgm`'s, the settings page's): its hits, and through
        // the console's frame the game's effects too.
        nvf_play::combat::set_god_mode(god);
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            rt.game.toggles.god_mode = god;
        }
        info!("standing: godmode {} (the server's word)", if god { "on" } else { "off" });
    }
    nvf_play::hardcore::force(now.map(|s| s.0));
    match now {
        Some((h, _)) => info!("standing: the server plays in Hardcore mode {}: this game plays by it", if h { "on" } else { "off" }),
        None => info!("standing: off the server: Hardcore mode is this game's setting again"),
    }
    *applied = now;
}
