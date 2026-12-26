//! A new build put on the server from its owner's computer (docs/design/online-server.md
//! §26.169): `nvfo-publish` sends the files of the owner's test build
//! that differ from the server's, then the whole build's list; the server counts down in
//! its players' screens, keeps the world and restarts, and the server window puts the new
//! files in place before it starts the server again (crates/nvf-server/src/update.rs).
//!
//! - **Off** unless server.toml sets `update-key` (at least [`KEY_LEAST`] characters). Every
//!   request carries it in the [`HEADER`] header; a wrong one waits [`WRONG_KEY_WAIT`] and
//!   is refused (403), and the log says so.
//! - `PUT /update/files/<sha256>` (with `Content-Length`, at most [`MOST_FILE`] bytes): one
//!   file of the new build, written to `update/blobs/<sha256>.part` beside the server and
//!   kept as `update/blobs/<sha256>` only when its SHA-256 is that one.
//! - `POST /update/apply`: the new build's list, as `GET /build/manifest` gives the
//!   server's (`nvf-build 1`, `id <name>`, `<sha256> <size> <path>` a line). The server works
//!   out what changes ([`plan`]): a file whose path and hash it has already stays; any other
//!   must be a file sent or one of the build's files with that hash (copied); a file of
//!   the old build the new one does not list goes. A file under `server/` the server
//!   already has is never replaced: those are its owner's settings (a new one is added, but
//!   for quests where the server has its own, `server::quests::keeps`).
//!   The plan is written to `update/ready.txt` and the countdown starts
//!   ([`take_ready`], `admin`).
//! - **Countdown** (`admin`): every player is told when the server restarts
//!   (`update.soon-min`, `update.soon-sec`), at `update-warn-seconds` (300 by default) and at 2 min, 1 min, 30 s
//!   and 10 s; with nobody on, it restarts at once. Then it is `restart`: the world kept,
//!   the players told to wait, exit code `RESTART_EXIT`. The console's `update`, `update
//!   now` and `update cancel` show, hasten or drop it.
//!
//! Log: `update: ...`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The folder beside the server the new files wait in.
pub const DIR: &str = "update";
/// The plan the window carries out (module notes).
pub const READY: &str = "update/ready.txt";
/// The request header with the key.
pub const HEADER: &str = "x-nvf-update-key";
/// The shortest key taken (a shorter one leaves updates off).
pub const KEY_LEAST: usize = 12;
/// The biggest file taken.
pub const MOST_FILE: u64 = 4 << 30;
/// The biggest list taken.
const MOST_LIST: u64 = 16 << 20;
/// How long a request with a wrong key waits before its refusal.
const WRONG_KEY_WAIT: Duration = Duration::from_secs(2);
/// The most of a refused request that is read and thrown away before its refusal.
const REFUSED_READ: u64 = 64 << 20;
/// The countdown's default (server.toml `update-warn-seconds`).
pub const DEFAULT_WARN_SECONDS: u32 = 300;

static KEY: OnceLock<String> = OnceLock::new();
static WARN: AtomicU32 = AtomicU32::new(DEFAULT_WARN_SECONDS);
/// A plan written and not yet counted down: the new build's name.
static PENDING: Mutex<Option<String>> = Mutex::new(None);
/// One `apply` at a time.
static APPLYING: Mutex<()> = Mutex::new(());

/// Set the key and the countdown (main, at the server's start). The answer is the line for
/// the log.
pub fn set(key: Option<&str>, warn_seconds: u32) -> Option<String> {
    WARN.store(warn_seconds, Ordering::Relaxed);
    let key = key.map(str::trim).filter(|k| !k.is_empty())?;
    if key.chars().count() < KEY_LEAST {
        return Some(format!("update: update-key is shorter than {KEY_LEAST} characters: putting a new build on this server is off"));
    }
    let _ = KEY.set(key.to_string());
    Some(format!("update: a new build may be put on this server over its HTTP port (update-key set; the players are warned {warn_seconds} s before)"))
}

