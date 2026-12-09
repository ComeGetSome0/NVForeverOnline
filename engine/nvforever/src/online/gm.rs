//! An online server's game master tools, their network side (online-server.md §26.26; the
//! owner, 2026-12-05: "in the game, for the GM, a window with a search over items, and
//! spawn them"; the window is `nvf_play::gm_window`).
//!
//! - **The server** ([`gm_server`]) tells each logged-in player whether it is a game master
//!   (an admin, `online::server::roles`), again whenever that changes (`admin <player>
//!   on|off`). A spawn asked by a player who is not one is refused and logged. A game
//!   master's spawn is checked: the form is an item of the load order, the count 1 to
//!   [`nvf_play::gm_window::COUNT_MAX`]; then it is put on the player's character, the
//!   server's truth of its inventory, as one operation (`server::ops`, kept in the
//!   database at once; as `give` does, `online::server::admin::gm_give`), and its game is
//!   told the server's count. The answer is a notice on its screen.
//! - **A player's game** ([`gm_client`]) opens the window only while the server says it is
//!   a game master, and sends what it asks for.
//!
//! Log: `gm: ...` (every spawn, with the account's name, so the server window shows it).

use super::server::{admin, roles};
use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Gm};
use nvf_play::gm_window::COUNT_MAX;
use std::collections::BTreeMap;

/// The server's state: what each player's session was last told it is (by session: a new
/// player in a slot is told its own, stage 5).
#[derive(Default)]
pub struct Gms {
    told: BTreeMap<nvf_net::sessions::SessionId, bool>,
}

/// Why a spawn is refused, or the count it goes with.
fn checked_count(admin: bool, is_item: bool, count: i32) -> Result<i32, &'static str> {
    if !admin {
        return Err("you are not a game master on this server");
    }
    if !is_item {
        return Err("that is not an item");
    }
    Ok(count.clamp(1, COUNT_MAX))
}

/// The server, each frame (module notes).
pub fn gm_server(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.gm_in);
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    // Only a session logged in, with its stand-in (`sessions`).
    let ids: Vec<nvf_net::sessions::SessionId> = sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()).map(|e| e.id).filter(|s| online_state.peers.of(*s).is_some()).collect();
    for s in ids {
        let now = roles::is_admin(&sessions, s);
        if online_state.gm.told.get(&s) != Some(&now) {
            link.send_to(s, repl::pack_gm(&Gm::Role { admin: now }));
            if now || online_state.gm.told.contains_key(&s) {
                info!("gm: {} is told it is {}a game master", online_state.peers.of(s).map_or("?", |p| p.name.as_str()), if now { "" } else { "no longer " });
            }
            online_state.gm.told.insert(s, now);
        }
    }
    // Answers sent once every spawn is made (the link is the server's state's too).
    let mut notices: Vec<(nvf_net::sessions::SessionId, String)> = Vec::new();
    for (id, m) in heard {
        let Gm::Spawn { form, count } = m else { continue };
        let Some(p) = online_state.peers.of(id) else { continue };
        let who = sessions.name(id).unwrap_or(p.name.as_str()).to_string();
        let item = FormId(form);
        let is_item = sim.as_deref().is_some_and(|s| s.forms.item(item).is_some());
        let count = match checked_count(sessions.live(id) && roles::is_admin(&sessions, id), is_item, count) {
            Ok(c) => c,
            Err(why) => {
                warn!("gm: {who} asked for {count} x {form:08X}, refused: {why}");
                notices.push((id, format!("Spawn refused: {why}")));
                continue;
            }
        };
        let name = sim.as_deref().and_then(|s| s.forms.get(item)).and_then(|b| b.name.clone().or_else(|| b.edid.clone())).unwrap_or_else(|| format!("{form:08X}"));
        let body = p.actor;
        let done = match (body, sim.as_deref_mut()) {
            (Some(_), Some(sim)) => admin::gm_give(online_state, chars, &mut persist, &sessions, sim, id, item, count, "gm spawn"),
            (None, _) => Err("your character has no body on the server yet".into()),
            _ => Err("the server's world is not running yet".into()),
        };
        match done {
            Ok(_) => {
                info!("gm: {who} spawned {count} x {name} ({form:08X})");
                notices.push((id, format!("Spawned {count} x {name}")));
            }
            Err(e) => {
                warn!("gm: {who}'s spawn of {count} x {name} failed: {e}");
                notices.push((id, format!("Spawn failed: {e}")));
            }
        }
    }
    if let Some(link) = online_state.link.as_ref() {
        for (id, text) in notices {
            link.send_to(id, repl::pack_notice(&text));
        }
    }
}

/// A player's game, each frame (module notes).
pub fn gm_client(mut online_state: ResMut<OnlineState>, mut window: Option<ResMut<nvf_play::gm_window::GmWindow>>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.gm_in);
    let on = online_state.server_heard();
    let Some(w) = window.as_deref_mut() else { return };
    w.on = on;
    if !on {
        w.admin = false;
        w.asked.clear();
        return;
    }
    for (_, m) in heard {
        if let Gm::Role { admin } = m {
            if w.admin != admin {
                info!("gm: the server says this player is {}a game master", if admin { "" } else { "no longer " });
            }
            w.admin = admin;
        }
    }
    let Some(link) = online_state.link.as_ref() else { return };
    for (form, count) in std::mem::take(&mut w.asked) {
        link.send_reliable(None, repl::pack_gm(&Gm::Spawn { form, count }));
    }
}

impl Gms {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, session: nvf_net::sessions::SessionId) {
        self.told.remove(&session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a game master's spawn of an item goes, its count kept within the limit.
    #[test]
    fn only_a_game_masters_item_spawns_and_within_the_limit() {
        assert_eq!(checked_count(true, true, 5), Ok(5));
        assert_eq!(checked_count(true, true, 0), Ok(1));
        assert_eq!(checked_count(true, true, 1_000_000), Ok(COUNT_MAX));
        assert!(checked_count(false, true, 1).is_err());
        assert!(checked_count(true, false, 1).is_err());
    }
}
