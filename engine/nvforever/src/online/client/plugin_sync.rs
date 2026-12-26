//! The player's game's side of [`crate::online::plugin_sync`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::plugin_sync::*;
use crate::online::client::plugins::{self, Asset, Entry, Manifest, Plan};
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Account};
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A fetch with no byte for this long is given up.
pub(super) const STALL: Duration = Duration::from_secs(30);

/// The client's plan, on a thread: its own plugins hashed (waited for), the server's
/// folder looked in.
pub(super) fn check(manifest: Manifest, dir: PathBuf, blobs: PathBuf, restarted: bool) -> Plan {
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
    // The game's own archives, by fingerprint (§26.24): a restart does not mend them.
    if !manifest.archives.is_empty() {
        if let Some(why) = super::resources::differs(&manifest.archives, super::resources::local()) {
            return Plan::Refuse(why);
        }
    }
    // The server's folder this run mounted, each file checked again (§26.24): one changed
    // since it was fetched is thrown away with its kept copy, and fetched again.
    if plugins::plugin_dir() == Some(dir.as_path()) {
        for (sha, rel) in plugins::view_at_start() {
            let file = dir.join(rel);
            if plugins::hash_file(&file).is_ok_and(|(_, h)| h == *sha) {
                continue;
            }
            warn!("plugins: {} is not what the server handed out (changed since): thrown away, fetched again", file.display());
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_file(blobs.join(sha));
        }
    }
    // A file fetched once is kept under its hash, checked as it was written.
    let have = |sha: &str, size: u64| plugins::is_hash(sha) && std::fs::metadata(blobs.join(sha)).is_ok_and(|m| m.is_file() && m.len() == size);
    let wanted = plugins::view_wanted(&manifest, have);
    let at_start = plugins::view_at_start();
    let view_current = (wanted.is_empty() && at_start.is_empty()) || (plugins::plugin_dir() == Some(dir.as_path()) && at_start == wanted.as_slice());
    plugins::plan_with(&manifest, &ours, |e: &Entry| have(&e.sha256, e.size), |a: &Asset| have(&a.sha256, a.size), view_current, restarted)
}

/// The home's files fetched from servers, by hash.
pub(super) fn blobs() -> Option<PathBuf> {
    Some(plugins::blob_dir(&fnv_install::EngineHome::default_root()?))
}

/// Fetch items `left` of `m` from `base` over HTTP, one after the other (a thread's).
pub(super) fn http_fetch(base: &str, m: &Manifest, left: &[usize], blobs: &Path, progress: &HttpProgress) -> HttpEnd {
    for (k, &i) in left.iter().enumerate() {
        let Some((name, size, sha)) = plugins::item(m, i) else { return HttpEnd::Failed("no such file".into()) };
        if !plugins::is_hash(&sha) {
            return HttpEnd::Failed(format!("{name}: its hash does not read"));
        }
        if let Ok(mut n) = progress.name.lock() {
            *n = name.clone();
        }
        progress.now.store(0, Ordering::Relaxed);
        match super::content_http::fetch(base, &sha, size, &blobs.join(&sha), &progress.now) {
            Ok(()) => {
                info!("plugins: {name} fetched over HTTP ({}), its SHA-256 the server's", plugins::megabytes(size));
                progress.done.fetch_add(size, Ordering::Relaxed);
                progress.now.store(0, Ordering::Relaxed);
            }
            Err(why) if k == 0 && why.starts_with(super::content_http::NO_ANSWER) => {
                warn!("plugins: {why}; over the game's link instead");
                return HttpEnd::Fallback(left.to_vec());
            }
            Err(why) if why.contains(" 404 ") => return HttpEnd::Failed(format!("the server does not hand out {name} (a file of the game's own, or gone from its folder)")),
            Err(why) => return HttpEnd::Failed(format!("{name}: {why}")),
        }
    }
    HttpEnd::Done
}

/// The home folder this server's plugins go in.
pub(super) fn folder(online_state: &OnlineState) -> Option<PathBuf> {
    Some(plugins::server_dir(&fnv_install::EngineHome::default_root()?, online_state.join_code.as_deref()?))
}

