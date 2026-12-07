//! An online server's admins and what only they have (docs/design/online-server.md §26.25):
//! the accounts named in `--admins` (`admins` in server.ini), and the server's operator's
//! `admin <player> on|off` for this run. A player is an admin by its account's name (the
//! player's name from the log-in on), whatever case it is written in, and only while its
//! session is live (`nvf_net::sessions`, §26.43): a player logged in to no account is
//! none, nor is one whose session is closing, nor a new player in an admin's old slot.
//!
//! - **Godmode** (`god <player> [on|off]`, or `/god` in the chat for an admin itself): the
//!   server takes nothing off that player's health, and its game is told so it takes
//!   nothing off either (`online::server::hits`, `characters`, the client's
//!   `Effect::God`). Kept by account for the run: a player that comes back is still in
//!   it, a server that starts again forgets it. Only an admin can be in godmode: one
//!   whose admin is taken away leaves it.
//! - Other admin tools (the in-game item window, §26.26) ask [`is_admin`].
//!
//! Log: `roles: ...`.

use crate::online::OnlineState;
use bevy::prelude::*;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// Names as kept: lower case, trimmed.
fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The admins (the settings' and this run's), and the players in godmode, by account.
static ADMINS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static GODS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The settings' admins (main, at start): `--admins`, names split at spaces or commas.
pub fn set_admins(names: &[String]) {
    let mut a = ADMINS.lock().unwrap_or_else(|e| e.into_inner());
    a.extend(names.iter().flat_map(|n| n.split(',')).map(key).filter(|n| !n.is_empty()));
    if !a.is_empty() {
        eprintln!("server: admins: {}", a.iter().cloned().collect::<Vec<_>>().join(", "));
    }
}

/// Whether the account `name` is an admin's.
pub fn is_admin_name(name: &str) -> bool {
    ADMINS.lock().unwrap_or_else(|e| e.into_inner()).contains(&key(name))
}

/// Whether session `s` is live and logged in to an admin's account.
pub fn is_admin(online_state: &OnlineState, s: nvf_net::sessions::SessionId) -> bool {
    online_state.sessions.name(s).is_some_and(is_admin_name)
}

/// Make the account `name` an admin, or not, for this run; one no longer an admin leaves
/// godmode. Whether it changed.
pub fn set_admin(name: &str, on: bool) -> bool {
    let k = key(name);
    let changed = {
        let mut a = ADMINS.lock().unwrap_or_else(|e| e.into_inner());
        if on {
            a.insert(k.clone())
        } else {
            a.remove(&k)
        }
    };
    if !on {
        GODS.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
    }
    if changed {
        info!("roles: {name} is {} an admin", if on { "now" } else { "no longer" });
    }
    changed
}

/// The admins, as kept (lower case).
pub fn admins() -> Vec<String> {
    ADMINS.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

/// Whether the account `name` is in godmode.
pub fn is_god_name(name: &str) -> bool {
    GODS.lock().unwrap_or_else(|e| e.into_inner()).contains(&key(name))
}

/// Whether session `s` is live and in godmode.
pub fn is_god(online_state: &OnlineState, s: nvf_net::sessions::SessionId) -> bool {
    online_state.sessions.name(s).is_some_and(is_god_name)
}

/// Put the account `name` in godmode or take it out. Refused for one not an admin.
pub fn set_god(name: &str, on: bool) -> Result<(), String> {
    if on && !is_admin_name(name) {
        return Err(format!("{name} is not an admin (admin {name} on, or admins in server.ini)"));
    }
    let mut g = GODS.lock().unwrap_or_else(|e| e.into_inner());
    let changed = if on { g.insert(key(name)) } else { g.remove(&key(name)) };
    if changed {
        info!("roles: {name} is {} godmode", if on { "in" } else { "out of" });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admins_by_name_any_case_and_godmode_only_for_them() {
        set_admins(&["Alice, Bob".into(), " carol ".into()]);
        assert!(is_admin_name("alice") && is_admin_name("BOB") && is_admin_name("Carol"));
        assert!(!is_admin_name("Dave"));
        assert!(set_god("Dave", true).is_err());
        assert!(set_god("Bob", true).is_ok() && is_god_name("bob"));
        // Taking the admin away ends the godmode.
        assert!(set_admin("bob", false));
        assert!(!is_admin_name("Bob") && !is_god_name("Bob"));
        assert!(set_admin("Dave", true) && is_admin_name("dave"));
    }
}
