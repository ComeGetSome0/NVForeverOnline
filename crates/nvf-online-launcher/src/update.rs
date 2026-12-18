//! Bringing the build in the launcher's folder up to the server's (module notes in main.rs).
//!
//! The server lists its build at `GET /build/manifest` on its HTTP port (the game's port + 1
//! unless its server.toml says otherwise), as text:
//!
//! ```text
//! nvf-build 1
//! id <the build's name>
//! <sha256> <size> <path/inside/the/build>
//! ```
//!
//! and hands out each file at `GET /files/<sha256>` (engine/nvforever/src/online/content_http.rs).
//! A file here that already has the size and hash is kept; any other is fetched into
//! `<file>.part` (resumed when one is there), checked by hash and put in place. Files the
//! list no longer names are left alone; so are the player's own (`home-*`, ads_sway.ini,
//! server.toml, the launcher's settings), which the server never lists.

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// The game's own port, when the address names none (engine/nvforever: online::DEFAULT_PORT).
pub const GAME_PORT: u16 = 47960;
/// The file holding the build's name, in the build's folder.
pub const BUILD_ID: &str = "build-id.txt";
/// The launcher's own settings, beside it.
pub const SETTINGS: &str = "nvfo-launcher.ini";

/// What the worker says while it works.
pub enum Note {
    Line(String),
    /// Bytes fetched so far of the bytes to fetch.
    Progress(u64, u64),
    /// Done: the server's build's name, how many files were fetched, and whether the
    /// launcher itself was replaced (it starts again).
    Done { id: String, fetched: usize, relaunch: bool },
    /// Only checked: the server's build's name and how many files (bytes) differ.
    Checked { id: String, files: usize, bytes: u64 },
    Failed(String),
}

pub struct Entry {
    pub sha256: String,
    pub size: u64,
    pub path: String,
}

/// `host` or `host:port` → the HTTP base (`http://host:<port + 1>`) and the game's address.
pub fn http_base(address: &str) -> Result<String, String> {
    let a = address.trim();
    if a.is_empty() {
        return Err("type the server's address first".into());
    }
    let (host, port) = match a.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, p.parse::<u16>().map_err(|_| format!("\"{p}\" is not a port"))?),
        _ => (a, GAME_PORT),
    };
    Ok(format!("http://{host}:{}", port.saturating_add(1)))
}

/// A path the server lists is taken only inside the folder, and never one of the player's own.
pub fn safe_path(p: &str) -> Option<PathBuf> {
    let path = Path::new(p);
    if p.is_empty() || p.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => out.push(s),
            _ => return None,
        }
    }
    if is_players_own(&out) {
        return None;
    }
    Some(out)
}

/// The player's own files, never replaced: `home-*` folders, ads_sway.ini, the server's
/// settings (`server.toml`, and `server.ini` with its backups from before online stage 9),
/// the launcher's settings, the owner's `nvfo-publish.ini`, and a server's `update/` and
/// `backups/` folders (§26.169) (the server leaves the same ones out of its list).
pub fn is_players_own(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(Component::Normal(first)) = comps.next() else { return true };
    let first = first.to_string_lossy().to_ascii_lowercase();
    let top_file = comps.next().is_none();
    first.starts_with("home-") || (!top_file && matches!(first.as_str(), "update" | "backups")) || (top_file && (matches!(first.as_str(), "ads_sway.ini" | "server.toml" | SETTINGS | "nvfo-publish.ini") || first.starts_with("server.ini")))
}

pub fn parse_manifest(text: &str) -> Result<(String, Vec<Entry>), String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("nvf-build 1") {
        return Err("the server's answer is not a build list (an older server?)".into());
    }
    let mut id = String::new();
    let mut entries = Vec::new();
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
        let (Some(sha), Some(size), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!("a line of the build list cannot be read: {l}"));
        };
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("a line of the build list cannot be read: {l}"));
        }
        let size = size.parse().map_err(|_| format!("a line of the build list cannot be read: {l}"))?;
        entries.push(Entry { sha256: sha.to_ascii_lowercase(), size, path: path.to_string() });
    }
    Ok((id, entries))
}

pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(5))).timeout_recv_body(Some(Duration::from_secs(30))).http_status_as_error(false).build().into()
}

pub fn fetch_manifest(base: &str) -> Result<(String, Vec<Entry>), String> {
    let resp = agent().get(&format!("{base}/build/manifest")).call().map_err(|e| format!("the server's file port ({base}) does not answer: {e}. Is the server on, and its TCP port open?"))?;
    match resp.status().as_u16() {
        200 => {}
        404 => return Err("the server hands out no build (its folder has no build-id.txt)".into()),
        s => return Err(format!("the server answered {s} for its build list")),
    }
    let text = resp.into_body().into_with_config().limit(16 << 20).read_to_string().map_err(|e| format!("the build list stopped coming: {e}"))?;
    parse_manifest(&text)
}

/// The files of `entries` that differ here, with the paths they go to.
fn needed<'a>(dir: &Path, entries: &'a [Entry], tx: &Sender<Note>) -> Result<Vec<(&'a Entry, PathBuf)>, String> {
    let mut out = Vec::new();
    for e in entries {
        let rel = safe_path(&e.path).ok_or_else(|| format!("the server lists a path outside the folder or one of yours: {}", e.path))?;
        let dest = dir.join(&rel);
        let same = std::fs::metadata(&dest).is_ok_and(|m| m.len() == e.size) && hash_file(&dest).is_ok_and(|h| h == e.sha256);
        if !same {
            out.push((e, dest));
        }
    }
    let _ = tx.send(Note::Line(format!("{} of {} files differ from the server's", out.len(), entries.len())));
    Ok(out)
}