/// Start fetching item `file` of `m` (`plugins::item`) into the home's files `dir`, under
/// its hash.
pub(super) fn begin(m: &Manifest, file: usize, dir: &Path) -> Result<Download, String> {
    let (name, size, sha256) = plugins::item(m, file).ok_or("no such file")?;
    let plain = if file < m.plugins.len() { plugins::valid_name(&name) } else { super::packages::plain_path(&name) };
    if !plain {
        return Err(format!("{name:?} is not a plain file name"));
    }
    if !plugins::is_hash(&sha256) {
        return Err(format!("{name}: its hash does not read"));
    }
    let entry = Entry { name, size, sha256, ..Default::default() };
    fnv_install::guard_write(dir, None).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = dir.join(&entry.sha256);
    let part = dir.join(format!("{}.part", entry.sha256));
    fnv_install::guard_write(&part, None).map_err(|e| e.to_string())?;
    let out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    Ok(Download { file, entry, part, dest, out: std::io::BufWriter::new(out), hash: Default::default(), got: 0, asked: 0, heard: Instant::now() })
}

/// The windows to ask for now (their offsets) of a file of `size` bytes, `got` in and
/// asked up to `asked`: two windows ahead of what is in, never past its end.
pub(super) fn next_asks(got: u64, asked: u64, size: u64) -> Vec<u64> {
    let mut out = Vec::new();
    let mut at = asked;
    while at < size && got + WINDOW >= at {
        out.push(at);
        at += WINDOW;
    }
    out
}

/// Ask for what of `d` is not yet asked for ([`next_asks`]).
pub(super) fn ask_ahead(link: &nvf_net::net::Link, d: &mut Download) {
    for offset in next_asks(d.got, d.asked, d.entry.size) {
        link.send_reliable(None, repl::pack_account(&Account::FileAsk { file: d.file as u16, offset }));
        d.asked = offset + WINDOW;
    }
}

/// This game does not play on its server: why, logged and kept for the main menu.
pub(super) fn refused(why: String, st: &mut PluginSync, ended: &mut Option<String>) {
    warn!("plugins: this game does not play on this server: {why}");
    *ended = Some(format!("This server's plugins are not this game's: {why}"));
    st.client = Client::Refused;
}

/// Start this game again with the server's plugins and files, joined to it (module notes):
/// its folder made to hold them first.
pub(super) fn restart(m: &Manifest, dir: &Path, at: &str, joins: &mut MessageWriter<nvf_play::lobby::JoinRun>, exit: &mut MessageWriter<AppExit>) -> Result<(), String> {
    let blobs = blobs().ok_or("NVForever's home folder is not known")?;
    let have = |sha: &str, size: u64| std::fs::metadata(blobs.join(sha)).is_ok_and(|m| m.is_file() && m.len() == size);
    let wanted = plugins::view_wanted(m, have);
    plugins::build_view(dir, &blobs, &wanted)?;
    info!("plugins: {} holds the server's {} files to load", dir.display(), wanted.len());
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
        return Ok(());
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
    let child = started?;
    info!("plugins: the new run is process {}; this one ends", child.id());
    exit.write(AppExit::Success);
    Ok(())
}

