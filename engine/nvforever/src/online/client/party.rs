//! The player's game's side of [`crate::online::party`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::party::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::net::Place;
use nvf_net::repl::{self, Party};

/// A player's game, each frame (module notes).
pub fn party_client(mut online_state: ResMut<OnlineState>, state: Option<ResMut<nvf_play::online::party::PartyState>>) {
    use nvf_play::online::party::{Ask as Asked, MemberPlace};
    let heard = std::mem::take(&mut online_state.repl.party_in);
    let Some(mut st) = state else { return };
    if !online_state.server_heard() {
        st.clear();
        return;
    }
    if !st.on {
        st.on = true;
    }
    for (_, m) in heard {
        match m {
            Party::State { leader, members } => {
                st.told(leader, members);
            }
            Party::Invited { by, name } => {
                info!("party: {}", if by == 0 { "the invitation is gone".to_string() } else { format!("{name} invites this player") });
                st.invited = (by != 0).then_some((by, name));
            }
            Party::Places { places } => {
                st.places = places
                    .into_iter()
                    .map(|p| {
                        let (interior, world) = match p.place {
                            Place::Interior(c) => (Some(c), 0),
                            Place::Exterior(w) => (None, w),
                        };
                        MemberPlace { player: p.player, interior, world, feet: p.feet, yaw: p.yaw, health: p.health }
                    })
                    .collect();
            }
            Party::Ping { from, blob } => st.pings_in.push((from, blob)),
            _ => {}
        }
    }
    if st.out.is_empty() {
        return;
    }
    let asks = std::mem::take(&mut st.out);
    let Some(link) = online_state.link.as_ref() else { return };
    for ask in asks {
        link.send_reliable(
            None,
            repl::pack_party(&match ask {
                Asked::Invite(player) => Party::Invite { player },
                Asked::Answer(yes) => Party::Answer { yes },
                Asked::Leave => Party::Leave,
                Asked::Kick(player) => Party::Kick { player },
                Asked::Ping(blob) => Party::Ping { from: 0, blob },
            }),
        );
    }
}
