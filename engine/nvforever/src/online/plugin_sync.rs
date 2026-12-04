//! A server's plugins, checked and fetched before the log-in (private fork,
//! docs/design/online-server.md §26.14; owner decisions 2026-12-04: a game with other
//! plugins does not play, and the server's plugins are fetched from the server itself).
//!
//! - **The server** sends each player its [`Manifest`] (`online::plugins`: every plugin's
//!   name, size and SHA-256, in load order, and the largest it hands out) as soon as the
//!   player's ordered stream starts (`repl::Account::ManifestPart`, zlib parts). It
//!   answers a [`Account::FileAsk`] with a window ([`WINDOW`]) of that plugin, in
//!   [`Account::FileChunk`]s, only before the player's log-in, only for a plugin it hands
//!   out (never one of the game's own masters, `plugins::shared`), read from the file it
//!   loaded; a player that asks for far more than there is to fetch is sent away.
//! - **The client**, on a thread, hashes its own plugins and plans (`plugins::plan`):
//!   - the same: it logs in (`accounts`);
//!   - a master missing or other bytes, or a plugin the server does not hand out: it does
//!     not play there, and the main menu says why (`leave`, [`Coop::ended_why`]);
//!   - otherwise it fetches what it lacks into `<home>/server-plugins/<address>/`
//!     (`plugins::server_dir`; never the game's folder: `fnv_install::guard_write`), each
//!     file to `<name>.part` first, its SHA-256 checked, then renamed; the syncing screen
//!     says how far ([`nvf_play::coop_downed::SyncingDetail`]);
//!   - then it starts again with exactly the server's list (`--plugins`, the folder as
//!     `--plugin-dir`, opened before the mods folder and the game's Data), joined to the
//!     same server: through a load's handoff with a window (`handoff::join_with`), at once
//!     without one. Its own other plugins are not loaded there. A run started so whose
//!     list still differs does not start again (`plugins::plan`'s `restarted`).
//!
//! Log: `plugins: ...`.

use super::plugins::{self, Entry, Manifest, Plan};
use super::Coop;
use bevy::prelude::*;
use nvf_coop::repl::{self, Account};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What one [`Account::FileAsk`] gets (bytes); a client keeps two asked ahead.
pub const WINDOW: u64 = 256 << 10;
/// A fetch with no byte for this long is given up.
const STALL: Duration = Duration::from_secs(30);

/// One plugin being fetched.
struct Download {
    file: usize,
    entry: Entry,
    part: PathBuf,
    dest: PathBuf,
    out: std::io::BufWriter<std::fs::File>,
    hash: fnv_util::sha256::Stream,
    got: u64,
    asked: u64,
    heard: Instant,
}

/// The client's way through (module notes).
#[derive(Default)]
enum Client {
    /// The server's manifest not yet heard.
    #[default]
    Waiting,
    /// Its plan being made on a thread.
    Checking { manifest: Manifest, plan: Mutex<Receiver<Plan>> },
    /// Fetching: the plugins left, the one under way, the bytes of all of them and done.
    Fetching { manifest: Manifest, left: Vec<usize>, now: Option<Box<Download>>, total: u64, done: u64 },
    /// Started again, or about to.
    Restarting,
    /// Its plugins are the server's: it logs in.
    Ready,
    /// It does not play there (why, told).
    Refused,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct PluginSync {
    /// The server: its manifest once its plugins are hashed, the players sent it, the
    /// bytes each fetched, the serial of the parts.
    manifest: Option<Manifest>,
    sent: BTreeSet<u8>,
    served: BTreeMap<u8, u64>,
    serial: u32,
    /// The client.
    parts: nvf_coop::parts::Reassembly,
    client: Client,
}

impl PluginSync {
    /// The client: its plugins are the server's.
    pub(super) fn ready(&self) -> bool {
        matches!(self.client, Client::Ready)
    }

    /// The client: checking, fetching or starting again (the syncing screen holds).
    pub(super) fn busy(&self) -> bool {
        matches!(self.client, Client::Checking { .. } | Client::Fetching { .. } | Client::Restarting)
    }

    /// The client was welcomed (again: a server that started again may load other
    /// plugins): its manifest is waited for anew.
    pub(super) fn welcomed(&mut self) {
        if !matches!(self.client, Client::Restarting | Client::Refused) {
            self.client = Client::Waiting;
            self.parts = Default::default();
        }
    }

