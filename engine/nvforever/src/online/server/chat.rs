//! The server's side of [`crate::online::chat`]: what only an online server runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::chat::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::net::Place;
use nvf_net::repl::{self, chat_channel, Chat};

/// The Nearby channel's reach, game units [design: about a shout's].
pub const NEAR: f32 = 3000.0;

/// The least time between one player's lines, seconds [design].
pub(super) const EVERY: f32 = 0.5;

/// A player's line as the server takes it: trimmed, and only when it says something and
/// comes at least [`EVERY`] after the player's last (`last`). `Err` says why not.
pub(super) fn take_line(text: &str, last: Option<f32>, now: f32) -> Result<String, &'static str> {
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
pub(super) fn faction_line(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    let (verb, words) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    verb.eq_ignore_ascii_case("f").then_some(words.trim())
}

/// Who hears a line on `channel` from a sayer at `me`: everyone on Everyone, else the
/// players (`players`: id, place, feet) in the same place within [`NEAR`] across.
pub(super) fn hearers(channel: u8, me: (Place, [f32; 3]), players: &[(u8, Place, [f32; 3])]) -> Vec<u8> {
    players
        .iter()
        .filter(|(_, place, feet)| channel == chat_channel::GLOBAL || (*place == me.0 && (feet[0] - me.1[0]).hypot(feet[1] - me.1[1]) <= NEAR))
        .map(|(id, ..)| *id)
        .collect()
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
pub(super) enum Answer {
    Notice(String),
    Help(String),
}

/// An admin's command from the chat (module notes): the answer for its screen (the
/// commands' list in its chat); `None` for one of the server's character tools (`xp`,
/// `perk`...), which the server's commands run this frame and answer in its chat
/// (`server::admin::from_chat`, §26.66).
pub(super) fn admin_line(sessions: &super::Sessions, id: nvf_net::sessions::SessionId, slot: u8, words: &str) -> Option<Answer> {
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
        // Flying and invisibility (§26.154).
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
