//! `nvfo-publish`: the server's owner puts the test build of this folder on the online server
//! (docs/design/online-server.md §26.169). The server must have `update-key` in its
//! server.toml; this side reads the server's address and that key from `nvfo-publish.ini`
//! beside it (written empty the first time), or from its command line
//! (`nvfo-publish <address> <key>`).
//!
//! 1. The folder's files are listed and hashed as the server lists its own build (the same
//!    files left out: the players' and the owner's own, zips, logs, `update\`, `backups\`,
//!    and `nvfo-publish.ini` with its key). The folder must hold `build-id.txt`.
//! 2. The server's build list (`GET /build/manifest`; none on a server with no build yet)
//!    says what it has; every file whose hash it lacks is sent
//!    (`PUT /update/files/<sha256>`, the key in `x-nvf-update-key`), after the key is
//!    checked with a request that sends nothing.
//! 3. The whole list goes as `POST /update/apply`: the server answers what changes and
//!    counts down to its restart; the server window puts the files in place.

use crate::update::{hash_file, http_base, megabytes, parse_manifest};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The settings file, beside the program.
pub const SETTINGS: &str = "nvfo-publish.ini";
/// The key's header (engine/nvforever's `online::server::update::HEADER`).
const HEADER: &str = "x-nvf-update-key";
/// The most files a build may hold (as the server's `BUILD_MOST_FILES`).
const MOST_FILES: usize = 20_000;

/// The server refused the key.
const WRONG_KEY: &str = "the server refused the key: the key of nvfo-publish.ini is not the update-key of the server's server.toml (the same characters, no quotes in the ini; restart the server after changing its key)";

const TEMPLATE: &str = "; nvfo-publish: puts this folder's build on the online server (online-server.md §26.169).
; The server's address (as players type it) and the update-key of its server.toml.
; Keep this file to yourself: it is never sent to the server or to players.
server =
key =
";

/// A path of the folder the server never takes or hands out (its `build_keeps_out` and
/// `update::build_path`), `/` between folders.
pub fn left_out(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let first = lower.split('/').next().unwrap_or("");
    let top = !lower.contains('/');
    first.starts_with("home-")
        || matches!(first, "update" | "backups")
        || (top && (matches!(lower.as_str(), "ads_sway.ini" | "server.toml" | "discord.toml" | "discord-message.txt" | "nvfo-launcher.ini" | SETTINGS) || lower.starts_with("server.ini")))
        || matches!(lower.as_str(), "server/server.toml" | "server/discord.toml" | "server/discord-message.txt")
        || lower.starts_with("server/server.ini")
        || [".zip", ".part", ".lock", ".log", ".old", ".tmp", ".pdb"].iter().any(|e| lower.ends_with(e))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        if ft.is_symlink() || left_out(&rel) {
            continue;
        }
        if ft.is_dir() {
            walk(root, &path, out)?;
        } else if ft.is_file() {
            out.push((rel, path));
            if out.len() > MOST_FILES {
                return Err(format!("more than {MOST_FILES} files: not a test build's folder"));
            }
        }
    }
    Ok(())
}

/// The server's address and key: the command line's, else the settings file's.
pub fn settings(dir: &Path, args: &[String]) -> Result<(String, String), String> {
    if let [server, key] = args {
        return Ok((server.clone(), key.clone()));
    }
    let file = dir.join(SETTINGS);
    let Ok(text) = std::fs::read_to_string(&file) else {
        let _ = std::fs::write(&file, TEMPLATE);
        return Err(format!("{} was written: put the server's address and its update-key in it, then run this again", file.display()));
    };
    let get = |name: &str| text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().trim_matches(['"', '\'']).to_string()).unwrap_or_default();
    let (server, key) = (get("server"), get("key"));
    if server.is_empty() || key.is_empty() {
        return Err(format!("{} names no server or no key: fill them in", file.display()));
    }
    Ok((server, key))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(10))).http_status_as_error(false).build().into()
}

/// A file read for sending, its bytes counted for the progress line.
struct Counted<'a, R> {
    inner: R,
    sent: &'a mut u64,
    total: u64,
    shown: u64,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        *self.sent += n as u64;
        if *self.sent - self.shown >= 8 << 20 || n == 0 {
            self.shown = *self.sent;
            eprint!("\r  {} of {}   ", megabytes(*self.sent), megabytes(self.total));
        }
        Ok(n)
    }
}

