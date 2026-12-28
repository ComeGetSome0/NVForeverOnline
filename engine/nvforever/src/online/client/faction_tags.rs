//! The players' factions in a player's game (docs/design/online-server.md §26.123): which
//! faction each player is of, as the server tells it (`repl::Faction::Tag`), goes to
//! `nvf_play::online::factions::Factions` for the line over a name tag, and the key's ask
//! for the factions' window goes back (`repl::Faction::Open`). The factions themselves
//! and their window are the server's (`server::factions`).

use super::OnlineState;
use bevy::prelude::*;
use nvf_net::repl;
use nvf_play::online::factions::Factions;

/// A player's game, each frame (module notes).
pub fn factions_client(mut online_state: ResMut<OnlineState>, state: Option<ResMut<Factions>>) {
    let heard = std::mem::take(&mut online_state.repl.faction_in);
    let Some(mut st) = state else { return };
    if !online_state.server_heard() {
        if st.on {
            st.clear();
            nvf_play::online::capture::told(None);
        }
        return;
    }
    st.on = true;
    // Its public id (§26.57): its own faction is the one told for it (the chat's channel).
    st.me = online_state.link.as_ref().and_then(|l| l.me());
    for (_, m) in heard {
        match m {
            repl::Faction::Tag { player, name } => st.told(player, name),
            // The capture it stands in, for the HUD (§26.293).
            repl::Faction::Capture { title, by, left, whole, here, need } => {
                nvf_play::online::capture::told((!title.is_empty()).then_some(nvf_play::online::capture::Told { title, by, left, whole, here, need }));
            }
            repl::Faction::Open => {}
        }
    }
    if std::mem::take(&mut st.ask) {
        if let Some(link) = online_state.link.as_ref() {
            link.send_reliable(None, repl::pack_faction(&repl::Faction::Open));
        }
    }
}
