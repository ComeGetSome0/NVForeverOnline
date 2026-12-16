//! The player's game's side of [`crate::online::gm`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::gm::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Gm};

/// A player's game, each frame (module notes).
pub fn gm_client(online_state: Res<OnlineState>, mut gms: ResMut<Gms>, mut window: Option<ResMut<nvf_play::gm_window::GmWindow>>) {
    let heard = std::mem::take(&mut gms.inbox);
    let on = online_state.server_heard();
    let Some(w) = window.as_deref_mut() else { return };
    w.on = on;
    if !on {
        w.admin = false;
        w.asked.clear();
        return;
    }
    for (_, m) in heard {
        if let Gm::Role { admin } = m {
            if w.admin != admin {
                info!("gm: the server says this player is {}a game master", if admin { "" } else { "no longer " });
            }
            w.admin = admin;
        }
    }
    let Some(link) = online_state.link.as_ref() else { return };
    for (form, count) in std::mem::take(&mut w.asked) {
        link.send_reliable(None, repl::pack_gm(&Gm::Spawn { form, count }));
    }
}
