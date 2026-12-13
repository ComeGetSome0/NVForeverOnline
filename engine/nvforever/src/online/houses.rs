//! The houses' panel in a player's game (docs/design/online-server.md §26.119): what the
//! server says of each house as this player reads it (`repl::House::Card`) goes to
//! `nvf_play::online::houses::Houses`, which draws the panel at a house's door, and the
//! purchase the player makes there goes back (`repl::House::Buy`). The houses themselves
//! are the server's (`server::housing`).

use super::OnlineState;
use bevy::prelude::*;
use nvf_net::repl;
use nvf_play::online::houses::{Card, Houses, Role};

/// A player's game, each frame (module notes).
pub fn houses_client(mut online_state: ResMut<OnlineState>, state: Option<ResMut<Houses>>) {
    let heard = std::mem::take(&mut online_state.repl.house_in);
    let Some(mut st) = state else { return };
    if !online_state.server_heard() {
        st.clear();
        return;
    }
    for (_, m) in heard {
        if let repl::House::Card(c) = m {
            let role = match c.role {
                repl::HOUSE_OWNER => Role::Owner,
                repl::HOUSE_GUEST => Role::Guest,
                _ => Role::Stranger,
            };
            st.told(Card { id: c.id, doors: c.doors, title: c.title, price: c.price, upkeep: c.upkeep, days: c.days, owner: c.owner, role, left: c.left });
        }
    }
    if st.out.is_empty() {
        return;
    }
    let asks = std::mem::take(&mut st.out);
    let Some(link) = online_state.link.as_ref() else { return };
    for id in asks {
        link.send_reliable(None, repl::pack_house(&repl::House::Buy { id }));
    }
}