/// Whether a new build may be put on this server.
pub fn on() -> bool {
    KEY.get().is_some()
}

/// The countdown's seconds.
pub fn warn_seconds() -> u32 {
    WARN.load(Ordering::Relaxed)
}

/// A plan written since the last call: the new build's name.
pub fn take_ready() -> Option<String> {
    PENDING.lock().ok().and_then(|mut p| p.take())
}

/// Drop the plan written (`update cancel`): the files sent stay for the next one.
pub fn cancel() -> bool {
    let Some(root) = root() else { return false };
    std::fs::remove_file(root.join(READY)).is_ok()
}

fn root() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// The two keys are the same, in a time that does not say how much of them is.
fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

fn is_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A path of the new build, taken only inside the server's folder and off what the server
/// never hands out (its owner's and players' own files, these folders).
pub fn build_path(p: &str) -> Option<String> {
    if p.is_empty() || p.contains(':') || p.contains('\\') {
        return None;
    }
    if !Path::new(p).components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let first = p.split('/').next().unwrap_or("").to_ascii_lowercase();
    if super::content_http::build_keeps_out(p) || first == DIR || first == "backups" {
        return None;
    }
    Some(p.to_string())
}

/// One line of a build's list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub sha256: String,
    pub size: u64,
    pub path: String,
}

/// A build's list (`nvf-build 1`): its name and files.
pub fn parse_list(text: &str) -> Result<(String, Vec<Entry>), String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("nvf-build 1") {
        return Err("not a build's list".into());
    }
    let mut id = String::new();
    let mut out = Vec::new();
    for l in lines {
        let l = l.trim_end_matches('\r');
        if let Some(i) = l.strip_prefix("id ") {
            id = i.trim().to_string();
            continue;
        }
        if l.trim().is_empty() {
            continue;
        }
        let mut parts = l.splitn(3, ' ');
        let (Some(sha), Some(size), Some(path)) = (parts.next(), parts.next(), parts.next()) else { return Err(format!("a line cannot be read: {l}")) };
        let size = size.parse().map_err(|_| format!("a line cannot be read: {l}"))?;
        if !is_hash(sha) {
            return Err(format!("a line cannot be read: {l}"));
        }
        let path = build_path(path).ok_or_else(|| format!("a path outside the build, or one never handed out: {path}"))?;
        out.push(Entry { sha256: sha.to_ascii_lowercase(), size, path });
    }
    if id.is_empty() || id.contains(char::is_whitespace) || id.contains(['/', '\\', ':', '.']) {
        return Err("the list names no build (its id line), or a name with spaces, dots or slashes".into());
    }
    if !out.iter().any(|e| e.path.eq_ignore_ascii_case(super::content_http::BUILD_ID)) {
        return Err(format!("the list has no {}", super::content_http::BUILD_ID));
    }
    Ok((id, out))
}

/// What an update does (module notes).
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// (sha256, path): a file put in place, from `update/blobs/<sha256>`.
    pub put: Vec<(String, String)>,
    /// Files of the old build that go.
    pub remove: Vec<String>,
    /// Files under `server/` the server has: kept.
    pub kept: Vec<String>,
    /// Hashes neither sent nor in the old build.
    pub missing: Vec<String>,
}

/// The plan from the new list, the old build's (path → sha256), what was sent and what
/// exists under `server/` (`exists`).
pub fn plan(new: &[Entry], old: &BTreeMap<String, String>, sent: &BTreeSet<String>, exists: impl Fn(&str) -> bool) -> Plan {
    let mut p = Plan::default();
    let old_lower: BTreeMap<String, &String> = old.iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    let old_hashes: BTreeSet<&String> = old.values().collect();
    let mut listed = BTreeSet::new();
    for e in new {
        let lower = e.path.to_ascii_lowercase();
        listed.insert(lower.clone());
        if lower.starts_with("server/") && exists(&e.path) {
            p.kept.push(e.path.clone());
            continue;
        }
        if old_lower.get(&lower).is_some_and(|h| **h == e.sha256) {
            continue;
        }
        if !sent.contains(&e.sha256) && !old_hashes.contains(&e.sha256) {
            p.missing.push(e.sha256.clone());
            continue;
        }
        p.put.push((e.sha256.clone(), e.path.clone()));
    }
    for path in old.keys() {
        let lower = path.to_ascii_lowercase();
        if !listed.contains(&lower) && !lower.starts_with("server/") && !lower.eq_ignore_ascii_case(super::content_http::BUILD_ID) {
            p.remove.push(path.clone());
        }
    }
    p.missing.sort();
    p.missing.dedup();
    p
}

