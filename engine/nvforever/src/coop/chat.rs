//! An online server's chat, its network side (the owner, 2026-12-01; the window is
//! `nvf_play::chat`).
//!
//! - **A client** sends each line its player says (`repl::Chat::Say`, on the reliable
//!   stream) and shows each line the server sends it.
//! - **The server** takes a line from a player at most every [`EVERY`] (more are dropped,
//!   logged), at most [`repl::CHAT_MAX`] bytes, and sends it with the player's name to
//!   every player (Everyone), or to the players in the same place within [`NEAR`] of the
//!   sayer (Nearby, the sayer too). Every line is in its log (`chat: ...`), so in the
//!   server window too; `say` (`coop::admin`) is the server's own words on the screen.

use super::Coop;
use bevy::prelude::*;
use nvf_coop::repl::{self, chat_channel, Chat};

/// The Nearby channel's reach, game units [design: about a shout's].
pub const NEAR: f32 = 3000.0;
/// The least time between one player's lines, seconds [design].
const EVERY: f32 = 0.5;

/// The server's state: each player's last line's time.
#[derive(Default)]
pub struct Chats {
    last: std::collections::BTreeMap<u8, f32>,
}

/// Each frame (module notes).
pub fn chat(time: Res<Time<Real>>, mut coop: ResMut<Coop>, mut chat: Option<ResMut<nvf_play::chat::ChatBox>>) {
    let coop = &mut *coop;
    let heard = std::mem::take(&mut coop.repl.chat_in);
    let now = time.elapsed_secs();
    let client = super::characters::server_client(coop);
    if let Some(c) = chat.as_deref_mut() {
        c.on = client && coop.link.as_ref().is_some_and(|l| !l.is_host());
    }
    let Some(link) = coop.link.as_ref() else { return };
    if !link.is_host() {
        let Some(c) = chat.as_deref_mut() else { return };
        for (channel, text) in std::mem::take(&mut c.said) {
            link.send_reliable(None, repl::pack_chat(&Chat::Say { channel, text }));
        }
        for (_, m) in heard {
            if let Chat::Line { channel, from, text } = m {
                c.hear(now, channel, from, text);
            }
        }
        return;
    }
    if !super::server() {
        return;
    }
    let ids: Vec<u8> = coop.peers.keys().copied().collect();
    coop.chats.last.retain(|id, _| ids.contains(id));
    for (id, m) in heard {
        let Chat::Say { channel, text } = m else { continue };
        let Some(p) = coop.peers.get(&id) else { continue };
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        if coop.chats.last.get(&id).is_some_and(|t| now - t < EVERY) {
            info!("chat: {}'s line dropped: too soon after the last", p.name);
            continue;
        }
        coop.chats.last.insert(id, now);
        let from = p.name.clone();
        let line = repl::pack_chat(&Chat::Line { channel, from: from.clone(), text: text.clone() });
        let to: Vec<u8> = if channel == chat_channel::GLOBAL {
            ids.clone()
        } else {
            let Some(&(_, me)) = p.samples.back() else { continue };
            coop.peers.iter().filter(|(_, q)| q.samples.back().is_some_and(|&(_, s)| s.place == me.place && (s.feet[0] - me.feet[0]).hypot(s.feet[1] - me.feet[1]) <= NEAR)).map(|(id, _)| *id).collect()
        };
        for id in &to {
            link.send_reliable(Some(*id), line.clone());
        }
        info!("chat: [{}] {from}: {text} ({} heard it)", if channel == chat_channel::GLOBAL { "Everyone" } else { "Nearby" }, to.len());
    }
}
