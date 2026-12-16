//! An online server's admins and what only they have (docs/design/online-server.md §26.25):
//! the accounts named in `--admins` (`admins` in server.toml), and the server's operator's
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
//! - **Flying** (`fly <player> [on|off|<speed>]`, or `/fly` in the chat; §26.152): the
//!   admin's game flies it through everything where it looks (the console's
//!   ToggleCollision) at [`FLY_SPEED`] times its run, or the speed given (1 to
//!   [`FLY_SPEED_MAX`]); the server takes its moves as they come
//!   (`authority::Authority::flying`), and for a few seconds after it lands.
//! - **Invisibility** (`hide <player> [on|off]`, or `/hide` in the chat; §26.152): the
//!   server passes the admin's state on to no other player (`world::share_interest`), so
//!   their games draw no body, name or bar for it; its stand-in is a ghost on the server
//!   (no NPC detects or fights it, shots pass through it), and its body does not stay in
//!   the world when its game goes (`offline_body`).
//!
//!   Both are kept by account for the run, as godmode is, and only for an admin.
//! - Other admin tools (the in-game item window, §26.26) ask [`is_admin`].
//!
//! Log: `roles: ...`.

use bevy::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

/// Names as kept: lower case, trimmed.
fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The admins (the settings' and this run's), and the players in godmode, by account.
static ADMINS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static GODS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// The admins flying (by account) and at how many times their run; the invisible ones.
static FLYERS: Mutex<BTreeMap<String, u8>> = Mutex::new(BTreeMap::new());
static HIDDEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// How many times its run an admin flies when no speed is given [design: fast enough to
/// cross the Mojave in a few minutes, slow enough for the cells ahead to load].
pub const FLY_SPEED: u8 = 5;
/// The fastest an admin may fly, times its run [design].
pub const FLY_SPEED_MAX: u8 = 20;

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
pub(crate) fn is_admin(sessions: &crate::online::Sessions, s: nvf_net::sessions::SessionId) -> bool {
    sessions.name(s).is_some_and(is_admin_name)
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
        FLYERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
        HIDDEN.lock().unwrap_or_else(|e| e.into_inner()).remove(&k);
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
pub(crate) fn is_god(sessions: &crate::online::Sessions, s: nvf_net::sessions::SessionId) -> bool {
    sessions.name(s).is_some_and(is_god_name)
}

/// Put the account `name` in godmode or take it out. Refused for one not an admin.
pub fn set_god(name: &str, on: bool) -> Result<(), String> {
    if on && !is_admin_name(name) {
        return Err(format!("{name} is not an admin (admin {name} on, or admins in server.toml)"));
    }
    let mut g = GODS.lock().unwrap_or_else(|e| e.into_inner());
    let changed = if on { g.insert(key(name)) } else { g.remove(&key(name)) };
    if changed {
        info!("roles: {name} is {} godmode", if on { "in" } else { "out of" });
    }
    Ok(())
}

/// How many times its run the account `name` flies; `None`: it does not fly.
pub fn fly_speed_name(name: &str) -> Option<u8> {
    FLYERS.lock().unwrap_or_else(|e| e.into_inner()).get(&key(name)).copied()
}

/// How many times its run session `s`'s player flies (live, logged in); `None`: it walks.
pub(crate) fn fly_speed(sessions: &crate::online::Sessions, s: nvf_net::sessions::SessionId) -> Option<u8> {
    sessions.name(s).and_then(fly_speed_name)
}

/// Make the account `name` fly at `speed` times its run (clamped to 1 to
/// [`FLY_SPEED_MAX`]), or walk again (`None`). Refused for one not an admin.
pub fn set_fly(name: &str, speed: Option<u8>) -> Result<(), String> {
    if speed.is_some() && !is_admin_name(name) {
        return Err(format!("{name} is not an admin (admin {name} on, or admins in server.toml)"));
    }
    let mut f = FLYERS.lock().unwrap_or_else(|e| e.into_inner());
    let was = f.get(&key(name)).copied();
    match speed {
        Some(x) => f.insert(key(name), x.clamp(1, FLY_SPEED_MAX)),
        None => f.remove(&key(name)),
    };
    let now = f.get(&key(name)).copied();
    if was != now {
        match now {
            Some(x) => info!("roles: {name} flies (x{x} its run)"),
            None => info!("roles: {name} walks again"),
        }
    }
    Ok(())
}

/// Whether the account `name` is invisible to the other players.
pub fn is_hidden_name(name: &str) -> bool {
    HIDDEN.lock().unwrap_or_else(|e| e.into_inner()).contains(&key(name))
}

/// Whether session `s` is live and invisible to the other players.
pub(crate) fn is_hidden(sessions: &crate::online::Sessions, s: nvf_net::sessions::SessionId) -> bool {
    sessions.name(s).is_some_and(is_hidden_name)
}

/// Make the account `name` invisible to the other players, or seen again. Refused for one
/// not an admin.
pub fn set_hidden(name: &str, on: bool) -> Result<(), String> {
    if on && !is_admin_name(name) {
        return Err(format!("{name} is not an admin (admin {name} on, or admins in server.toml)"));
    }
    let mut h = HIDDEN.lock().unwrap_or_else(|e| e.into_inner());
    let changed = if on { h.insert(key(name)) } else { h.remove(&key(name)) };
    if changed {
        info!("roles: {name} is {} the other players", if on { "invisible to" } else { "seen again by" });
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

    #[test]
    fn flying_and_invisible_only_for_admins_and_gone_with_the_admin() {
        set_admins(&["Erin".into()]);
        assert!(set_fly("Frank", Some(FLY_SPEED)).is_err() && set_hidden("Frank", true).is_err());
        assert!(set_fly("erin", Some(FLY_SPEED)).is_ok() && fly_speed_name("ERIN") == Some(FLY_SPEED));
        assert!(set_fly("Erin", Some(200)).is_ok() && fly_speed_name("erin") == Some(FLY_SPEED_MAX));
        assert!(set_fly("Erin", Some(0)).is_ok() && fly_speed_name("erin") == Some(1));
        assert!(set_hidden("Erin", true).is_ok() && is_hidden_name("erin"));
        assert!(set_fly("Erin", None).is_ok() && fly_speed_name("erin").is_none());
        assert!(set_fly("Erin", Some(3)).is_ok());
        // Taking the admin away ends both.
        assert!(set_admin("erin", false));
        assert!(fly_speed_name("Erin").is_none() && !is_hidden_name("Erin"));
        // Off is never refused.
        assert!(set_fly("Frank", None).is_ok() && set_hidden("Frank", false).is_ok());
    }
}