/// The plan's text for the window ([`READY`]).
pub fn plan_text(id: &str, from: &str, p: &Plan) -> String {
    let mut t = format!("nvf-update 1\nid {id}\nfrom {from}\n");
    for (sha, path) in &p.put {
        t.push_str(&format!("put {sha} {path}\n"));
    }
    for path in &p.remove {
        t.push_str(&format!("remove {path}\n"));
    }
    t
}

/// Answer a request under `/update/` (`content_http`); `r` holds what follows its head.
pub fn answer(head: &str, r: &mut BufReader<TcpStream>, s: &mut TcpStream) -> std::io::Result<()> {
    let reply = |s: &mut TcpStream, code: &str, text: &str| -> std::io::Result<()> {
        write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n{text}", text.len())?;
        s.flush()
    };
    // A refusal is read by its sender only when what it was still sending has been taken
    // off the line first (a connection closed on unread bytes is reset, and the answer lost):
    // up to [`REFUSED_READ`] of it is read and thrown away.
    let len = header(head, "content-length").and_then(|v| v.parse::<u64>().ok());
    let mut left = len.unwrap_or(0);
    let Some(key) = KEY.get() else {
        drain(r, left);
        return reply(s, "404 Not Found", "updates are off on this server (server.toml update-key)\n");
    };
    let peer = s.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
    if !header(head, HEADER).is_some_and(|k| same_key(k, key)) {
        bevy::log::warn!("update: a request from {peer} with a wrong key: refused");
        std::thread::sleep(WRONG_KEY_WAIT);
        drain(r, left);
        return reply(s, "403 Forbidden", "wrong update key (server.toml update-key and nvfo-publish.ini key differ)\n");
    }
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let Some(len) = len else { return reply(s, "411 Length Required", "Content-Length is needed\n") };
    let Some(root) = root() else { return reply(s, "500 Internal Server Error", "the server's folder is not known\n") };
    match (method, target) {
        ("PUT", t) if t.strip_prefix("/update/files/").is_some_and(is_hash) => {
            let sha = t["/update/files/".len()..].to_ascii_lowercase();
            if len > MOST_FILE {
                drain(r, left);
                return reply(s, "413 Content Too Large", "too big\n");
            }
            match receive(&root, &sha, &mut left, r) {
                Ok(()) => reply(s, "200 OK", "ok\n"),
                Err(e) => {
                    bevy::log::warn!("update: a file from {peer}: {e}");
                    drain(r, left);
                    reply(s, "400 Bad Request", &format!("{e}\n"))
                }
            }
        }
        ("POST", "/update/apply") => {
            if len > MOST_LIST {
                drain(r, left);
                return reply(s, "413 Content Too Large", "too big\n");
            }
            let mut body = String::new();
            r.take(len).read_to_string(&mut body)?;
            // nvfo-publish's check of its key before it sends a file (§26.185): a list
            // with nothing in it, refused as any that is no build's, but no warning.
            if body.trim().is_empty() {
                bevy::log::info!("update: {peer} checked its key: it is this server's");
                return reply(s, "409 Conflict", "the key is this server's; no build's list was sent\n");
            }
            match apply(&root, &body) {
                Ok(text) => {
                    bevy::log::info!("update: {text} (from {peer})");
                    reply(s, "200 OK", &format!("{text}\n"))
                }
                Err(e) => {
                    bevy::log::warn!("update: the list from {peer} is refused: {e}");
                    reply(s, "409 Conflict", &format!("{e}\n"))
                }
            }
        }
        _ => {
            drain(r, left);
            reply(s, "404 Not Found", "no such request\n")
        }
    }
}

