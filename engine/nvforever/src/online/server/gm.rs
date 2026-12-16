//! The server's side of [`crate::online::gm`]: what only an online server runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::gm::*;
use crate::online::server::{admin, roles};
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Gm};
use nvf_play::gm_window::COUNT_MAX;

/// Why a spawn is refused, or the count it goes with.
pub(super) fn checked_count(admin: bool, is_item: bool, count: i32) -> Result<i32, &'static str> {
    if !admin {
        return Err("you are not a game master on this server");
    }
    if !is_item {
        return Err("that is not an item");
    }
    Ok(count.clamp(1, COUNT_MAX))
}

/// The server, each frame (module notes).
pub fn gm_server(mut online_state: ResMut<OnlineState>, mut gms: ResMut<Gms>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut gms.inbox);
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    gms.told.retain(|s, _| sessions.live(*s));
    // Only a session logged in, with its stand-in (`sessions`).
    let ids: Vec<nvf_net::sessions::SessionId> = sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()).map(|e| e.id).filter(|s| online_state.peers.of(*s).is_some()).collect();
    for s in ids {
        let now = roles::is_admin(&sessions, s);
        if gms.told.get(&s) != Some(&now) {
            link.send_to(s, repl::pack_gm(&Gm::Role { admin: now }));
            if now || gms.told.contains_key(&s) {
                info!("gm: {} is told it is {}a game master", online_state.peers.of(s).map_or("?", |p| p.name.as_str()), if now { "" } else { "no longer " });
            }
            gms.told.insert(s, now);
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
