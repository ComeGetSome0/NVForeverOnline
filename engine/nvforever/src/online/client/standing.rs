//! The player's game's side of [`crate::online::standing`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::standing::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_play::online::still_things::{self, Still};

/// What a player's game changes for its admin's modes (`admin_modes`): the modes last
/// applied, and the flying, its speed, the physics and the player.
type AdminModes<'w, 's> = (Local<'s, (u8, bool)>, Option<ResMut<'w, nvf_play::player::NoClip>>, Option<ResMut<'w, nvf_play::player::FlySpeed>>, Option<ResMut<'w, nvf_play::phys::PhysState>>, Option<ResMut<'w, nvf_play::player::Player>>);

/// A player's game, each frame (module notes): the server's Hardcore mode and this
/// player's godmode taken while it plays on a server, and let go when it leaves.
#[allow(clippy::too_many_arguments)]
pub fn standing_client(
    online_state: Res<OnlineState>,
    mut pres: ResMut<crate::online::ClientPresentation>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut applied: Local<Option<(bool, bool)>>,
    tag_range: Option<ResMut<nvf_play::world_marks::ServerTagRange>>,
    (mut flying, noclip, fly_speed, phys, player): AdminModes,
    gm: Option<Res<nvf_play::gm_window::GmWindow>>,
) {
    let pres = &mut *pres;
    // Off the server no combat holds the doors (`nvf_play::online::combat_lock`, §26.223).
    if !online_state.server_heard() && nvf_play::online::combat_lock::left().is_some() {
        nvf_play::online::combat_lock::clear();
    }
    // An admin's modes (§26.154), off the server none.
    let admin = pres.admin.filter(|_| online_state.server_heard()).unwrap_or((0, false));
    if admin != *flying {
        admin_modes(*flying, admin, noclip, fly_speed, phys, player);
        *flying = admin;
    }
    // Who knows of this player (§26.252): the server's word once it said one, off it none.
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        if !online_state.server_heard() {
            pres.noticed = None;
            rt.game.detection.server_word = None;
        } else if let Some(by) = pres.noticed.take() {
            rt.game.detection.server_word = Some(by.into_iter().map(fnv_sim::FormId).collect());
        }
    }
    // The server's name-tag range (§26.38), off the server this game's setting alone.
    let range = pres.tag_range.filter(|_| online_state.server_heard()).map(f32::from);
    if let Some(mut t) = tag_range.filter(|t| t.0 != range) {
        match range {
            Some(r) => info!("standing: the other players' name tags are seen out to {r:.0} units at most (the server's word)"),
            None => info!("standing: off the server: the name tags' range is this game's setting again"),
        }
        t.0 = range;
    }
    // The placed things that stand still on the server (§26.253), off it none.
    let still = pres.still.filter(|_| online_state.server_heard()).map_or(Still::Off, Still::from_u8);
    if still_things::now() != still {
        info!("standing: things that stand still: {} (the server's word)", still.word());
        still_things::set(still);
    }
    // The server's quick slots and healing items (§26.141), off the server none.
    let quick = pres.quick_use.filter(|_| online_state.server_heard()).map(|(ap, ms)| nvf_play::online::quick_use::Rules { ap: f32::from(ap), heal_cooldown: ms as f32 / 1000.0 });
    if nvf_play::online::quick_use::rules() != quick {
        nvf_play::online::quick_use::set_rules(quick);
    }
    // The settings page's rules (§26.163): on the server its word, the rules once all have
    // come (the original's until then); off it none. An admin: one the server says is a game
    // master now (`gm`'s role; the modes' word alone stays as last heard and comes late, so a
    // player made an admin for a while kept an admin's map and rows, and one just made an
    // admin had a player's, §26.213); with no GM window, one the server told its modes.
    let word = online_state.server_heard().then(|| nvf_play::online::settings::Word {
        rows: pres.settings.as_ref().filter(|(n, rows)| usize::from(*n) == rows.len()).map(|(_, rows)| rows.clone()).unwrap_or_default(),
        admin: gm.as_ref().map_or(pres.admin.is_some(), |w| w.admin),
    });
    if nvf_play::online::settings::word() != word {
        nvf_play::online::settings::set_word(word);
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

/// An admin's modes as the server says them now (`now`: flying at that many times its run
/// or 0, invisible), after `was` (module notes): flying is the console's ToggleCollision
/// at that speed; flying no more, the player is put on the ground under it (else it would
/// fall from where it flew, and be hurt).
fn admin_modes(was: (u8, bool), now: (u8, bool), noclip: Option<ResMut<nvf_play::player::NoClip>>, fly_speed: Option<ResMut<nvf_play::player::FlySpeed>>, phys: Option<ResMut<nvf_play::phys::PhysState>>, player: Option<ResMut<nvf_play::player::Player>>) {
    if now.1 != was.1 {
        info!("standing: {} (the server's word)", if now.1 { "invisible: the other players do not see this player" } else { "seen again by the other players" });
    }
    if now.0 == was.0 {
        return;
    }
    if let Some(mut f) = fly_speed {
        f.0 = f32::from(now.0.max(1));
    }
    let Some(mut noclip) = noclip else { return };
    if now.0 != 0 {
        noclip.0 = true;
        info!("standing: flying through everything at x{} the run (the server's word)", now.0);
        return;
    }
    if was.0 == 0 {
        return;
    }
    noclip.0 = false;
    let landed = match (phys, player) {
        (Some(mut phys), Some(mut player)) => match phys.player.as_ref().map(|c| c.feet) {
            Some(feet) if phys.ground_below(feet, LAND_UP, LAND_DOWN).is_some() => {
                phys.place_player(feet, LAND_UP, LAND_DOWN);
                if let Some(c) = phys.player.as_ref() {
                    player.feet = c.feet;
                }
                true
            }
            _ => false,
        },
        _ => false,
    };
    info!("standing: flying no more (the server's word){}", if landed { ": put on the ground under the player" } else { ": nothing under the player, it falls" });
}

/// How far above and below an admin that stops flying the ground is looked for (game
/// units) [design: above, a step, so that a roof it flies under is not taken; below, any
/// height it may fly at].
const LAND_UP: f32 = 32.0;
const LAND_DOWN: f32 = 200_000.0;

/// Frames an item the server asked this game to put on waits to be held (its give may come
/// a little after), before it is let go [design: a few seconds].
const EQUIP_WAIT: u16 = 600;

/// A player's game, each frame: the items the server asked it to put on (`Effect::Equip`,
/// §26.160), each once the player holds it, as the console's `player.EquipItem`.
pub fn equip_client(mut pres: ResMut<crate::online::ClientPresentation>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    if pres.equip.is_empty() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let mut left = Vec::new();
    for (item, waited) in std::mem::take(&mut pres.equip) {
        let f = fnv_sim::FormId(item);
        if sim.world.item_count(fnv_sim::FormId::PLAYER_REF, f).unwrap_or(0) <= 0 {
            if waited < EQUIP_WAIT {
                left.push((item, waited + 1));
            } else {
                warn!("standing: the server asked to put on {f}, which this player never held: let go");
            }
            continue;
        }
        let line = format!("player.EquipItem {f}");
        match nvf_play::script::with_world(rt, sim, |rt| rt.game.run_console_line(&line, fnv_game::game::RunCtx::default())) {
            Ok(_) => info!("standing: {f} put on (the server's word)"),
            Err(e) => warn!("standing: {f} not put on: {e}"),
        }
    }
    pres.equip = left;
}
