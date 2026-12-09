//! An online server's chat, its network side (the owner, 2026-12-01; the window is
//! `nvf_play::chat`).
//!
//! - **A player's game** ([`chat_client`]) sends each line its player says
//!   (`repl::Chat::Say`, on the reliable stream) and shows each line the server sends it.
//! - **The server** ([`chat_server`]) takes a line from a player at most every [`EVERY`]
//!   (more are dropped, logged), at most [`repl::CHAT_MAX`] bytes, and sends it with the
//!   player's name to every player (Everyone), or to the players in the same place within
//!   [`NEAR`] of the sayer (Nearby, the sayer too). Every line is in its log (`chat: ...`),
//!   so in the server window too; `say` (`online::admin`) is the server's own words on the
//!   screen.
//! - **An admin's commands** (§26.25): a line `/god` from an admin switches its own
//!   godmode (`online::roles`); it goes to nobody, the answer is a notice on its screen.

use super::OnlineState;
use bevy::prelude::*;
use nvf_net::net::Place;
use nvf_net::repl::{self, chat_channel, Chat};

/// The Nearby channel's reach, game units [design: about a shout's].
pub const NEAR: f32 = 3000.0;
/// The least time between one player's lines, seconds [design].
const EVERY: f32 = 0.5;

/// The server's state: each player's session's last line's time (by session: a new
/// player in a slot has its own, stage 5).
///
/// Its own resource (§26.60), with the lines heard (`replication` fills it), so the chat's
/// systems only read [`OnlineState`].
#[derive(Resource, Default)]
pub struct Chats {
    last: std::collections::BTreeMap<nvf_net::sessions::SessionId, f32>,
    /// Heard, by sender, not yet read.
    pub(in crate::online) inbox: Vec<(nvf_net::sessions::SessionId, Chat)>,
}

/// A player's line as the server takes it: trimmed, and only when it says something and
/// comes at least [`EVERY`] after the player's last (`last`). `Err` says why not.
fn take_line(text: &str, last: Option<f32>, now: f32) -> Result<String, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err("empty");
    }
    if last.is_some_and(|t| now - t < EVERY) {
        return Err("too soon after the last");
    }
    Ok(text.to_string())
}

/// Who hears a line on `channel` from a sayer at `me`: everyone on Everyone, else the
/// players (`players`: id, place, feet) in the same place within [`NEAR`] across.
fn hearers(channel: u8, me: (Place, [f32; 3]), players: &[(u8, Place, [f32; 3])]) -> Vec<u8> {
    players
        .iter()
        .filter(|(_, place, feet)| channel == chat_channel::GLOBAL || (*place == me.0 && (feet[0] - me.1[0]).hypot(feet[1] - me.1[1]) <= NEAR))
        .map(|(id, ..)| *id)
        .collect()
}

/// The server, each frame (module notes).
pub fn chat_server(time: Res<Time<Real>>, online_state: Res<OnlineState>, mut chats: ResMut<Chats>, sessions: Res<crate::online::Sessions>) {
    let heard = std::mem::take(&mut chats.inbox);
    let Some(link) = online_state.link.as_ref() else { return };
    let now = time.elapsed_secs();
    let players: Vec<(u8, Place, [f32; 3])> = online_state.peers.slots().filter_map(|(id, p)| p.samples.back().map(|&(_, s)| (id, s.place, s.feet))).collect();
    chats.last.retain(|s, _| sessions.live(*s));
    for (id, m) in heard {
        let Chat::Say { channel, text } = m else { continue };
        let Some(session) = sessions.if_live(id) else { continue };
        let Some(p) = online_state.peers.of(session) else { continue };
        let text = match take_line(&text, chats.last.get(&session).copied(), now) {
            Ok(t) => t,
            Err(why) => {
                info!("chat: {}'s line dropped: {why}", p.name);
                continue;
            }
        };
        chats.last.insert(session, now);
        if let Some(words) = text.strip_prefix('/') {
            let Some(answer) = admin_line(&sessions, session, session.slot(), words) else {
                info!("chat: {}: /{words}: run as the operator's (`admin`)", p.name);
                continue;
            };
            info!("chat: {}: /{words}: {answer}", p.name);
            link.send_to(session, repl::pack_notice(&answer));
            continue;
        }
        let from = p.name.clone();
        let line = repl::pack_chat(&Chat::Line { channel, from: from.clone(), text: text.clone() });
        let to = if channel == chat_channel::GLOBAL {
            online_state.peers.slots().map(|(id, _)| id).collect()
        } else {
            let Some(&(_, me)) = p.samples.back() else { continue };
            hearers(channel, (me.place, me.feet), &players)
        };
        for id in &to {
            link.send_reliable(Some(*id), line.clone());
        }
        info!("chat: [{}] {from}: {text} ({} heard it)", if channel == chat_channel::GLOBAL { "Everyone" } else { "Nearby" }, to.len());
    }
}

