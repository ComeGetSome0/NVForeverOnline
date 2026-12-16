//! The player's game's side of [`crate::online::standing`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::standing::*;
use crate::online::OnlineState;
use bevy::prelude::*;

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
