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
//!   its invisibility (§26.152); it goes to nobody, the answer is a notice on its screen.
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

/// The words of a line `/f <words>` (said to the sayer's faction, §26.129); none for any
/// other line (`/faction ...` too).
fn faction_line(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    let (verb, words) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    verb.eq_ignore_ascii_case("f").then_some(words.trim())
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
fn help_lines(text: &str) -> Vec<String> {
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

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn chat_server(time: Res<Time<Real>>, mut online_state: ResMut<OnlineState>, mut chats: ResMut<Chats>, mut parties: ResMut<super::party::Parties>, mut housing: ResMut<super::housing::Housing>, mut building: ResMut<super::server::building::Building>, mut factions: ResMut<super::factions::Factions>, sessions: Res<crate::online::Sessions>, mut scripts: Option<NonSendMut<super::scripting::Scripts>>) {
    let heard = std::mem::take(&mut chats.inbox);
    let Some(link) = online_state.link.as_ref() else { return };
    let now = time.elapsed_secs();
    let players: Vec<(u8, Place, [f32; 3])> = online_state.peers.slots().filter_map(|(id, p)| p.samples.back().map(|&(_, s)| (id, s.place, s.feet))).collect();
    chats.last.retain(|s, _| sessions.live(*s));
    // `/pay` lines, for the bank once the link is let go.
    let mut pays = Vec::new();
    let mut banks = Vec::new();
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
        // `/f <words>`: said to the sayer's faction (§26.129), whatever the channel.
        let (channel, text) = match faction_line(&text) {
            Some(words) => (chat_channel::FACTION, words.to_string()),
            None => (channel, text),
        };
        if text.is_empty() {
            help(link, session, "/f <words>: say them to your faction");
            continue;
        }
        if let Some(words) = text.strip_prefix('/') {
            // `/pay <name> <caps>`: any player's, the bank's (`online::terminals`, §26.61).
            let mut it = words.splitn(2, char::is_whitespace);
            if it.next().is_some_and(|w| w.eq_ignore_ascii_case("pay")) {
                let rest = it.next().unwrap_or("").trim().to_string();
                info!("chat: {}: /pay {rest}", p.name);
                pays.push((session, rest));
                continue;
            }
            // `/bank`: the banker within reach opens its bank (`online::terminals`, §26.105).
            if words.trim().eq_ignore_ascii_case("bank") {
                info!("chat: {}: /bank", p.name);
                banks.push(session);
                continue;
            }
            // `/party ...`: any player's, the parties' (`online::party`, §26.84).
            let mut it = words.splitn(2, char::is_whitespace);
            if it.next().is_some_and(|w| w.eq_ignore_ascii_case("party")) {
                let rest = it.next().unwrap_or("").trim().to_string();
                info!("chat: {}: /party {rest}", p.name);
                parties.lines.push((session, rest));
                continue;
            }
            // `/house ...`: any player's, the houses' (`server::housing`, §26.104).
            let mut it = words.splitn(2, char::is_whitespace);
            if it.next().is_some_and(|w| w.eq_ignore_ascii_case("house")) {
                let rest = it.next().unwrap_or("").trim().to_string();
                info!("chat: {}: /house {rest}", p.name);
                housing.lines.push((session, rest));
                continue;
            }
            // `/build ...`: any player's, the building in its house (`server::building`, §26.130).
            let mut it = words.splitn(2, char::is_whitespace);
            if it.next().is_some_and(|w| w.eq_ignore_ascii_case("build")) {
                let rest = it.next().unwrap_or("").trim().to_string();
                info!("chat: {}: /build {rest}", p.name);
                building.lines.push((session, rest));
                continue;
            }
            // `/faction ...`: any player's, the factions' (`server::factions`, §26.123).
            let mut it = words.splitn(2, char::is_whitespace);
            if it.next().is_some_and(|w| w.eq_ignore_ascii_case("faction")) {
                let rest = it.next().unwrap_or("").trim().to_string();
                info!("chat: {}: /faction {rest}", p.name);
                factions.lines.push((session, rest));
                continue;
            }
            // A script's command (§26.63): its package hears it; an admin's only for admins.
            let (name, rest) = words.split_once(char::is_whitespace).map_or((words, ""), |(n, r)| (n, r.trim()));
            if let Some((admin_only, package)) = super::scripting::command(name) {
                if admin_only && !sessions.name(session).is_some_and(super::roles::is_admin_name) {
                    link.send_to(session, repl::pack_notice("Only an admin can use that command"));
                    continue;
                }
                info!("chat: {}: /{words} (script {package})", p.name);
                let who = super::scripting::who(&online_state, &sessions, session);
                super::scripting::emit(nvf_lua::Event::Command { who: Some(who), package, name: name.to_ascii_lowercase(), args: rest.split_whitespace().map(str::to_string).collect(), line: rest.to_string() });
                continue;
            }
            let Some(answer) = admin_line(&sessions, session, session.slot(), words) else {
                info!("chat: {}: /{words}: run as the operator's (`admin`)", p.name);
                continue;
            };
            match answer {
                Answer::Notice(t) => {
                    info!("chat: {}: /{words}: {t}", p.name);
                    link.send_to(session, repl::pack_notice(&t));
                }
                Answer::Help(t) => {
                    info!("chat: {}: /{words}: {t} (in the chat)", p.name);
                    help(link, session, &t);
                }
            }
            continue;
        }
        // The scripts' chat filter, then their `chat` event (§26.63).
        let ch = match channel {
            chat_channel::GLOBAL => "global",
            chat_channel::FACTION => "faction",
            _ => "near",
        };
        let text = match scripts.as_deref_mut().filter(|s| s.hooks("chat_filter")) {
            Some(sc) => {
                let who = super::scripting::who(&online_state, &sessions, session);
                match sc.hook(&nvf_lua::Hook::ChatFilter { who, channel: ch.into(), text: text.clone() }) {
                    Some(nvf_lua::Answer::Text(None)) => {
                        info!("chat: {}'s line dropped by a script: {text}", p.name);
                        continue;
                    }
                    Some(nvf_lua::Answer::Text(Some(t))) => t,
                    _ => text,
                }
            }
            None => text,
        };
        if super::scripting::on() {
            super::scripting::emit(nvf_lua::Event::Chat { who: super::scripting::who(&online_state, &sessions, session), channel: ch.into(), text: text.clone() });
        }
        // The faction's channel: the factions know who is of the sayer's (§26.129).
        if channel == chat_channel::FACTION {
            factions.said.push((session, text));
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
    online_state.terminals.pays.extend(pays);
    online_state.terminals.asks.extend(banks.into_iter().map(|s| (s, None)));
}

/// An answer to a chat command: a notice on the player's screen, or help, said in its
/// chat ([`help`], §26.138).
enum Answer {
    Notice(String),
    Help(String),
}

/// An admin's command from the chat (module notes): the answer for its screen (the
/// commands' list in its chat); `None` for one of the server's character tools (`xp`,
/// `perk`...), which the server's commands run this frame and answer in its chat
/// (`server::admin::from_chat`, §26.66).
fn admin_line(sessions: &super::Sessions, id: nvf_net::sessions::SessionId, slot: u8, words: &str) -> Option<Answer> {
    let Some(account) = sessions.name(id) else { return Some(Answer::Notice("Not logged in".into())) };
    if !super::roles::is_admin_name(account) {
        // The scripts' commands for every player (§26.63), if any.
        let open: Vec<String> = super::scripting::commands().into_iter().filter(|c| !c.1).map(|c| format!("/{}", c.0)).collect();
        return Some(if open.is_empty() { Answer::Notice("Only an admin can use commands".into()) } else { Answer::Help(format!("Commands: {}", open.join(", "))) });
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
            Answer::Notice(match super::roles::set_god(account, on) {
                Ok(()) => format!("Godmode {}", if on { "on" } else { "off" }),
                Err(e) => e,
            })
        }
        // Flying and invisibility (§26.152).
        Some("fly") => {
            let speed = super::server::admin::fly_word(it.next(), super::roles::fly_speed_name(account));
            match speed {
                None => Answer::Help("/fly [on|off|<speed>]: flying through everything, x5 the run or <speed> (1 to 20)".into()),
                Some(speed) => Answer::Notice(match super::roles::set_fly(account, speed) {
                    Ok(()) => super::server::admin::fly_notice(speed),
                    Err(e) => e,
                }),
            }
        }
        Some("hide" | "invis") => {
            let on = match it.next().map(str::to_ascii_lowercase).as_deref() {
                Some("on") => true,
                Some("off") => false,
                _ => !super::roles::is_hidden_name(account),
            };
            Answer::Notice(match super::roles::set_hidden(account, on) {
                Ok(()) => super::server::admin::hide_notice(on).to_string(),
                Err(e) => e,
            })
        }
        _ => {
            let mut t = super::server::admin::CHAT_HELP.to_string();
            for (name, _, _) in super::scripting::commands() {
                t.push_str(&format!(", /{name}"));
            }
            Answer::Help(t)
        }
    })
}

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

    /// Help fits the chat: a line each, a long one cut after a comma within
    /// [`repl::CHAT_MAX`] bytes, nothing lost.
    #[test]
    fn help_is_cut_into_chat_lines() {
        assert_eq!(help_lines("Party: /party\n\n  /x  "), vec!["Party: /party", "/x"]);
        let long = (0..40).map(|i| format!("/command{i}")).collect::<Vec<_>>().join(", ");
        let lines = help_lines(&long);
        assert!(lines.len() > 1 && lines.iter().all(|l| l.len() <= repl::CHAT_MAX && !l.is_empty()));
        assert!(lines[..lines.len() - 1].iter().all(|l| l.ends_with(',')));
        assert_eq!(lines.join(" "), long);
        let ru = "Группа: ".repeat(40);
        assert!(help_lines(&ru).iter().all(|l| l.len() <= repl::CHAT_MAX));
    }

    /// `/f` is the faction's channel; `/faction` and the rest are not.
    #[test]
    fn slash_f_is_said_to_the_faction() {
        assert_eq!(faction_line("/f  hold the gate "), Some("hold the gate"));
        assert_eq!((faction_line("/F hi"), faction_line("/f")), (Some("hi"), Some("")));
        assert_eq!((faction_line("/faction invite Bob"), faction_line("f hi"), faction_line("/fx hi")), (None, None, None));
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
