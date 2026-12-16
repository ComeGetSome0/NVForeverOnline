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
//!     not play there, and the main menu says why (`leave`, [`OnlineState::ended_why`]);
//!   - otherwise it fetches what it lacks into `<home>/server-plugins/<address>/`
//!     (`plugins::server_dir`; never the game's folder: `fnv_install::guard_write`), each
//!     file to `<name>.part` first, its SHA-256 checked, then renamed; the syncing screen
//!     says how far ([`nvf_play::online::downed::SyncingDetail`]);
//!   - then it starts again with exactly the server's list (`--plugins`, the folder as
//!     `--plugin-dir`, opened before the mods folder and the game's Data), joined to the
//!     same server: through a load's handoff with a window (`handoff::join_with`), at once
//!     without one. Its own other plugins are not loaded there. A run started so whose
//!     list still differs does not start again (`plugins::plan`'s `restarted`).
//!
//! - **A server's packages** (§26.17, `online::packages`): their other files (archives,
//!   loose meshes, textures, sounds) are listed in the manifest too ([`Asset`]), never one of
//!   the game's own (by hash). Their bytes, and those of the plugins handed out, come over
//!   HTTP from the server's files port (`content_http`) where it answers, else over the game's
//!   link as above. A client keeps each file once under its hash in
//!   `<home>/server-content/files/`, and the server's folder
//!   (`<home>/server-content/servers/<address>/`) holds links to those by their paths: the
//!   run started again mounts it over the game's Data, for this server only.
//!
//! Log: `plugins: ...`.

use super::plugins::{self, Entry, Manifest, Plan};
use bevy::prelude::*;
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What one [`Account::FileAsk`] gets (bytes); a client keeps two asked ahead.
pub const WINDOW: u64 = 256 << 10;

/// One plugin being fetched.
pub(crate) struct Download {
    pub(crate) file: usize,
    pub(crate) entry: Entry,
    pub(crate) part: PathBuf,
    pub(crate) dest: PathBuf,
    pub(crate) out: std::io::BufWriter<std::fs::File>,
    pub(crate) hash: fnv_util::sha256::Stream,
    pub(crate) got: u64,
    pub(crate) asked: u64,
    pub(crate) heard: Instant,
}

/// How a fetch over HTTP goes (its thread's, read each frame).
#[derive(Default)]
pub(crate) struct HttpProgress {
    /// Bytes of the files done.
    pub(crate) done: AtomicU64,
    /// Bytes of the file under way.
    pub(crate) now: Arc<AtomicU64>,
    pub(crate) name: Mutex<String>,
}

/// How a fetch over HTTP ended.
pub(crate) enum HttpEnd {
    Done,
    /// The server's HTTP port does not answer: these, over the game's link.
    Fallback(Vec<usize>),
    Failed(String),
}

/// The client's way through (module notes).
#[derive(Default)]
pub(crate) enum Client {
    /// The server's manifest not yet heard.
    #[default]
    Waiting,
    /// Its plan being made on a thread.
    Checking { manifest: Manifest, plan: Mutex<Receiver<Plan>> },
    /// Fetching over the game's link: the files left, the one under way, the bytes of all
    /// of them and done.
    Fetching { manifest: Manifest, left: Vec<usize>, now: Option<Box<Download>>, total: u64, done: u64 },
    /// Fetching over HTTP, on a thread.
    FetchingHttp { manifest: Manifest, end: Mutex<Receiver<HttpEnd>>, progress: Arc<HttpProgress>, total: u64 },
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
    pub(crate) manifest: Option<Manifest>,
    /// The files of the manifest's other files, in its order.
    pub(crate) files: Vec<PathBuf>,
    pub(crate) sent: BTreeSet<SessionId>,
    pub(crate) served: BTreeMap<SessionId, u64>,
    pub(crate) serial: u32,
    /// The client.
    pub(crate) parts: nvf_net::parts::Reassembly,
    pub(crate) client: Client,
}

impl PluginSync {
    /// The client: its plugins are the server's.
    pub(super) fn ready(&self) -> bool {
        matches!(self.client, Client::Ready)
    }

    /// The client: checking, fetching or starting again (the syncing screen holds).
    pub(super) fn busy(&self) -> bool {
        matches!(self.client, Client::Checking { .. } | Client::Fetching { .. } | Client::FetchingHttp { .. } | Client::Restarting)
    }

    /// The client: how much of the server's files it has fetched, 0 to 1 (None: not
    /// fetching), for the syncing screen's bar (online-server.md §26.91).
    pub(super) fn fetched(&self) -> Option<f32> {
        let (got, total) = match &self.client {
            Client::Fetching { now, total, done, .. } => (done + now.as_deref().map_or(0, |d| d.got), *total),
            Client::FetchingHttp { progress, total, .. } => (progress.done.load(Ordering::Relaxed) + progress.now.load(Ordering::Relaxed), *total),
            _ => return None,
        };
        Some(if total == 0 { 0.0 } else { (got as f64 / total as f64).min(1.0) as f32 })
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
    pub(super) fn stream_reset(&mut self, s: SessionId) {
        self.sent.remove(&s);
    }
}

/// A chunk taken into `d`; `Ok(true)` once the whole file is in, checked and in place.
pub(crate) fn take(d: &mut Download, offset: u64, bytes: &[u8]) -> Result<bool, String> {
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
pub(crate) fn finish(d: Download) -> Result<(), String> {
    let Download { out, part, dest, .. } = d;
    drop(out);
    fnv_install::guard_write(&dest, None).map_err(|e| e.to_string())?;
    std::fs::rename(&part, &dest).map_err(|e| format!("{} to {}: {e}", part.display(), dest.display()))
}

/// The syncing screen's line while fetching.
pub(crate) fn progress(name: &str, got: u64, total: u64) -> String {
    let short: String = name.rsplit('/').next().unwrap_or(name).chars().take(48).collect();
    format!("Getting the server's files: {short} ({} of {})", plugins::megabytes(got), plugins::megabytes(total))
}

impl PluginSync {
    /// A closed session's share (`server::sessions::release`): what it was sent and its
    /// parts heard.
    pub(in crate::online) fn forget(&mut self, s: SessionId) {
        self.sent.remove(&s);
        self.served.remove(&s);
        self.parts.retain(|id| id != s.slot());
    }
}
