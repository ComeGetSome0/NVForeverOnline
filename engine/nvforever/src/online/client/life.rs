//! The player's game's side of [`crate::online::life`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::life::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Life};
use nvf_play::loading::TravelRequest;
use nvf_play::Travel;

/// Frames a respawn waits for its loading screen before the player gets up all the same
/// (a trip the screen ignores) [design: well past `nvf_play::loading`'s frame or two].
pub(super) const REVIVE_WAIT_FRAMES: u32 = 30;

/// A player's game, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn lives_client(
    mut online_state: ResMut<OnlineState>, mut pres: ResMut<crate::online::ClientPresentation>, mut chars: ResMut<crate::online::ServerCharacters>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut travel: MessageWriter<TravelRequest>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    play: Option<Res<State<nvf_play::PlayState>>>,
) {
    let pres = &mut *pres;
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.life_in);
    let Some(link) = online_state.link.as_ref() else {
        chars.life = Lives::default();
        return;
    };
    // Only once the server was heard (its rules and world on their way).
    if !online_state.server_heard() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let st = &mut chars.life;
    // A respawn gets up once its loading screen is up (`revive`): no state of it alive
    // where it died goes out (`online::send` sends none behind the screen until it
    // arrived), and the others see it come up where it respawned.
    if let Some(n) = st.revive {
        let loading = play.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Loading);
        if loading || n >= REVIVE_WAIT_FRAMES || play.is_none() {
            st.revive = None;
            if rt.game.is_dead(FormId::PLAYER_REF) {
                rt.game.resurrect(FormId::PLAYER_REF, false);
            }
            info!("life: this player gets up {}", if loading { "behind the respawn's loading screen" } else { "(no loading screen came)" });
        } else {
            st.revive = Some(n + 1);
        }
    }
    let dead = rt.game.is_dead(FormId::PLAYER_REF);
    if dead && !st.fell_told {
        st.fell_told = true;
        if let Some(s) = sim.world.peek(FormId::PLAYER_REF) {
            let cell = s.cell.map_or(0, |c| c.0);
            info!("life: this player died: the server is told where");
            link.send_reliable(None, repl::pack_life(&Life::Fell { cell, pos: s.pos, yaw: s.rot[2] }));
        }
    }
    for (_, m) in heard {
        match m {
            // The server says this player died (stage 2): it dies here if it has not (a
            // god's test), and what it carried is in its body: the server moved it.
            Life::Body { container, points, wait } if !st.emptied => {
                st.emptied = true;
                st.wait = Some(wait);
                st.points = points;
                if !dead {
                    info!("life: the server says this player died: it dies here too");
                    let _ = rt.game.kill(FormId::PLAYER_REF, None);
                    st.fell_told = true;
                }
                // No body (container 0, protocol 203): a script's rule keeps what it
                // carries with it (an arena's fighter, §26.158).
                if container == 0 {
                    info!("life: this player died and keeps what it carries (no body); it comes back in {wait} s");
                    continue;
                }
                let carried: Vec<(FormId, i32)> = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.iter().collect()).unwrap_or_default();
                let mut moved = 0;
                for (item, n) in carried {
                    if left_with_player(&sim.world, item) {
                        continue;
                    }
                    let n = sim.world.remove_item(FormId::PLAYER_REF, item, n).unwrap_or(0);
                    if n > 0 {
                        moved += 1;
                    }
                }
                // Nor is what the player did with them in its last moments told any more.
                let inv = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref());
                chars.characters.things_gone(inv, |f| left_with_player(&sim.world, FormId(f)));
                info!("life: this player's things ({moved} stacks) are in its body {container:#010X}; it comes back in {wait} s at {}", st.points.first().map_or("where it fell", String::as_str));
            }
            Life::SpawnAt { world, interior, pos, yaw, kit } => {
                // Asked anew: a death the server told in this same frame (a wait of 0 s)
                // is a death too.
                let dead = rt.game.is_dead(FormId::PLAYER_REF);
                if dead {
                    st.revive = Some(0);
                }
                for (item, n) in &kit {
                    let _ = sim.world.add_item(FormId::PLAYER_REF, FormId(*item), *n);
                }
                // The server's gift, never a gain of something the player used lately.
                chars.characters.kit_given(sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()), kit.iter().map(|(f, _)| *f));
                travel.write(TravelRequest(Travel { world: (world != 0).then_some(world), interior: (interior != 0).then_some(interior), feet: pos, heading_deg: yaw.to_degrees(), pitch_deg: None }));
                st.placed = true;
                info!("life: this player {} ({}) with {} stacks of the starting kit", if dead { "comes back" } else { "starts" }, if interior != 0 { format!("interior {interior:#010X}") } else { format!("worldspace {world:#010X}") }, kit.len());
                if let (true, Some(c)) = (dead, corner.as_deref_mut()) {
                    c.push("You respawned".into());
                }
                pres.downed_at = None;
                pres.told_respawn = false;
                st.fell_told = false;
                st.emptied = false;
                st.points.clear();
            }
            _ => {}
        }
    }
}
