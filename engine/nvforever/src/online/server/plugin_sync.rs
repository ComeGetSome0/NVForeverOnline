//! The server's side of [`crate::online::plugin_sync`]: what only an online server runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::plugin_sync::*;
use crate::online::server::plugins::{self, Manifest};
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Account};
use nvf_net::sessions::SessionId;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The server, each frame (module notes).
pub fn plugin_sync_server(mut online_state: ResMut<OnlineState>, mut sessions: ResMut<crate::online::Sessions>) {
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref() else { return };
    let st = &mut online_state.plugin_sync;
    if st.manifest.is_none() {
        let Some(local) = plugins::local() else { return };
        let mut assets = Vec::new();
        for (a, path) in plugins::local_assets() {
            if plugins::is_game_file(&a.sha256) {
                warn!("plugins: {} ({}) is a file of the game's own: never handed out, left out of the list", a.path, path.display());
                continue;
            }
            assets.push(a.clone());
            st.files.push(path.clone());
        }
        let mut m = Manifest { plugins: local.to_vec(), share_max: plugins::share_max(), assets, http_port: plugins::http_port(), archives: super::resources::local().to_vec() };
        let shared: Vec<&str> = m.plugins.iter().filter(|e| plugins::shared(&m, e)).map(|e| e.name.as_str()).collect();
        let other: u64 = m.assets.iter().filter(|a| plugins::shared_asset(&m, a)).map(|a| a.size).sum();
        info!(
            "plugins: the server's {} plugins go to each player before its log-in; handed out ({} at most a file): {}; and {} other files of its packages ({})",
            m.plugins.len(),
            plugins::megabytes(m.share_max),
            if shared.is_empty() { "none".to_string() } else { shared.join(", ") },
            m.assets.len(),
            plugins::megabytes(other)
        );
        if m.http_port != 0 {
            let mut files = std::collections::HashMap::new();
            for (i, e) in m.plugins.iter().enumerate() {
                if let (true, Some(p)) = (plugins::shared(&m, e) && plugins::is_hash(&e.sha256), plugins::path_of(i)) {
                    files.insert(e.sha256.clone(), p.to_path_buf());
                }
            }
            for (a, p) in m.assets.iter().zip(&st.files) {
                if plugins::shared_asset(&m, a) {
                    files.insert(a.sha256.clone(), p.clone());
                }
            }
            let n = files.len();
            super::content_http::set_files(files);
            match super::content_http::start(m.http_port) {
                Ok(()) => {
                    info!("plugins: {n} files go out over HTTP on port {} (TCP)", m.http_port);
                    // The test build in the server's own folder, for the online launcher (§26.18).
                    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) {
                        let _ = std::thread::Builder::new().name("build-share".into()).spawn(move || match super::content_http::share_build(&dir) {
                            Ok(Some((id, n, bytes))) => info!("build: the test build {id} ({n} files, {}) goes out over HTTP for the online launcher", plugins::megabytes(bytes)),
                            Ok(None) => {}
                            Err(e) => warn!("build: the test build cannot be listed: {e}"),
                        });
                    }
                }
                Err(e) => {
                    warn!("plugins: port {} cannot be had for the files over HTTP ({e}): they go over the game's link only", m.http_port);
                    m.http_port = 0;
                }
            }
        }
        st.manifest = Some(m);
    }
    let Some(m) = st.manifest.as_ref() else { return };
    // The manifest to each player once (again after its stream started anew).
    let new: Vec<SessionId> = online_state.peers.slots().filter_map(|(id, _)| sessions.session(id)).filter(|s| !st.sent.contains(s)).collect();
    if !new.is_empty() {
        let parts = nvf_net::parts::pack(&plugins::to_bytes(m));
        let total = parts.len() as u16;
        for s in new {
            st.serial = st.serial.wrapping_add(1);
            for (i, bytes) in parts.iter().enumerate() {
                link.send_reliable(Some(s.slot()), repl::pack_account(&Account::ManifestPart { serial: st.serial, index: i as u16, total, bytes: bytes.clone() }));
            }
            st.sent.insert(s);
        }
    }
    // Asks for plugins.
    let mut asks = Vec::new();
    online_state.repl.account_in.retain(|(id, a)| match a {
        Account::FileAsk { file, offset } => {
            asks.push((*id, *file as usize, *offset));
            false
        }
        _ => true,
    });
    let items = m.plugins.len() + m.assets.len();
    let budget = 2 * (0..items).filter(|&i| plugins::item_shared(m, i)).filter_map(|i| plugins::item(m, i)).map(|(_, size, _)| size).sum::<u64>() + 2 * WINDOW;
    let now = Instant::now();
    let mut later = Vec::new();
    for (id, file, offset) in asks {
        // Only before its log-in (`sessions`).
        let Some(session) = sessions.if_live(id) else { continue };
        if sessions.account(session).is_some() {
            continue;
        }
        let Some((name, size, _)) = plugins::item(m, file).filter(|(_, size, _)| plugins::item_shared(m, file) && offset < *size) else {
            warn!("plugins: player {} asked for file {file} at {offset}, which the server does not hand out", id.slot());
            continue;
        };
        let n = WINDOW.min(size - offset);
        // A window its bulk queue has no room for now waits for the next frame
        // (online-server.md §26.52): a slow player's files hold nothing else back.
        if !link.room(id.slot(), nvf_net::rel::Lane::Bulk, (n as usize).div_ceil(repl::FILE_CHUNK)) {
            later.push((id, Account::FileAsk { file: file as u16, offset }));
            continue;
        }
        let served = st.served.entry(session).or_default();
        *served += n;
        if *served > budget {
            warn!("plugins: player {} asked for {} of plugins, more than there is to fetch: sent away", id.slot(), plugins::megabytes(*served));
            // Sent away: its session is closing at once (`server::sessions::kick`).
            sessions.closing(session, nvf_net::sessions::Closed::Kicked("asked for more plugins than there are".into()));
            link.kick_session(session);
            link.set_sessions(sessions.view());
            continue;
        }
        sessions.accounts.busy(session, now);
        let path = if file < m.plugins.len() { plugins::path_of(file) } else { st.files.get(file - m.plugins.len()).map(PathBuf::as_path) };
        let read = path.ok_or_else(|| "no file".to_string()).and_then(|p| read_window(p, offset, n).map_err(|e| format!("{}: {e}", p.display())));
        match read {
            Ok(bytes) => {
                if offset == 0 {
                    info!("plugins: player {} fetches {name} ({}) over the game's link", id.slot(), plugins::megabytes(size));
                }
                for (k, chunk) in bytes.chunks(repl::FILE_CHUNK).enumerate() {
                    let at = offset + (k * repl::FILE_CHUNK) as u64;
                    link.send_to(id, repl::pack_account(&Account::FileChunk { file: file as u16, offset: at, bytes: chunk.to_vec() }));
                }
            }
            Err(why) => warn!("plugins: {name} cannot be read for player {}: {why}", id.slot()),
        }
    }
    online_state.repl.account_in.extend(later);
}

/// `n` bytes of the file at `path` from `offset`.
pub(super) fn read_window(path: &Path, offset: u64, n: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; n as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}
