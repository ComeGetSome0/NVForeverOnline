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
//!   godmode (`online::roles`), `/fly [on|off|<speed>]` its flying and `/hide [on|off]`
//!   its invisibility (§26.154); it goes to nobody, the answer is a notice on its screen.
//! - **Help** (the commands' list, a command's usage: `/party`, `/house`, `/build`,
//!   `/pay`, `/f`) is said in the asker's chat by "Server" ([`help`], §26.138), not in a
//!   notice.
//! - **The faction's channel** (`chat_channel::FACTION`, or `/f <words>` on any channel;
//!   §26.129) goes to the factions (`server::factions`), which send it to the sayer's
//!   faction's members in the world.
//! - **`/party ...`** from any player goes to the parties (`online::party`, §26.84).
//! - **`/bank`** from any player opens the bank of the banker within its reach
//!   (`online::terminals`, §26.105): an actor that talks in the player's own game.
//! - **`/pay <name> <caps>`** from any player goes to the bank (`online::terminals`,
//!   §26.61), not to the chat.

use bevy::prelude::*;
use nvf_net::repl::{self, chat_channel, Chat};

/// The server's state: each player's session's last line's time (by session: a new
/// player in a slot has its own, stage 5).
///
/// Its own resource (§26.60), with the lines heard (`replication` fills it), so the chat's
/// systems only read [`OnlineState`].
#[derive(Resource, Default)]
pub struct Chats {
    pub(crate) last: std::collections::BTreeMap<nvf_net::sessions::SessionId, f32>,
    /// Heard, by sender, not yet read.
    pub(in crate::online) inbox: Vec<(nvf_net::sessions::SessionId, Chat)>,
}

/// Who says the server's help in a player's chat ([`help`]; the admins' chat commands
/// answer as it too, `server::admin`).
pub(in crate::online) const SERVER: &str = "Server";

/// A command's help (its usage, the commands' list) to player `to` as lines of its chat
/// from [`SERVER`], not a notice in the corner (the owner, 2026-12-14, §26.138). A chat
/// line holds [`repl::CHAT_MAX`] bytes: a longer help goes as more lines ([`help_lines`]).
pub(in crate::online) fn help(link: &nvf_net::net::Link, to: nvf_net::sessions::SessionId, text: &str) {
    for line in help_lines(text) {
        link.send_to(to, repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: SERVER.into(), text: line }));
    }
}

/// The most letters of a help line: the chat does not wrap, and a longer one runs off the
/// right of a 16:9 screen (seen live, §26.142).
const HELP_CHARS: usize = 90;

/// `text` as chat lines: one for each of its lines, and one more each time a line would
/// pass [`HELP_CHARS`] letters (or [`repl::CHAT_MAX`] bytes), cut after the last comma
/// (else space) that fits.
pub(crate) fn help_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for mut rest in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // Two bytes a letter at most in the server's languages: within CHAT_MAX's 200.
        while let Some((end, _)) = rest.char_indices().nth(HELP_CHARS) {
            let mut end = end.min(repl::CHAT_MAX);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let head = &rest[..end];
            let cut = head.rfind(", ").map(|i| i + 1).or_else(|| head.rfind(' ')).filter(|&i| i > 0).unwrap_or(end);
            out.push(rest[..cut].trim_end().to_string());
            rest = rest[cut..].trim_start();
        }
        if !rest.is_empty() {
            out.push(rest.to_string());
        }
    }
    out
}