/// Read and throw away what a refused request was still sending: `left` bytes, at most
/// [`REFUSED_READ`] ([`answer`]).
fn drain(r: &mut BufReader<TcpStream>, left: u64) {
    let _ = std::io::copy(&mut r.take(left.min(REFUSED_READ)), &mut std::io::sink());
}

/// Take one file of `left` bytes into `update/blobs/<sha>`; `left` is what was not read of
/// it when this ends.
fn receive(root: &Path, sha: &str, left: &mut u64, r: &mut BufReader<TcpStream>) -> Result<(), String> {
    let len = *left;
    let blobs = root.join(DIR).join("blobs");
    std::fs::create_dir_all(&blobs).map_err(|e| format!("{}: {e}", blobs.display()))?;
    let dest = blobs.join(sha);
    let part = blobs.join(format!("{sha}.part"));
    let mut out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut h = fnv_util::sha256::Stream::new();
    let mut buf = vec![0u8; 1 << 16];
    while *left > 0 {
        let take = (*left).min(buf.len() as u64) as usize;
        let n = r.read(&mut buf[..take]).map_err(|e| format!("the file stopped coming: {e}"))?;
        if n == 0 {
            return Err(format!("the file stopped coming ({} of {len} bytes)", len - *left));
        }
        h.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", part.display()))?;
        *left -= n as u64;
    }
    drop(out);
    if fnv_util::sha256::to_hex(&h.finish()) != sha {
        let _ = std::fs::remove_file(&part);
        return Err("the file came wrong (its SHA-256 differs)".into());
    }
    std::fs::rename(&part, &dest).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Take a new build's list: write the plan or say what is missing.
fn apply(root: &Path, text: &str) -> Result<String, String> {
    let _one = APPLYING.lock().map_err(|_| "busy".to_string())?;
    let (id, new) = parse_list(text)?;
    // The old build: as the server lists it (its folder's files at its start).
    let listed = super::content_http::build().read().map(|b| b.0.clone()).unwrap_or_default();
    let (from, old_entries) = if listed.is_empty() { (String::from("none"), Vec::new()) } else { parse_list(&listed).unwrap_or_default() };
    let old: BTreeMap<String, String> = old_entries.iter().map(|e| (e.path.clone(), e.sha256.clone())).collect();
    let blobs = root.join(DIR).join("blobs");
    let sent: BTreeSet<String> = std::fs::read_dir(&blobs).map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().filter(|n| is_hash(n)).map(str::to_ascii_lowercase)).collect()).unwrap_or_default();
    let p = plan(&new, &old, &sent, |path| root.join(path).is_file() || super::quests::keeps(root, path));
    if !p.missing.is_empty() {
        return Err(format!("{} files were not sent: {}", p.missing.len(), p.missing.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
    }
    // A file the old build has under another path: copied into the blobs now.
    std::fs::create_dir_all(&blobs).map_err(|e| format!("{}: {e}", blobs.display()))?;
    for (sha, _) in &p.put {
        let blob = blobs.join(sha);
        if blob.is_file() {
            continue;
        }
        let Some(src) = old_entries.iter().find(|e| &e.sha256 == sha) else { continue };
        std::fs::copy(root.join(&src.path), &blob).map_err(|e| format!("{}: {e}", src.path))?;
    }
    let ready = root.join(READY);
    let tmp = ready.with_extension("tmp");
    std::fs::write(&tmp, plan_text(&id, &from, &p)).and_then(|()| std::fs::rename(&tmp, &ready)).map_err(|e| format!("{}: {e}", ready.display()))?;
    if let Ok(mut pending) = PENDING.lock() {
        *pending = Some(id.clone());
    }
    Ok(format!("build {id} ready over {from}: {} files to put, {} to remove, {} of server/ kept; the server restarts in {} s", p.put.len(), p.remove.len(), p.kept.len(), warn_seconds()))
}

/// The countdown's warnings, in seconds before the restart (module notes).
pub fn warnings(total: u32) -> Vec<u32> {
    let mut w: Vec<u32> = [total, 120, 60, 30, 10].into_iter().filter(|&t| t <= total && t > 0).collect();
    w.dedup();
    w
}

/// The time left as players read it: `5 min`, `1 min 30 s`, `10 s`.
pub fn time_text(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(sha: char, path: &str) -> Entry {
        Entry { sha256: sha.to_string().repeat(64), size: 1, path: path.into() }
    }

    #[test]
    fn a_list_is_read_and_its_paths_kept_inside() {
        let h = "ab".repeat(32);
        let (id, l) = parse_list(&format!("nvf-build 1\nid 1a2b3c\n{h} 3 nvforever.exe\n{h} 7 build-id.txt\n")).unwrap();
        assert_eq!((id.as_str(), l.len()), ("1a2b3c", 2));
        for bad in ["../x", "home-server/server.sqlite3", "update/ready.txt", "backups/x", "server/server.toml", "C:/x", "a\\b", "x.zip"] {
            assert!(parse_list(&format!("nvf-build 1\nid a\n{h} 1 build-id.txt\n{h} 1 {bad}\n")).is_err(), "{bad}");
        }
        assert!(parse_list(&format!("nvf-build 1\nid a\n{h} 1 game.exe\n")).is_err(), "no build-id.txt");
        assert!(parse_list(&format!("nvf-build 1\nid ../a\n{h} 1 build-id.txt\n")).is_err(), "a name with slashes");
    }

    #[test]
    fn the_plan_puts_what_changed_and_keeps_the_servers_settings() {
        let old: BTreeMap<String, String> = [("nvforever.exe", 'a'), ("build-id.txt", 'b'), ("old.dll", 'c'), ("server/loot.toml", 'd'), ("schemas/x.json", 'e')].iter().map(|(p, c)| (p.to_string(), c.to_string().repeat(64))).collect();
        let new = [e('f', "nvforever.exe"), e('9', "build-id.txt"), e('d', "server/loot.toml"), e('0', "server/new.toml"), e('e', "schemas/x.json"), e('e', "schemas/copy.json"), e('7', "lost.bin")];
        let sent: BTreeSet<String> = ['f', '9', '0'].iter().map(|c| c.to_string().repeat(64)).collect();
        let p = plan(&new, &old, &sent, |p| p == "server/loot.toml");
        assert_eq!(p.put.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["nvforever.exe", "build-id.txt", "server/new.toml", "schemas/copy.json"]);
        assert_eq!(p.remove, ["old.dll"]);
        assert_eq!(p.kept, ["server/loot.toml"]);
        assert_eq!(p.missing, ["7".repeat(64)]);
        let t = plan_text("new", "old", &p);
        assert!(t.starts_with("nvf-update 1\nid new\nfrom old\nput ") && t.contains("\nremove old.dll\n"));
    }

    #[test]
    fn keys_and_countdown() {
        assert!(same_key("abcdefghijkl", "abcdefghijkl") && !same_key("abcdefghijkl", "abcdefghijkm") && !same_key("abc", "abcd"));
        assert_eq!(header("PUT /x HTTP/1.1\r\nX-NVF-Update-Key: k1\r\n", HEADER), Some("k1"));
        assert_eq!(warnings(300), [300, 120, 60, 30, 10]);
        assert_eq!(warnings(45), [45, 30, 10]);
        assert_eq!(warnings(0), Vec::<u32>::new());
        assert_eq!((time_text(300), time_text(90), time_text(10)), ("5 min".to_string(), "1 min 30 s".to_string(), "10 s".to_string()));
    }
}