/// The client, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn plugin_sync_client(
    mut online_state: ResMut<OnlineState>,
    mut detail: ResMut<nvf_play::online::downed::SyncingDetail>,
    mut joins: MessageWriter<nvf_play::lobby::JoinRun>,
    mut exit: MessageWriter<AppExit>,
) {
    let online_state = &mut *online_state;
    if online_state.link.is_none() || !online_state.is_guest() {
        if detail.0.is_some() {
            detail.0 = None;
        }
        return;
    }
    let mut manifests = Vec::new();
    let mut chunks = Vec::new();
    let st = &mut online_state.plugin_sync;
    online_state.repl.account_in.retain(|(id, a)| match a {
        Account::ManifestPart { serial, index, total, bytes } => {
            manifests.extend(st.parts.take(id.slot(), *serial, *index, *total, bytes.clone()));
            false
        }
        Account::FileChunk { file, offset, bytes } => {
            chunks.push((*file as usize, *offset, bytes.clone()));
            false
        }
        _ => true,
    });
    let dir = folder(online_state);
    let at = online_state.join_code.clone();
    let st = &mut online_state.plugin_sync;
    let Some(link) = online_state.link.as_ref() else { return };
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
                let for_thread = (m.clone(), dir, blobs().unwrap_or_default());
                let _ = std::thread::Builder::new().name("plugin-check".into()).spawn(move || {
                    let _ = tx.send(check(for_thread.0, for_thread.1, for_thread.2, restarted));
                });
                st.client = Client::Checking { manifest: m, plan: Mutex::new(rx) };
            }
            (None, _) => refuse("the server's list of plugins does not read: update the game".into(), st, &mut online_state.ended_why),
            (_, None) => refuse("NVForever's home folder is not known".into(), st, &mut online_state.ended_why),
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
                    refuse("this game's plugins could not be checked".into(), st, &mut online_state.ended_why);
                    Client::Refused
                }
                Ok(Plan::Same) => {
                    info!("plugins: this game loads the server's {} plugins, the same bytes: logging in", manifest.plugins.len());
                    plugins::set_may_restart();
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
                    refuse(why, st, &mut online_state.ended_why);
                    Client::Refused
                }
                Ok(Plan::Restart) => match (dir.as_deref(), at.as_deref()) {
                    (Some(dir), Some(at)) => match restart(&manifest, dir, at, &mut joins, &mut exit) {
                        Ok(()) => Client::Restarting,
                        Err(why) => {
                            refuse(why, st, &mut online_state.ended_why);
                            Client::Refused
                        }
                    },
                    _ => Client::Refused,
                },
                Ok(Plan::Fetch(left)) => {
                    let items: Vec<(String, u64, String)> = left.iter().filter_map(|&i| plugins::item(&manifest, i)).collect();
                    let total: u64 = items.iter().map(|(_, size, _)| size).sum();
                    let shown: Vec<&str> = items.iter().take(5).map(|(n, ..)| n.as_str()).collect();
                    let more = if items.len() > 5 { format!(" and {} more", items.len() - 5) } else { String::new() };
                    // Over HTTP where the server has it, else over the game's link.
                    let base = at.as_deref().and_then(|at| plugins::http_base(at, manifest.http_port));
                    info!(
                        "plugins: fetching {} files from the server ({}): {}{more}, over {}",
                        items.len(),
                        plugins::megabytes(total),
                        shown.join(", "),
                        base.as_deref().unwrap_or("the game's link")
                    );
                    detail.0 = Some(format!("The server's files to get: {} in {} files", plugins::megabytes(total), items.len()));
                    match (base, blobs()) {
                        (Some(base), Some(blobs)) => {
                            let (tx, rx) = std::sync::mpsc::channel();
                            let progress = Arc::new(HttpProgress::default());
                            let (m, p) = (manifest.clone(), progress.clone());
                            let _ = std::thread::Builder::new().name("content-fetch".into()).spawn(move || {
                                let _ = tx.send(http_fetch(&base, &m, &left, &blobs, &p));
                            });
                            Client::FetchingHttp { manifest, end: Mutex::new(rx), progress, total }
                        }
                        _ => Client::Fetching { manifest, left: left.into_iter().rev().collect(), now: None, total, done: 0 },
                    }
                }
            };
        }
        Client::FetchingHttp { manifest, end, progress: p, total } => {
            let got = match end.lock() {
                Ok(r) => r.try_recv(),
                Err(_) => Err(TryRecvError::Disconnected),
            };
            st.client = match got {
                Err(TryRecvError::Empty) => {
                    let name = p.name.lock().map(|n| n.clone()).unwrap_or_default();
                    let line = progress(&name, p.done.load(Ordering::Relaxed) + p.now.load(Ordering::Relaxed), total);
                    if detail.0.as_deref() != Some(line.as_str()) {
                        detail.0 = Some(line);
                    }
                    Client::FetchingHttp { manifest, end, progress: p, total }
                }
                Ok(HttpEnd::Fallback(left)) => {
                    let done = p.done.load(Ordering::Relaxed);
                    Client::Fetching { manifest, left: left.into_iter().rev().collect(), now: None, total, done }
                }
                Ok(HttpEnd::Failed(why)) => {
                    refuse(why, st, &mut online_state.ended_why);
                    Client::Refused
                }
                Err(TryRecvError::Disconnected) => {
                    refuse("the server's files could not be fetched".into(), st, &mut online_state.ended_why);
                    Client::Refused
                }
                Ok(HttpEnd::Done) => {
                    detail.0 = Some("Starting again with the server's files".into());
                    match (dir.as_deref(), at.as_deref()) {
                        (Some(dir), Some(at)) => match restart(&manifest, dir, at, &mut joins, &mut exit) {
                            Ok(()) => Client::Restarting,
                            Err(why) => {
                                refuse(why, st, &mut online_state.ended_why);
                                Client::Refused
                            }
                        },
                        _ => Client::Refused,
                    }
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
                    match blobs().as_deref().map(|dir| begin(&manifest, file, dir)) {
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
                refuse(why, st, &mut online_state.ended_why);
            } else if now.is_none() && left.is_empty() {
                detail.0 = Some("Starting again with the server's files".into());
                match (dir.as_deref(), at.as_deref()) {
                    (Some(dir), Some(at)) => match restart(&manifest, dir, at, &mut joins, &mut exit) {
                        Ok(()) => st.client = Client::Restarting,
                        Err(why) => refuse(why, st, &mut online_state.ended_why),
                    },
                    _ => st.client = Client::Refused,
                }
            } else {
                let line = progress(now.as_deref().map_or("", |d| d.entry.name.as_str()), done + now.as_deref().map_or(0, |d| d.got), total);
                if detail.0.as_deref() != Some(line.as_str()) {
                    detail.0 = Some(line);
                }
                st.client = Client::Fetching { manifest, left, now, total, done };
            }
        }
        other => st.client = other,
    }
    // The game is sent back to the main menu with the reason (`leave`).
    if matches!(st.client, Client::Refused) && online_state.ended_why.is_some() && !online_state.ended {
        online_state.ended = true;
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
        let other = fnv_util::sha256::hex(b"other bytes");
        let m = Manifest {
            plugins: vec![good.clone(), Entry { sha256: other.clone(), name: "Bad.esp".into(), ..good.clone() }, Entry { name: "../x.esp".into(), ..good.clone() }, Entry { sha256: "00".into(), name: "Odd.esp".into(), ..good.clone() }],
            share_max: 1 << 30,
            assets: vec![Asset { path: "../x.nif".into(), size: 1, sha256: other.clone() }],
            ..Default::default()
        };
        let mut d = begin(&m, 0, &dir).unwrap();
        for (k, c) in bytes.chunks(repl::FILE_CHUNK).enumerate() {
            let last = take(&mut d, (k * repl::FILE_CHUNK) as u64, c).unwrap();
            assert_eq!(last, (k + 1) * repl::FILE_CHUNK >= bytes.len());
        }
        finish(d).unwrap();
        assert_eq!(std::fs::read(dir.join(&good.sha256)).unwrap(), bytes, "kept under its hash");
        assert!(!dir.join(format!("{}.part", good.sha256)).exists());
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
        assert!(!dir.join(&other).exists() && !dir.join(format!("{other}.part")).exists());
        assert!(begin(&m, 2, &dir).is_err(), "no plugin named with a folder");
        assert!(begin(&m, 3, &dir).is_err(), "a hash that does not read is never a file's name");
        assert!(begin(&m, 4, &dir).is_err(), "no file out of the package");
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
        let m = Manifest { plugins: (0..200).map(|i| Entry { name: format!("Plugin number {i}.esp"), size: i * 1000, sha256: fnv_util::sha256::hex(&i.to_le_bytes()), ..Default::default() }).collect(), share_max: 5, ..Default::default() };
        let parts = nvf_net::parts::pack(&plugins::to_bytes(&m));
        assert!(parts.len() > 1, "a long one goes in more than one part");
        let mut r = nvf_net::parts::Reassembly::default();
        let total = parts.len() as u16;
        let mut whole = None;
        for (i, p) in parts.into_iter().enumerate() {
            let item = repl::pack_account(&Account::ManifestPart { serial: 1, index: i as u16, total, bytes: p });
            assert!(item.len() <= nvf_net::rel::ITEM_MAX);
            let Some(Account::ManifestPart { serial, index, total, bytes }) = repl::unpack_account(&item) else { panic!() };
            whole = r.take(0, serial, index, total, bytes).or(whole);
        }
        assert_eq!(whole.as_deref().and_then(plugins::manifest_from_bytes), Some(m));
    }
}
