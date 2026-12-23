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
//! A file here that already has the size and hash is kept. The others are an update, taken
//! whole or not at all (§26.193):
//!
//! 1. Each is fetched into `launcher-update/new/<path>.part` (resumed when one is there)
//!    and checked by hash. Nothing of the build is touched yet: a fetch that stops, a wrong
//!    file or a server gone leaves the folder as it was, the build that ran before.
//! 2. Only when every one is there, they are switched in: each file of the build moves to
//!    `launcher-update/old/<path>.old` and the new one takes its place (renames in one
//!    folder's volume). A switch that fails (a file held open) puts back what was switched,
//!    so the folder is again the build before.
//! 3. The switch is written down first (`launcher-update/applying.tmp`): a launcher that
//!    finds it at its start (the computer went off midway) puts the build before back.
//!
//! `old/` stays until the next update: `roll_back` (`--rollback`, the window's button)
//! swaps the build before in again. Files the list no longer names are left alone; so are
//! the player's own (`home-*`, ads_sway.ini, server.toml, the launcher's settings), which
//! the server never lists. The names end in `.part`, `.old` and `.tmp` so that a server
//! run from such a folder, and `nvfo-publish`, never list them.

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

/// The update's own folder in the build's (module notes).
pub const STAGING: &str = "launcher-update";
const JOURNAL: &str = "applying.tmp";

/// The build's file the window shows on top as what is new (§26.194): plain text the
/// server's owner writes, handed out with the build like any other file.
pub const NOTES: &str = "patch-notes.txt";
/// The most of it that is fetched to be shown.
const NOTES_MOST: u64 = 256 * 1024;

/// What the worker says while it works.
pub enum Note {
    Line(String),
    /// The server's build's patch notes, read before anything is fetched.
    Notes(String),
    /// Bytes fetched so far of the bytes to fetch.
    Progress(u64, u64),
    /// Done: the server's build's name, how many files were fetched, and whether the
    /// launcher itself was replaced (it starts again).
    Done { id: String, fetched: usize, relaunch: bool },
    /// Only checked: the server's build's name and how many files (bytes) differ.
    Checked { id: String, files: usize, bytes: u64 },
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
/// the launcher's settings, the owner's `nvfo-publish.ini`, a quest author's
/// `nvf-editor.toml` and `quests-editor/` (§26.255), and a server's `update/` and
/// `backups/` folders (§26.169) (the server leaves the same ones out of its list).
pub fn is_players_own(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(Component::Normal(first)) = comps.next() else { return true };
    let first = first.to_string_lossy().to_ascii_lowercase();
    let top_file = comps.next().is_none();
    first == STAGING || first.starts_with("home-") || (!top_file && matches!(first.as_str(), "update" | "backups" | "quests-editor")) || (top_file && (matches!(first.as_str(), "ads_sway.ini" | "server.toml" | SETTINGS | "nvfo-publish.ini" | "nvf-editor.toml") || first.starts_with("server.ini")))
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

/// Every wait has an end: a hung server still takes connections and never answers.
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(5))).timeout_recv_response(Some(Duration::from_secs(20))).timeout_recv_body(Some(Duration::from_secs(30))).http_status_as_error(false).build().into()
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

/// A small file of the list as text, fetched by its hash and checked (at most `most` bytes).
fn fetch_small(base: &str, e: &Entry, most: u64) -> Option<Vec<u8>> {
    if e.size > most {
        return None;
    }
    let resp = agent().get(&format!("{base}/files/{}", e.sha256)).call().ok()?;
    if resp.status().as_u16() != 200 {
        return None;
    }
    let bytes = resp.into_body().into_with_config().limit(most + 1).read_to_vec().ok()?;
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    (hash == e.sha256).then_some(bytes)
}