/// Fetch one file into `<dest>.part` (resumed), check it and put it in place. `done` is the
/// bytes fetched before it, `total` all to fetch.
fn fetch_file(base: &str, e: &Entry, dest: &Path, done: u64, total: u64, tx: &Sender<Note>, self_exe: Option<&Path>) -> Result<bool, String> {
    let part = PathBuf::from(format!("{}.part", dest.display()));
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > e.size {
        have = 0;
    }
    let mut req = agent().get(&format!("{base}/files/{}", e.sha256));
    if have > 0 {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let resp = req.call().map_err(|err| format!("{}: {err}", e.path))?;
    let resumed = match resp.status().as_u16() {
        206 if have > 0 => true,
        200 => false,
        s => return Err(format!("the server answered {s} for {}", e.path)),
    };
    let mut out = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(&part).map_err(|err| format!("{}: {err}", part.display()))?;
    let mut n_total = if resumed { have } else { 0 };
    let mut body = resp.into_body().into_with_config().limit(e.size.saturating_sub(n_total).saturating_add(1)).reader();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body.read(&mut buf).map_err(|err| format!("{} stopped coming: {err} (press Update again to go on)", e.path))?;
        if n == 0 {
            break;
        }
        n_total += n as u64;
        if n_total > e.size {
            return Err(format!("the server sent more bytes than {} has", e.path));
        }
        out.write_all(&buf[..n]).map_err(|err| format!("{}: {err}", part.display()))?;
        let _ = tx.send(Note::Progress(done + n_total, total));
    }
    out.flush().map_err(|err| err.to_string())?;
    drop(out);
    if n_total != e.size {
        return Err(format!("{} of {} bytes of {} came: press Update again to go on", n_total, e.size, e.path));
    }
    if hash_file(&part).map_err(|err| err.to_string())? != e.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{} came wrong (its SHA-256 differs): thrown away, press Update again", e.path));
    }
    // The launcher itself runs: Windows lets a running program be renamed, not replaced.
    let is_self = self_exe.is_some_and(|s| same_file(s, dest));
    if is_self {
        let old = dest.with_extension("exe.old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(dest, &old).map_err(|err| format!("{}: {err}", dest.display()))?;
    }
    std::fs::rename(&part, dest).map_err(|err| format!("{} cannot be replaced ({err}): close the game and the server if they run from this folder, then press Update again", dest.display()))?;
    Ok(is_self)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The worker: check (and with `apply`, fetch) the server's build into `dir`.
pub fn run(dir: PathBuf, address: String, apply: bool, tx: Sender<Note>) {
    let r = (|| -> Result<Note, String> {
        let base = http_base(&address)?;
        let _ = tx.send(Note::Line(format!("asking {base} for its build…")));
        let (id, entries) = fetch_manifest(&base)?;
        let _ = tx.send(Note::Line(format!("the server's build: {id} ({} files); comparing with this folder…", entries.len())));
        let need = needed(&dir, &entries, &tx)?;
        let total: u64 = need.iter().map(|(e, _)| e.size).sum();
        if !apply {
            return Ok(Note::Checked { id, files: need.len(), bytes: total });
        }
        let self_exe = std::env::current_exe().ok();
        let mut done = 0;
        let mut relaunch = false;
        for (e, dest) in &need {
            let _ = tx.send(Note::Line(format!("fetching {} ({})", e.path, megabytes(e.size))));
            relaunch |= fetch_file(&base, e, dest, done, total, &tx, self_exe.as_deref())?;
            done += e.size;
        }
        Ok(Note::Done { id, fetched: need.len(), relaunch })
    })();
    let _ = tx.send(r.unwrap_or_else(Note::Failed));
}

pub fn megabytes(b: u64) -> String {
    format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(http_base("1.2.3.4").unwrap(), "http://1.2.3.4:47961");
        assert_eq!(http_base(" host:5000 ").unwrap(), "http://host:5001");
        assert!(http_base("").is_err());
        assert!(http_base("h:x").is_err());
    }

    #[test]
    fn paths_stay_inside_and_off_the_players_own() {
        assert!(safe_path("nvforever.exe").is_some());
        assert!(safe_path("schemas/fnv/a.json").is_some());
        assert!(safe_path("../x").is_none());
        assert!(safe_path("/etc/x").is_none());
        assert!(safe_path("C:\\x").is_none());
        assert!(safe_path("home-player/x").is_none());
        assert!(safe_path("server.ini").is_none());
        assert!(safe_path("server.toml").is_none() && safe_path("server.ini.bak").is_none());
        assert!(safe_path("ads_sway.ini").is_none());
        assert!(safe_path("nvfo-launcher.ini").is_none());
        assert!(safe_path("server/server.ini").is_some());
        assert!(safe_path("nvfo-publish.ini").is_none() && safe_path("backups/x/y.exe").is_none() && safe_path("update/blobs/x").is_none());
    }

    #[test]
    fn a_list_is_read() {
        let h = "ab".repeat(32);
        let (id, e) = parse_manifest(&format!("nvf-build 1\nid 590e28b\n{h} 12 lang/ru file.toml\n")).unwrap();
        assert_eq!(id, "590e28b");
        assert_eq!(e[0].path, "lang/ru file.toml");
        assert_eq!(e[0].size, 12);
        assert!(parse_manifest("hello").is_err());
    }
}
