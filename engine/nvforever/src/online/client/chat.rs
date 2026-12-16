//! The player's game's side of [`crate::online::chat`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::chat::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Chat};

/// A player's game, each frame (module notes): the chat box is on while it plays on a
/// server.
pub fn chat_client(time: Res<Time<Real>>, online_state: Res<OnlineState>, mut chats: ResMut<Chats>, mut chat: Option<ResMut<nvf_play::chat::ChatBox>>, factions: Option<Res<nvf_play::online::factions::Factions>>) {
    let heard = std::mem::take(&mut chats.inbox);
    let on = online_state.server_heard();
    let Some(c) = chat.as_deref_mut() else { return };
    c.on = on;
    // One of a faction writes on its channel too (§26.129).
    c.faction = on && factions.is_some_and(|f| f.mine().is_some());
    let Some(link) = online_state.link.as_ref().filter(|_| on) else { return };
    let now = time.elapsed_secs();
    for (channel, text) in c.take_said(now) {
        link.send_reliable(None, repl::pack_chat(&Chat::Say { channel, text }));
    }
    for (_, m) in heard {
        if let Chat::Line { channel, from, text } = m {
            c.hear(now, channel, from, text);
        }
    }
}
