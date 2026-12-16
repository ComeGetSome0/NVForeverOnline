//! The server's side of [`crate::online::keys`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::keys::*;
use bevy::prelude::*;

/// The password of this server's netbots' accounts (`netbot-password.txt` in its home):
/// made at random the first time, so the bots' accounts (`NetBot1`, ...) are no one
/// else's to log in to (online-server.md §26.2: a netbot logs in as a player does).
pub const NETBOT_PASSWORD_FILE: &str = "netbot-password.txt";

pub fn netbot_password() -> String {
    let file = home_file(NETBOT_PASSWORD_FILE);
    if let Some(p) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| t.trim().to_string()).filter(|p| p.len() >= 16) {
        return p;
    }
    let p = format!("{:016x}{:016x}", nvf_net::net::new_token(), nvf_net::net::new_token());
    if let Some(f) = &file {
        if let Err(e) = std::fs::create_dir_all(f.parent().unwrap_or(f)).and_then(|()| std::fs::write(f, format!("{p}
"))) {
            warn!("online: the netbots' password cannot be kept in {}: {e}; a new one each run", f.display());
        }
    }
    p
}
