//! The houses' panel in a player's game (docs/design/online-server.md §26.119): what the
//! server says of each house as this player reads it (`repl::House::Card`) goes to
//! `nvf_play::online::houses::Houses`, which draws the panel at a house's door, and the
//! purchase the player makes there goes back (`repl::House::Buy`). The houses themselves
//! are the server's (`server::housing`).

use super::OnlineState;
use bevy::prelude::*;
use nvf_net::repl;
use nvf_play::online::build::{Build, Item};
use nvf_play::online::houses::{Card, Houses, Role};

/// A player's game, each frame (module notes).
pub fn houses_client(mut online_state: ResMut<OnlineState>, state: Option<ResMut<Houses>>, build: Option<ResMut<Build>>) {
    let heard = std::mem::take(&mut online_state.repl.house_in);
    let (Some(mut st), Some(mut build)) = (state, build) else { return };
    if !online_state.server_heard() {
        st.clear();
        build.clear();
        return;
    }
    for (_, m) in heard {
        // What there is to build in a house, for the placing mode (§26.131).
        if let repl::House::Catalog { first, total, step, items } = m {
            build.told(usize::from(first), usize::from(total), step, items.into_iter().map(|i| Item { base: i.base, price: i.price, name: i.name, category: i.category }).collect());
            continue;
        }
        // The houses' cells this player builds in: the preview's green or red (§26.136).
        if let repl::House::Mine { cells } = m {
            build.mine(cells);
            continue;
        }
        if let repl::House::Card(c) = m {
            let role = match c.role {
                repl::HOUSE_OWNER => Role::Owner,
                repl::HOUSE_GUEST => Role::Guest,
                _ => Role::Stranger,
            };
            st.told(Card { id: c.id, doors: c.doors, title: c.title, price: c.price, upkeep: c.upkeep, days: c.days, owner: c.owner, role, left: c.left });
        }
    }
    let asks = std::mem::take(&mut st.out);
    let (place, remove) = (std::mem::take(&mut build.place), std::mem::take(&mut build.remove));
    let Some(link) = online_state.link.as_ref() else { return };
    for id in asks {
        link.send_reliable(None, repl::pack_house(&repl::House::Buy { id }));
    }
    // What this player builds and takes away in its house (§26.131).
    for (item, pos, yaw) in place {
        link.send_reliable(None, repl::pack_house(&repl::House::Place { item, pos, yaw }));
    }
    for reference in remove {
        link.send_reliable(None, repl::pack_house(&repl::House::Remove { reference }));
    }
}