/// Put this folder's build on the server; each line it says goes to `say`.
pub fn run(dir: &Path, address: &str, key: &str, say: &mut dyn FnMut(String)) -> Result<String, String> {
    let base = http_base(address)?;
    let id = std::fs::read_to_string(dir.join(crate::update::BUILD_ID)).map_err(|_| format!("{} has no build-id.txt: not a test build's folder", dir.display()))?;
    let id = id.lines().next().unwrap_or("").trim().to_string();
    say(format!("this folder's build: {id}; listing its files…"));
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    files.sort();
    let mut list = format!("nvf-build 1\nid {id}\n");
    let mut mine = Vec::new();
    for (rel, path) in &files {
        let size = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
        let sha = hash_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
        list.push_str(&format!("{sha} {size} {rel}\n"));
        mine.push((sha, size, rel.clone(), path.clone()));
    }
    say(format!("{} files; asking {base} for its build…", files.len()));
    let resp = agent().get(&format!("{base}/build/manifest")).call().map_err(|e| format!("the server's file port ({base}) does not answer: {e}. Is the server on, and its TCP port open?"))?;
    let theirs: BTreeSet<String> = match resp.status().as_u16() {
        200 => {
            let text = resp.into_body().into_with_config().limit(16 << 20).read_to_string().map_err(|e| e.to_string())?;
            let (their_id, entries) = parse_manifest(&text)?;
            say(format!("the server runs build {their_id} ({} files)", entries.len()));
            entries.into_iter().map(|e| e.sha256).collect()
        }
        404 => {
            say("the server has no build listed yet: every file is sent".into());
            BTreeSet::new()
        }
        s => return Err(format!("the server answered {s} for its build list")),
    };
    // The key first, with a request that sends nothing: a refusal of a file half sent is
    // lost when the server closes the line. An empty list is refused with 409 by a server
    // that takes the key.
    let resp = agent().post(&format!("{base}/update/apply")).header(HEADER, key).send(&[] as &[u8]).map_err(|e| format!("the key's check: {e}"))?;
    let code = resp.status().as_u16();
    let text = resp.into_body().read_to_string().unwrap_or_default();
    match code {
        403 => return Err(WRONG_KEY.into()),
        404 => return Err(format!("the server takes no builds: {}", text.trim())),
        _ => say("the server takes the key".into()),
    }
    let mut sent = BTreeSet::new();
    let to_send: Vec<_> = mine.iter().filter(|(sha, ..)| !theirs.contains(sha) && sent.insert(sha.clone())).collect();
    let total: u64 = to_send.iter().map(|(_, size, ..)| size).sum();
    say(format!("{} files to send ({})", to_send.len(), megabytes(total)));
    let mut done = 0u64;
    for (sha, size, rel, path) in to_send {
        say(format!("sending {rel} ({})", megabytes(*size)));
        let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut body = Counted { inner: f, sent: &mut done, total, shown: 0 };
        let resp = agent()
            .put(&format!("{base}/update/files/{sha}"))
            .header(HEADER, key)
            .header("Content-Length", &size.to_string())
            .send(ureq::SendBody::from_reader(&mut body))
            .map_err(|e| format!("{rel}: {e} (the server's Log says why on a line starting with \"update:\")"))?;
        eprintln!();
        let code = resp.status().as_u16();
        let text = resp.into_body().read_to_string().unwrap_or_default();
        match code {
            200 => {}
            403 => return Err(WRONG_KEY.into()),
            404 => return Err(format!("the server takes no builds: {}", text.trim())),
            _ => return Err(format!("{rel}: the server answered {code}: {}", text.trim())),
        }
    }
    say("asking the server to take the build…".into());
    let resp = agent().post(&format!("{base}/update/apply")).header(HEADER, key).send(list.as_bytes()).map_err(|e| format!("the build's list: {e}"))?;
    let code = resp.status().as_u16();
    let text = resp.into_body().read_to_string().unwrap_or_default();
    match code {
        200 => Ok(text.trim().to_string()),
        403 => Err(WRONG_KEY.into()),
        _ => Err(format!("the server answered {code}: {}", text.trim())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_and_players_own_stay_here() {
        for p in ["nvfo-publish.ini", "home-player/x", "update/blobs/x", "backups/x/y", "server.toml", "server/server.toml", "server/discord.toml", "discord.toml", "server/discord-message.txt", "x.zip", "nvfo-launcher.ini"] {
            assert!(left_out(p), "{p}");
        }
        for p in ["nvforever.exe", "build-id.txt", "server/loot.toml", "server/examples/discord.toml", "schemas/a.json", "nvfo-publish.exe"] {
            assert!(!left_out(p), "{p}");
        }
    }

    #[test]
    fn settings_come_from_the_file_or_the_line() {
        let dir = std::env::temp_dir().join(format!("nvfo-publish-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(settings(&dir, &[]).unwrap_err().contains("was written"));
        assert!(settings(&dir, &[]).unwrap_err().contains("no server"));
        std::fs::write(dir.join(SETTINGS), "server = 1.2.3.4\nkey = 'secret-key-123'\n").unwrap();
        assert_eq!(settings(&dir, &[]).unwrap(), ("1.2.3.4".to_string(), "secret-key-123".to_string()));
        assert_eq!(settings(&dir, &["h".into(), "k".into()]).unwrap(), ("h".to_string(), "k".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