    /// The server: player `id`'s stream started anew; it is sent the manifest again.
    pub(super) fn stream_reset(&mut self, id: u8) {
        self.sent.remove(&id);
    }
}

/// The server, each frame (module notes).
pub fn plugin_sync_server(mut coop: ResMut<Coop>) {
    let coop = &mut *coop;
    let Some(link) = coop.link.as_ref() else { return };
    let st = &mut coop.plugin_sync;
    if st.manifest.is_none() {
        let Some(local) = plugins::local() else { return };
        let m = Manifest { plugins: local.to_vec(), share_max: plugins::share_max() };
        let shared: Vec<&str> = m.plugins.iter().filter(|e| plugins::shared(&m, e)).map(|e| e.name.as_str()).collect();
        info!(
            "plugins: the server's {} plugins go to each player before its log-in; handed out ({} at most): {}",
            m.plugins.len(),
            plugins::megabytes(m.share_max),
            if shared.is_empty() { "none".to_string() } else { shared.join(", ") }
        );
        st.manifest = Some(m);
    }
    let Some(m) = st.manifest.as_ref() else { return };
    st.sent.retain(|id| coop.peers.contains_key(id));
    st.served.retain(|id, _| coop.peers.contains_key(id));
    // The manifest to each player once (again after its stream started anew).
    let new: Vec<u8> = coop.peers.keys().copied().filter(|id| !st.sent.contains(id)).collect();
    if !new.is_empty() {
        let parts = nvf_coop::parts::pack(&plugins::to_bytes(m));
        let total = parts.len() as u16;
        for id in new {
            st.serial = st.serial.wrapping_add(1);
            for (i, bytes) in parts.iter().enumerate() {
                link.send_reliable(Some(id), repl::pack_account(&Account::ManifestPart { serial: st.serial, index: i as u16, total, bytes: bytes.clone() }));
            }
            st.sent.insert(id);
        }
    }
    // Asks for plugins.
    let mut asks = Vec::new();
    coop.repl.account_in.retain(|(id, a)| match a {
        Account::FileAsk { file, offset } => {
            asks.push((*id, *file as usize, *offset));
            false
        }
        _ => true,
    });
    let budget = 2 * m.plugins.iter().filter(|e| plugins::shared(m, e)).map(|e| e.size).sum::<u64>() + 2 * WINDOW;
    let now = Instant::now();
    for (id, file, offset) in asks {
        if coop.accounts.account_of(id).is_some() {
            continue;
        }
        let Some(e) = m.plugins.get(file).filter(|e| plugins::shared(m, e) && offset < e.size) else {
            warn!("plugins: player {id} asked for plugin {file} at {offset}, which the server does not hand out");
            continue;
        };
        let n = WINDOW.min(e.size - offset);
        let served = st.served.entry(id).or_default();
        *served += n;
        if *served > budget {
            warn!("plugins: player {id} asked for {} of plugins, more than there is to fetch: sent away", plugins::megabytes(*served));
            link.kick(id);
            continue;
        }
        coop.accounts.busy(id, now);
        let read = plugins::path_of(file).ok_or_else(|| "no file".to_string()).and_then(|p| read_window(p, offset, n).map_err(|e| format!("{}: {e}", p.display())));
        match read {
            Ok(bytes) => {
                if offset == 0 {
                    info!("plugins: player {id} fetches {} ({})", e.name, plugins::megabytes(e.size));
                }
                for (k, chunk) in bytes.chunks(repl::FILE_CHUNK).enumerate() {
                    let at = offset + (k * repl::FILE_CHUNK) as u64;
                    link.send_reliable(Some(id), repl::pack_account(&Account::FileChunk { file: file as u16, offset: at, bytes: chunk.to_vec() }));
                }
            }
            Err(why) => warn!("plugins: {} cannot be read for player {id}: {why}", e.name),
        }
    }
}

/// `n` bytes of the file at `path` from `offset`.
fn read_window(path: &Path, offset: u64, n: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; n as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

/// The client's plan, on a thread: its own plugins hashed (waited for), the server's
/// folder looked in.
fn check(manifest: Manifest, dir: PathBuf, restarted: bool) -> Plan {
    let started = Instant::now();
    let ours = loop {
        if let Some(l) = plugins::local() {
            break l.to_vec();
        }
        if started.elapsed() > Duration::from_secs(120) {
            return Plan::Refuse("this game's plugins could not be read".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let cached = |e: &Entry| {
        let p = dir.join(&e.name);
        plugins::valid_name(&e.name) && std::fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() == e.size) && plugins::hash_file(&p).is_ok_and(|(_, h)| h == e.sha256)
    };
    plugins::plan(&manifest, &ours, cached, restarted)
}

/// The home folder this server's plugins go in.
fn folder(coop: &Coop) -> Option<PathBuf> {
    Some(plugins::server_dir(&fnv_install::EngineHome::default_root()?, coop.join_code.as_deref()?))
}

/// Start fetching plugin `file` of `m` into `dir`.
fn begin(m: &Manifest, file: usize, dir: &Path) -> Result<Download, String> {
    let entry = m.plugins.get(file).cloned().ok_or("no such plugin")?;
    if !plugins::valid_name(&entry.name) {
        return Err(format!("{:?} is not a plugin's file name", entry.name));
    }
    fnv_install::guard_write(dir, None).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = dir.join(&entry.name);
    let part = dir.join(format!("{}.part", entry.name));
    fnv_install::guard_write(&part, None).map_err(|e| e.to_string())?;
    let out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    Ok(Download { file, entry, part, dest, out: std::io::BufWriter::new(out), hash: Default::default(), got: 0, asked: 0, heard: Instant::now() })
}

/// The windows to ask for now (their offsets) of a file of `size` bytes, `got` in and
/// asked up to `asked`: two windows ahead of what is in, never past its end.
fn next_asks(got: u64, asked: u64, size: u64) -> Vec<u64> {
    let mut out = Vec::new();
    let mut at = asked;
    while at < size && got + WINDOW >= at {
        out.push(at);
        at += WINDOW;
    }
    out
}

/// Ask for what of `d` is not yet asked for ([`next_asks`]).
fn ask_ahead(link: &nvf_coop::net::Link, d: &mut Download) {
    for offset in next_asks(d.got, d.asked, d.entry.size) {
        link.send_reliable(None, repl::pack_account(&Account::FileAsk { file: d.file as u16, offset }));
        d.asked = offset + WINDOW;
    }
}

/// This game does not play on its server: why, logged and kept for the main menu.
fn refused(why: String, st: &mut PluginSync, ended: &mut Option<String>) {
    warn!("plugins: this game does not play on this server: {why}");
    *ended = Some(format!("This server's plugins are not this game's: {why}"));
    st.client = Client::Refused;
}

/// A chunk taken into `d`; `Ok(true)` once the whole file is in, checked and in place.
fn take(d: &mut Download, offset: u64, bytes: &[u8]) -> Result<bool, String> {
    if offset != d.got || d.got + bytes.len() as u64 > d.entry.size || bytes.is_empty() {
        return Err(format!("a piece of {} came out of order", d.entry.name));
    }
    d.out.write_all(bytes).map_err(|e| format!("{}: {e}", d.part.display()))?;
    d.hash.update(bytes);
    d.got += bytes.len() as u64;
    d.heard = Instant::now();
    if d.got < d.entry.size {
        return Ok(false);
    }
    d.out.flush().map_err(|e| format!("{}: {e}", d.part.display()))?;
    let sha = fnv_util::sha256::to_hex(&std::mem::take(&mut d.hash).finish());
    if sha != d.entry.sha256 {
        let _ = std::fs::remove_file(&d.part);
        return Err(format!("{} came damaged (its SHA-256 is not the server's)", d.entry.name));
    }
    Ok(true)
}

/// Put a fetched file in its place (the writer closed first).
fn finish(d: Download) -> Result<(), String> {
    let Download { out, part, dest, .. } = d;
    drop(out);
    fnv_install::guard_write(&dest, None).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &dest).map_err(|e| format!("{} to {}: {e}", part.display(), dest.display()))
}

/// The syncing screen's line while fetching.
fn progress(m: &Manifest, d: Option<&Download>, total: u64, done: u64) -> String {
    let name = d.and_then(|d| m.plugins.get(d.file)).map_or("", |e| e.name.as_str());
    let got = done + d.map_or(0, |d| d.got);
    format!("Getting the server's plugins: {name} ({} of {})", plugins::megabytes(got), plugins::megabytes(total))
}

/// Start this game again with the server's plugins, joined to it (module notes).
fn restart(m: &Manifest, dir: &Path, at: &str, joins: &mut MessageWriter<nvf_play::lobby::JoinRun>, exit: &mut MessageWriter<AppExit>) {
    let mut extra = vec!["--plugins".to_string()];
    extra.extend(m.plugins.iter().filter(|e| !plugins::is_language(&e.name)).map(|e| e.name.clone()));
    // This game's own language plugins after the server's list (`plugins` module notes).
    let (own, left_out) = plugins::own_text(plugins::local().unwrap_or_default());
    if !left_out.is_empty() {
        warn!("plugins: {} left out: changes more than text", left_out.join(", "));
    }
    extra.extend(own);
    extra.extend(["--plugin-dir".to_string(), dir.display().to_string()]);
    let env: Vec<(String, String)> = super::accounts::client_password().map(|p| ("NVF_ACCOUNT_PASSWORD".to_string(), p)).into_iter().collect();
    info!("plugins: starting again with the server's {} plugins (from {} and the game's)", m.plugins.len(), dir.display());
    if !nvf_play::loading::HEADLESS.load(std::sync::atomic::Ordering::Relaxed) {
        crate::handoff::join_with(extra, env);
        joins.write(nvf_play::lobby::JoinRun(at.to_string()));
        return;
    }
    // No window to hand over: the new run starts and this one ends.
    let mut args = plugins::without_plugin_args(&crate::restart_args(&crate::command_line()));
    args.extend(["--join".to_string(), at.to_string(), "--cell".to_string(), crate::handoff::JOIN_CELL.to_string()]);
    args.extend(extra);
    let started = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
        info!("plugins: the new run's command line: {} {}", exe.display(), args.join(" "));
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(&args).envs(env);
        cmd.spawn().map_err(|e| format!("could not start {}: {e}", exe.display()))
    });
    match started {
        Ok(child) => {
            info!("plugins: the new run is process {}; this one ends", child.id());
            exit.write(AppExit::Success);
        }
        Err(e) => error!("plugins: {e}"),
    }
}

/// The client, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn plugin_sync_client(
    mut coop: ResMut<Coop>,
    mut detail: ResMut<nvf_play::coop_downed::SyncingDetail>,
    mut joins: MessageWriter<nvf_play::lobby::JoinRun>,
    mut exit: MessageWriter<AppExit>,
) {
    let coop = &mut *coop;
    if coop.link.is_none() || !coop.is_guest() {
        if detail.0.is_some() {
            detail.0 = None;
        }
        return;
    }
    let mut manifests = Vec::new();
    let mut chunks = Vec::new();
    let st = &mut coop.plugin_sync;
    coop.repl.account_in.retain(|(id, a)| match a {
        Account::ManifestPart { serial, index, total, bytes } => {
            manifests.extend(st.parts.take(*id, *serial, *index, *total, bytes.clone()));
            false
        }
        Account::FileChunk { file, offset, bytes } => {
            chunks.push((*file as usize, *offset, bytes.clone()));
            false
        }
        _ => true,
    });
    let dir = folder(coop);
    let at = coop.join_code.clone();
    let st = &mut coop.plugin_sync;
    let Some(link) = coop.link.as_ref() else { return };
    let refuse = refused;
    if let Some(whole) = manifests.pop() {
        if !matches!(st.client, Client::Waiting) {
            info!("plugins: the server's plugins heard again: checked again");
        }
        match (plugins::manifest_from_bytes(&whole), dir.clone()) {
            (Some(m), Some(dir)) => {
                info!("plugins: the server loads {} plugins: checking this game's", m.plugins.len());
                let (tx, rx) = std::sync::mpsc::channel();
                let restarted = plugins::restarted();
                let for_thread = (m.clone(), dir);
                let _ = std::thread::Builder::new().name("plugin-check".into()).spawn(move || {
                    let _ = tx.send(check(for_thread.0, for_thread.1, restarted));
                });
                st.client = Client::Checking { manifest: m, plan: Mutex::new(rx) };
            }
            (None, _) => refuse("the server's list of plugins does not read: update the game".into(), st, &mut coop.ended_why),
            (_, None) => refuse("NVForever's home folder is not known".into(), st, &mut coop.ended_why),
        }
    }
    match std::mem::take(&mut st.client) {
        Client::Checking { manifest, plan } => {
            let got = match plan.lock() {
                Ok(r) => r.try_recv(),
                Err(_) => Err(TryRecvError::Disconnected),
            };
            st.client = match got {
                Err(TryRecvError::Empty) => Client::Checking { manifest, plan },
                Err(TryRecvError::Disconnected) => {
                    refuse("this game's plugins could not be checked".into(), st, &mut coop.ended_why);
                    Client::Refused
                }
                Ok(Plan::Same) => {
                    info!("plugins: this game loads the server's {} plugins, the same bytes: logging in", manifest.plugins.len());
                    // Its next start for this server loads them at once (§26.16).
                    if let (Some(dir), Some(l)) = (dir.as_deref(), plugins::local()) {
                        let names: Vec<String> = l.iter().map(|e| e.name.clone()).collect();
                        match plugins::remember(dir, &names) {
                            Ok(()) => info!("plugins: noted in {} for the next start", dir.join(plugins::REMEMBERED).display()),
                            Err(e) => warn!("plugins: the list could not be noted: {e}"),
                        }
                    }
                    Client::Ready
                }
                Ok(Plan::Refuse(why)) => {
                    refuse(why, st, &mut coop.ended_why);
                    Client::Refused
                }
                Ok(Plan::Restart) => match (dir.as_deref(), at.as_deref()) {
                    (Some(dir), Some(at)) => {
                        restart(&manifest, dir, at, &mut joins, &mut exit);
                        Client::Restarting
                    }
                    _ => Client::Refused,
                },
                Ok(Plan::Fetch(left)) => {
                    let total = left.iter().filter_map(|&i| manifest.plugins.get(i)).map(|e| e.size).sum();
                    let names: Vec<&str> = left.iter().filter_map(|&i| manifest.plugins.get(i)).map(|e| e.name.as_str()).collect();
                    info!("plugins: fetching {} from the server ({})", names.join(", "), plugins::megabytes(total));
                    Client::Fetching { manifest, left: left.into_iter().rev().collect(), now: None, total, done: 0 }
                }
            };
        }
        Client::Fetching { manifest, mut left, mut now, total, mut done } => {
            let mut failed = None;
            for (file, offset, bytes) in chunks {
                let Some(d) = now.as_mut().filter(|d| d.file == file) else { continue };
                match take(d, offset, &bytes) {
                    Ok(false) => {}
                    Ok(true) => {
                        let d = now.take().expect("under way");
                        let (name, size) = (d.entry.name.clone(), d.entry.size);
                        match finish(*d) {
                            Ok(()) => {
                                info!("plugins: {name} fetched ({}), its SHA-256 the server's", plugins::megabytes(size));
                                done += size;
                            }
                            Err(why) => failed = Some(why),
                        }
                    }
                    Err(why) => failed = Some(why),
                }
                if failed.is_some() {
                    break;
                }
            }
            if failed.is_none() && now.as_ref().is_some_and(|d| d.heard.elapsed() > STALL) {
                failed = now.as_ref().map(|d| format!("the server stopped sending {}", d.entry.name));
            }
            if failed.is_none() && now.is_none() {
                if let Some(file) = left.pop() {
                    match dir.as_deref().map(|dir| begin(&manifest, file, dir)) {
                        Some(Ok(d)) => now = Some(Box::new(d)),
                        Some(Err(why)) => failed = Some(why),
                        None => failed = Some("NVForever's home folder is not known".into()),
                    }
                }
            }
            if let Some(d) = now.as_mut() {
                ask_ahead(link, d);
            }
            if let Some(why) = failed {
                if let Some(d) = now.take() {
                    let part = d.part.clone();
                    drop(d);
                    let _ = std::fs::remove_file(part);
                }
                refuse(why, st, &mut coop.ended_why);
            } else if now.is_none() && left.is_empty() {
                detail.0 = Some("Starting again with the server's plugins".into());
                match (dir.as_deref(), at.as_deref()) {
                    (Some(dir), Some(at)) => {
                        restart(&manifest, dir, at, &mut joins, &mut exit);
                        st.client = Client::Restarting;
                    }
                    _ => st.client = Client::Refused,
                }
            } else {
                let line = progress(&manifest, now.as_deref(), total, done);
                if detail.0.as_deref() != Some(line.as_str()) {
                    detail.0 = Some(line);
                }
                st.client = Client::Fetching { manifest, left, now, total, done };
            }
        }
        other => st.client = other,
    }
    // The game is sent back to the main menu with the reason (`leave`).
    if matches!(st.client, Client::Refused) && coop.ended_why.is_some() && !coop.ended {
        coop.ended = true;
    }
    if !st.busy() && detail.0.is_some() {
        detail.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fetched_file_is_checked_and_put_in_place_and_a_damaged_one_never() {
        let dir = std::env::temp_dir().join(format!("nvf-plugin-fetch-{}", std::process::id()));
        let bytes: Vec<u8> = (0..(WINDOW as u32 * 2 + 300)).map(|i| (i % 251) as u8).collect();
        let good = Entry { name: "Mod.esp".into(), size: bytes.len() as u64, sha256: fnv_util::sha256::hex(&bytes), ..Default::default() };
        let m = Manifest { plugins: vec![good.clone(), Entry { sha256: "00".into(), name: "Bad.esp".into(), ..good.clone() }, Entry { name: "../x.esp".into(), ..good }], share_max: 1 << 30 };
        let mut d = begin(&m, 0, &dir).unwrap();
        for (k, c) in bytes.chunks(repl::FILE_CHUNK).enumerate() {
            let last = take(&mut d, (k * repl::FILE_CHUNK) as u64, c).unwrap();
            assert_eq!(last, (k + 1) * repl::FILE_CHUNK >= bytes.len());
        }
        finish(d).unwrap();
        assert_eq!(std::fs::read(dir.join("Mod.esp")).unwrap(), bytes);
        assert!(!dir.join("Mod.esp.part").exists());
        // Out of order, and damaged.
        let mut d = begin(&m, 1, &dir).unwrap();
        assert!(take(&mut d, 5, &bytes[..5]).is_err());
        assert!(take(&mut d, 0, &[]).is_err());
        for (k, c) in bytes.chunks(repl::FILE_CHUNK).enumerate() {
            let r = take(&mut d, (k * repl::FILE_CHUNK) as u64, c);
            if (k + 1) * repl::FILE_CHUNK >= bytes.len() {
                assert!(r.unwrap_err().contains("came damaged"));
            }
        }
        drop(d);
        assert!(!dir.join("Bad.esp").exists() && !dir.join("Bad.esp.part").exists());
        assert!(begin(&m, 2, &dir).is_err(), "no file out of the folder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_windows_are_asked_ahead_and_no_more() {
        let size = WINDOW * 5 + 7;
        assert_eq!(next_asks(0, 0, size), [0, WINDOW]);
        assert_eq!(next_asks(10, 2 * WINDOW, size), Vec::<u64>::new(), "the first window not yet in");
        assert_eq!(next_asks(WINDOW, 2 * WINDOW, size), [2 * WINDOW]);
        assert_eq!(next_asks(4 * WINDOW + 3, 5 * WINDOW, size), [5 * WINDOW], "the last, short window");
        assert_eq!(next_asks(size, 6 * WINDOW, size), Vec::<u64>::new());
        assert_eq!(next_asks(0, 0, 10), [0], "a small file in one window");
    }

    #[test]
    fn the_manifest_goes_in_parts_and_comes_back_whole() {
        let m = Manifest { plugins: (0..200).map(|i| Entry { name: format!("Plugin number {i}.esp"), size: i * 1000, sha256: fnv_util::sha256::hex(&i.to_le_bytes()), ..Default::default() }).collect(), share_max: 5 };
        let parts = nvf_coop::parts::pack(&plugins::to_bytes(&m));
        assert!(parts.len() > 1, "a long one goes in more than one part");
        let mut r = nvf_coop::parts::Reassembly::default();
        let total = parts.len() as u16;
        let mut whole = None;
        for (i, p) in parts.into_iter().enumerate() {
            let item = repl::pack_account(&Account::ManifestPart { serial: 1, index: i as u16, total, bytes: p });
            assert!(item.len() <= nvf_coop::rel::ITEM_MAX);
            let Some(Account::ManifestPart { serial, index, total, bytes }) = repl::unpack_account(&item) else { panic!() };
            whole = r.take(0, serial, index, total, bytes).or(whole);
        }
        assert_eq!(whole.as_deref().and_then(plugins::manifest_from_bytes), Some(m));
    }
}
