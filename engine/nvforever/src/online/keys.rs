//! The encrypted link's keys (private fork, docs/design/online-server.md §17.1, phase A1;
//! `nvf_net::secure`).
//!
//! - **A host's key pair** is made at its first start and kept in its home
//!   ([`HOST_KEY_FILE`], the private key in hex): the same every run, so its guests can
//!   pin it.
//! - **A guest keeps the keys of the hosts it joined** ([`KNOWN_FILE`], one `<address>
//!   <key>` a line) and refuses a host whose key changed, as SSH does: the line goes, by
//!   hand, when the host was set up again on purpose.
//!
//! Log: `online: this host's key is <fingerprint>`, `online: the host at <address> is
//! <fingerprint> (first join: kept)`, `online: the host at <address> has another key ...`.

use bevy::prelude::*;
use nvf_net::secure::{self, Identity};
use std::net::SocketAddr;

/// A host's private key, in its home.
pub const HOST_KEY_FILE: &str = "host-key.txt";
/// The keys of the hosts a guest joined, in its home.
pub const KNOWN_FILE: &str = "known-hosts.txt";

fn home_file(name: &str) -> Option<std::path::PathBuf> {
    fnv_install::EngineHome::default_root().map(|h| h.join(name))
}

/// This game's host key pair: the one kept, else a new one, kept.
pub fn identity() -> Identity {
    let file = home_file(HOST_KEY_FILE);
    if let Some(id) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| secure::unhex(&t)).and_then(|k| Identity::from_private(&k)) {
        return id;
    }
    let id = Identity::generate();
    if let Some(f) = &file {
        match std::fs::create_dir_all(f.parent().unwrap_or(f)).and_then(|()| std::fs::write(f, format!("{}\n", id.private_hex()))) {
            Ok(()) => info!("online: a new host key, kept in {}", f.display()),
            Err(e) => warn!("online: the host key cannot be kept in {}: {e}; a new one each run", f.display()),
        }
    }
    id
}

/// The kept hosts' keys: (address, key).
fn known_all() -> Vec<(SocketAddr, Vec<u8>)> {
    let Some(text) = home_file(KNOWN_FILE).and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
    parse_known(&text)
}

fn parse_known(text: &str) -> Vec<(SocketAddr, Vec<u8>)> {
    text.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let addr = w.next()?.parse().ok()?;
            let key = secure::unhex(w.next()?)?;
            Some((addr, key))
        })
        .collect()
}

/// The key kept for the host at `addr`.
pub fn known(addr: SocketAddr) -> Option<Vec<u8>> {
    known_all().into_iter().find(|(a, _)| *a == addr).map(|(_, k)| k)
}

/// Keep `key` for the host at `addr` (its first join).
pub fn keep(addr: SocketAddr, key: &[u8]) {
    let Some(f) = home_file(KNOWN_FILE) else { return };
    let mut all = known_all();
    all.retain(|(a, _)| *a != addr);
    all.push((addr, key.to_vec()));
    let text: String = all.iter().map(|(a, k)| format!("{a} {}\n", secure::hex(k))).collect();
    if let Err(e) = std::fs::create_dir_all(f.parent().unwrap_or(&f)).and_then(|()| std::fs::write(&f, text)) {
        warn!("online: the host's key cannot be kept in {}: {e}", f.display());
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_hosts_lines_read_back() {
        let k = Identity::generate().public;
        let text = format!("127.0.0.1:47960 {}\nnot a line\n[::1]:5 {}\n", secure::hex(&k), secure::hex(&k));
        let all = parse_known(&text);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], ("127.0.0.1:47960".parse().unwrap(), k));
    }
}