/// The server's list as far as its owner signed it (`trust`, §26.195): the list unchanged
/// when this launcher holds no key or the server is this computer.
fn signed(base: &str, address: &str, id: &str, entries: Vec<Entry>, keys: &[&str], tx: &Sender<Note>) -> Result<Vec<Entry>, String> {
    if keys.is_empty() {
        return Ok(entries);
    }
    if crate::trust::is_local(address) {
        let _ = tx.send(Note::Line("the server is this computer: its build's signature is not asked for".into()));
        return Ok(entries);
    }
    let unsigned = "the server's build is not signed by the server's owner: nothing of it is taken (the owner signs a build with nvfo-publish)";
    let e = entries.iter().find(|e| e.path.eq_ignore_ascii_case(crate::trust::SIGNATURE)).ok_or(unsigned)?;
    let file = fetch_small(base, e, 4 << 20).ok_or("the build's signature could not be fetched from the server")?;
    let (kept, left) = crate::trust::signed_only(id, entries, &String::from_utf8_lossy(&file), keys)?;
    let _ = tx.send(Note::Line(if left == 0 { "the build is signed by the server's owner".to_string() } else { format!("the build is signed by the server's owner; {left} files the server lists are not in the signed build and are left out") }));
    Ok(kept)
}

/// The server's patch notes: the list's [`NOTES`], from this folder when it is the same
/// file, else fetched by its hash and checked. None when the build has none (or too long).
fn fetch_notes(base: &str, dir: &Path, entries: &[Entry]) -> Option<String> {
    let e = entries.iter().find(|e| e.path.eq_ignore_ascii_case(NOTES))?;
    let here = dir.join(NOTES);
    let bytes = if std::fs::metadata(&here).is_ok_and(|m| m.len() == e.size) && hash_file(&here).is_ok_and(|h| h == e.sha256) {
        std::fs::read(&here).ok()?
    } else {
        fetch_small(base, e, NOTES_MOST)?
    };
    Some(String::from_utf8_lossy(&bytes).into_owned())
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

/// `<name><suffix>` beside nothing: the staged and the kept-back names of a build's file.
fn with_suffix(root: PathBuf, rel: &Path, suffix: &str) -> PathBuf {
    let mut name = rel.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    root.join(rel).with_file_name(name)
}

/// Where a file of the update waits until every one is there.
fn part_of(dir: &Path, rel: &Path) -> PathBuf {
    with_suffix(dir.join(STAGING).join("new"), rel, ".part")
}

/// Where the build's file an update replaced is kept.
fn old_of(dir: &Path, rel: &Path) -> PathBuf {
    with_suffix(dir.join(STAGING).join("old"), rel, ".old")
}

fn make_parent(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(d) => std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display())),
        None => Ok(()),
    }
}

