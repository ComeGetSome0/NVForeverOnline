//! The player's game's side of [`crate::online::wagers`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::wagers::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl;

/// A player's game, each frame (module notes).
pub fn wagers_client(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>) {
    let chars = &mut *chars;
    let on = online_state.server_heard();
    nvf_play::wager::set_online(on);
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref().filter(|_| on) else { return };
    for w in nvf_play::wager::take() {
        chars.characters.excuse(w.item, w.falls);
        info!("wagers: told the server: {} of {:#010X} ({}, {:?})", w.change, w.item, word(w.game), w.payer);
        link.send_reliable(None, repl::pack_wager(&repl::Wager { game: w.game, payer: w.payer as u8, place: w.place, item: w.item, change: w.change, with: w.with }));
    }
}