/// An admin's command from the chat (module notes): the answer for its screen; `None`
/// for one of the server's character tools (`xp`, `perk`...), which the server's commands
/// run this frame and answer in its chat (`server::admin::from_chat`, §26.66).
fn admin_line(sessions: &super::Sessions, id: nvf_net::sessions::SessionId, slot: u8, words: &str) -> Option<String> {
    let Some(account) = sessions.name(id) else { return Some("Not logged in".into()) };
    if !super::roles::is_admin_name(account) {
        return Some("Only an admin can use commands".into());
    }
    if super::server::admin::from_chat(id, slot, words).is_some() {
        return None;
    }
    let mut it = words.split_whitespace();
    Some(match it.next().map(str::to_ascii_lowercase).as_deref() {
        Some("god") => {
            let on = match it.next().map(str::to_ascii_lowercase).as_deref() {
                Some("on") => true,
                Some("off") => false,
                _ => !super::roles::is_god_name(account),
            };
            match super::roles::set_god(account, on) {
                Ok(()) => format!("Godmode {}", if on { "on" } else { "off" }),
                Err(e) => e,
            }
        }
        _ => super::server::admin::CHAT_HELP.into(),
    })
}

/// A player's game, each frame (module notes): the chat box is on while it plays on a
/// server.
pub fn chat_client(time: Res<Time<Real>>, online_state: Res<OnlineState>, mut chats: ResMut<Chats>, mut chat: Option<ResMut<nvf_play::chat::ChatBox>>) {
    let heard = std::mem::take(&mut chats.inbox);
    let on = online_state.server_heard();
    let Some(c) = chat.as_deref_mut() else { return };
    c.on = on;
    let Some(link) = online_state.link.as_ref().filter(|_| on) else { return };
    for (channel, text) in std::mem::take(&mut c.said) {
        link.send_reliable(None, repl::pack_chat(&Chat::Say { channel, text }));
    }
    let now = time.elapsed_secs();
    for (_, m) in heard {
        if let Chat::Line { channel, from, text } = m {
            c.hear(now, channel, from, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line is trimmed; an empty one, or one sooner than [`EVERY`] after the last, is not
    /// taken.
    #[test]
    fn a_line_is_taken_trimmed_and_not_too_often() {
        assert_eq!(take_line("  hi  ", None, 10.0), Ok("hi".to_string()));
        assert_eq!(take_line("   ", None, 10.0), Err("empty"));
        assert_eq!(take_line("again", Some(9.8), 10.0), Err("too soon after the last"));
        assert_eq!(take_line("again", Some(9.5), 10.0), Ok("again".to_string()));
    }

    /// Everyone hears Everyone; Nearby is heard in the same place within [`NEAR`] (the
    /// sayer too), not across a wall of places or farther.
    #[test]
    fn nearby_reaches_the_same_place_within_reach() {
        let here = Place::Interior(0x1234);
        let players = [(0, here, [0.0; 3]), (1, here, [NEAR - 1.0, 0.0, 0.0]), (2, here, [NEAR + 1.0, 0.0, 0.0]), (3, Place::Exterior(0xDA726), [0.0; 3])];
        assert_eq!(hearers(chat_channel::GLOBAL, (here, [0.0; 3]), &players), vec![0, 1, 2, 3]);
        assert_eq!(hearers(chat_channel::NEAR, (here, [0.0; 3]), &players), vec![0, 1]);
    }
}