/// Fetch one file into its `.part` (resumed; kept when it is whole already) and check it.
/// The build's own file is not touched. `done` is the bytes fetched before it, `total` all
/// to fetch.
fn fetch_file(base: &str, e: &Entry, part: &Path, done: u64, total: u64, tx: &Sender<Note>) -> Result<(), String> {
    make_parent(part)?;
    let mut have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if have == e.size && hash_file(part).is_ok_and(|h| h == e.sha256) {
        let _ = tx.send(Note::Progress(done + e.size, total));
        return Ok(());
    }
    if have >= e.size {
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
    let mut out = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(part).map_err(|err| format!("{}: {err}", part.display()))?;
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
    if hash_file(part).map_err(|err| err.to_string())? != e.sha256 {
        let _ = std::fs::remove_file(part);
        return Err(format!("{} came wrong (its SHA-256 differs): thrown away, press Update again", e.path));
    }
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Put one switched file back: the new one to its `.part` again (no second fetch), the
/// build's own from `old/` to its place.
fn unswitch(dir: &Path, rel: &Path) -> std::io::Result<()> {
    let (dest, part, old) = (dir.join(rel), part_of(dir, rel), old_of(dir, rel));
    if !old.exists() && part.exists() {
        // Never switched: the build's own file is in its place.
        return Ok(());
    }
    if dest.exists() {
        if part.exists() {
            std::fs::remove_file(&dest)?;
        } else {
            if let Some(d) = part.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::rename(&dest, &part)?;
        }
    }
    if old.exists() {
        std::fs::rename(&old, &dest)?;
    }
    Ok(())
}

/// Switch every staged file of `rels` in (module notes, step 2), all or none. Whether the
/// running launcher was among them.
fn switch_in(dir: &Path, rels: &[PathBuf], self_exe: Option<&Path>) -> Result<bool, String> {
    let staging = dir.join(STAGING);
    // The build kept back by the update before this one goes now.
    let _ = std::fs::remove_dir_all(staging.join("old"));
    let journal = staging.join(JOURNAL);
    let list: String = rels.iter().map(|r| format!("{}\n", r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))).collect();
    std::fs::File::create(&journal).and_then(|mut f| f.write_all(list.as_bytes()).and_then(|()| f.sync_all())).map_err(|e| format!("{}: {e}", journal.display()))?;
    let mut relaunch = false;
    for (i, rel) in rels.iter().enumerate() {
        let (dest, part, old) = (dir.join(rel), part_of(dir, rel), old_of(dir, rel));
        // The launcher itself runs: Windows lets a running program be renamed, not replaced.
        let one = (|| -> std::io::Result<()> {
            if let Some(d) = dest.parent() {
                std::fs::create_dir_all(d)?;
            }
            if dest.exists() {
                if let Some(d) = old.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::rename(&dest, &old)?;
            }
            std::fs::rename(&part, &dest)
        })();
        if let Err(e) = one {
            // Everything switched so far goes back, this one first.
            let undone: Vec<String> = rels[..=i].iter().rev().filter_map(|r| unswitch(dir, r).err().map(|e| format!("{}: {e}", r.display()))).collect();
            return Err(if undone.is_empty() {
                let _ = std::fs::remove_file(&journal);
                format!("{} cannot be replaced ({e}): nothing was changed, the build is as it was. Close the game and the server if they run from this folder, then press Update again (nothing is fetched twice)", dest.display())
            } else {
                format!("{} cannot be replaced ({e}), and the build before could not be put back whole ({}): close the game and the server and start the launcher again, it finishes putting it back", dest.display(), undone.join("; "))
            });
        }
        relaunch |= self_exe.is_some_and(|s| same_file(s, &dest));
    }
    let _ = std::fs::remove_file(&journal);
    let _ = std::fs::remove_dir_all(staging.join("new"));
    Ok(relaunch)
}

/// A switch that never ended (its list is still there: the launcher or the computer went
/// off midway): the build before is put back. How many files were looked at; `None` when
/// there was nothing to do.
pub fn recover(dir: &Path) -> Result<Option<usize>, String> {
    let journal = dir.join(STAGING).join(JOURNAL);
    let Ok(list) = std::fs::read_to_string(&journal) else { return Ok(None) };
    let rels: Vec<PathBuf> = list.lines().filter_map(safe_path).collect();
    let failed: Vec<String> = rels.iter().rev().filter_map(|r| unswitch(dir, r).err().map(|e| format!("{}: {e}", r.display()))).collect();
    if !failed.is_empty() {
        return Err(format!("an update stopped midway and the build before could not be put back ({}): close the game and the server if they run from this folder and start the launcher again", failed.join("; ")));
    }
    std::fs::remove_file(&journal).map_err(|e| format!("{}: {e}", journal.display()))?;
    Ok(Some(rels.len()))
}

fn old_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            old_files(root, &path, out);
        } else if let (Ok(rel), Some(name)) = (path.strip_prefix(root), path.file_name().and_then(|n| n.to_str())) {
            if let Some(name) = name.strip_suffix(".old") {
                out.push(rel.with_file_name(name));
            }
        }
    }
}

/// Whether a build replaced by the last update is kept ([`roll_back`] has work).
pub fn can_roll_back(dir: &Path) -> bool {
    let root = dir.join(STAGING).join("old");
    let mut out = Vec::new();
    old_files(&root, &root, &mut out);
    !out.is_empty()
}

/// Put the files the last update replaced back in place (the replaced ones wait as
/// `.part`, so updating again fetches nothing). Files that update added stay. How many.
pub fn roll_back(dir: &Path) -> Result<usize, String> {
    recover(dir)?;
    let root = dir.join(STAGING).join("old");
    let mut rels = Vec::new();
    old_files(&root, &root, &mut rels);
    rels.retain(|r| !is_players_own(r));
    for (i, rel) in rels.iter().enumerate() {
        if let Err(e) = unswitch(dir, rel) {
            return Err(format!("{} could not be put back ({e}); {i} of {} files were: close the game and the server if they run from this folder and roll back again", rel.display(), rels.len()));
        }
    }
    Ok(rels.len())
}

/// The worker: check (and with `apply`, fetch) the server's build into `dir`.
pub fn run(dir: PathBuf, address: String, apply: bool, tx: Sender<Note>) {
    let r = (|| -> Result<Note, String> {
        if let Some(n) = recover(&dir)? {
            let _ = tx.send(Note::Line(format!("an update had stopped midway: the build before it is back ({n} files looked at)")));
        }
        let base = http_base(&address)?;
        let _ = tx.send(Note::Line(format!("asking {base} for its build…")));
        let (id, entries) = fetch_manifest(&base)?;
        let entries = signed(&base, &address, &id, entries, crate::trust::OWNER_KEYS, &tx)?;
        let _ = tx.send(Note::Line(format!("the server's build: {id} ({} files); comparing with this folder…", entries.len())));
        if let Some(notes) = fetch_notes(&base, &dir, &entries) {
            let _ = tx.send(Note::Notes(notes));
        }
        let need = needed(&dir, &entries, &tx)?;
        let total: u64 = need.iter().map(|(e, _)| e.size).sum();
        if !apply {
            return Ok(Note::Checked { id, files: need.len(), bytes: total });
        }
        if need.is_empty() {
            return Ok(Note::Done { id, fetched: 0, relaunch: false });
        }
        // Every file first, beside the build; the build changes only once all are here.
        let mut done = 0;
        let mut rels = Vec::new();
        for (e, _) in &need {
            let rel = safe_path(&e.path).ok_or_else(|| format!("the server lists a path outside the folder or one of yours: {}", e.path))?;
            let _ = tx.send(Note::Line(format!("fetching {} ({})", e.path, megabytes(e.size))));
            fetch_file(&base, e, &part_of(&dir, &rel), done, total, &tx)?;
            done += e.size;
            rels.push(rel);
        }
        let _ = tx.send(Note::Line(format!("all {} files are here and checked: switching to build {id}", rels.len())));
        let relaunch = switch_in(&dir, &rels, std::env::current_exe().ok().as_deref())?;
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

    /// A server that takes the connection and never answers is an error, not an endless wait.
    #[test]
    fn a_silent_server_is_not_waited_for_forever() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = fetch_manifest(&format!("http://{}", l.local_addr().unwrap())).unwrap_err();
        assert!(e.contains("does not answer"), "{e}");
    }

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
        assert!(safe_path("nvf-editor.toml").is_none() && safe_path("quests-editor/quests/a.toml").is_none() && safe_path("nvf-editor.exe").is_some());
        assert!(safe_path("launcher-update/new/x.exe.part").is_none() && safe_path("launcher-update").is_none());
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nvfo-launcher-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn text(path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    /// A build of two files and an update of both plus a new one, staged.
    fn staged(name: &str) -> (PathBuf, Vec<PathBuf>) {
        let dir = temp(name);
        let rels: Vec<PathBuf> = ["game.exe", "lang/en.toml", "new/added.txt"].iter().map(PathBuf::from).collect();
        put(&dir.join("game.exe"), "exe 1");
        put(&dir.join("lang/en.toml"), "en 1");
        for (r, t) in rels.iter().zip(["exe 2", "en 2", "added 2"]) {
            put(&part_of(&dir, r), t);
        }
        (dir, rels)
    }

    /// The staged files take the build's places together, the build before is kept, and
    /// rolling back swaps it in again (the update waits staged, nothing to fetch).
    #[test]
    fn an_update_is_switched_in_whole_and_rolled_back() {
        let (dir, rels) = staged("switch");
        assert!(!can_roll_back(&dir));
        assert_eq!(switch_in(&dir, &rels, None), Ok(false));
        assert_eq!((text(&dir.join("game.exe")), text(&dir.join("lang/en.toml")), text(&dir.join("new/added.txt"))), (Some("exe 2".into()), Some("en 2".into()), Some("added 2".into())));
        assert_eq!(text(&old_of(&dir, &rels[1])), Some("en 1".into()));
        assert!(!dir.join(STAGING).join(JOURNAL).exists() && !dir.join(STAGING).join("new").exists());
        assert_eq!(recover(&dir), Ok(None));
        assert!(can_roll_back(&dir));
        assert_eq!(roll_back(&dir), Ok(2));
        assert_eq!((text(&dir.join("game.exe")), text(&dir.join("lang/en.toml"))), (Some("exe 1".into()), Some("en 1".into())));
        assert_eq!(text(&part_of(&dir, &rels[0])), Some("exe 2".into()), "the update waits staged");
        assert!(!can_roll_back(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A switch that fails midway leaves the build before whole, and the files staged.
    #[test]
    fn a_switch_that_fails_changes_nothing() {
        let (dir, rels) = staged("fail");
        // The second file's new copy is gone: its switch fails after its old one moved.
        std::fs::remove_file(part_of(&dir, &rels[1])).unwrap();
        let why = switch_in(&dir, &rels, None).unwrap_err();
        assert!(why.contains("nothing was changed"), "{why}");
        assert_eq!((text(&dir.join("game.exe")), text(&dir.join("lang/en.toml")), text(&dir.join("new/added.txt"))), (Some("exe 1".into()), Some("en 1".into()), None));
        assert_eq!(text(&part_of(&dir, &rels[0])), Some("exe 2".into()));
        assert!(!dir.join(STAGING).join(JOURNAL).exists() && !can_roll_back(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A launcher that finds a switch's list (it stopped after the first file) puts the
    /// build before back.
    #[test]
    fn a_switch_cut_short_is_undone_at_the_next_start() {
        let (dir, rels) = staged("cut");
        put(&dir.join(STAGING).join(JOURNAL), "game.exe\nlang/en.toml\nnew/added.txt\n../outside\n");
        std::fs::create_dir_all(old_of(&dir, &rels[0]).parent().unwrap()).unwrap();
        std::fs::rename(dir.join("game.exe"), old_of(&dir, &rels[0])).unwrap();
        std::fs::rename(part_of(&dir, &rels[0]), dir.join("game.exe")).unwrap();
        // And the second's old copy moved, its new one not yet in place.
        std::fs::create_dir_all(old_of(&dir, &rels[1]).parent().unwrap()).unwrap();
        std::fs::rename(dir.join("lang/en.toml"), old_of(&dir, &rels[1])).unwrap();
        assert_eq!(recover(&dir), Ok(Some(3)));
        assert_eq!((text(&dir.join("game.exe")), text(&dir.join("lang/en.toml")), text(&dir.join("new/added.txt"))), (Some("exe 1".into()), Some("en 1".into()), None));
        assert_eq!(text(&part_of(&dir, &rels[0])), Some("exe 2".into()));
        assert_eq!(recover(&dir), Ok(None));
        assert_eq!(switch_in(&dir, &rels, None), Ok(false), "and the update goes through after");
        assert_eq!(text(&dir.join("game.exe")), Some("exe 2".into()));
        let _ = std::fs::remove_dir_all(&dir);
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
