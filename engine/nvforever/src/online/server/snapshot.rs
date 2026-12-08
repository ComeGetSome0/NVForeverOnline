//! An online server's world kept in its database (private fork,
//! docs/design/online-server.md §16.2, phase P7): what the characters' and containers' rows
//! do not hold (doors, the NPCs and their deaths, what scripts changed, players' dropped
//! items and bodies) comes back after a restart or a crash from the newest snapshot.
//!
//! - **Taken** every `--snapshot-minutes` (5 by default): an ordinary save of the server's
//!   game (`nvf_play::save`, name [`NAME`] in its saves folder), whose file goes to the
//!   database (`nvf_store::Store::save_world`, the newest two kept).
//! - **Put back** when the server starts without `--load` ([`restore`], main): the newest
//!   snapshot is written beside the database ([`RESTORE_FILE`]) and loaded as a save; the
//!   characters' and containers' rows, newer, are put on it as they come (`characters`,
//!   `stash`). One that cannot be loaded starts the server on a new world instead.
//!
//! Not yet [design]: a snapshot at shutdown (the save is written by a thread a quitting
//! game does not wait for), a body's time to go (it starts again after a restart).

use crate::online::OnlineState;
use bevy::prelude::*;
use std::sync::OnceLock;

/// The snapshot's save name.
pub const NAME: &str = "server-world";
/// The file a restore is loaded from, in the server's home.
pub const RESTORE_FILE: &str = "server-world-restore.nvfsave";

static MINUTES: OnceLock<f32> = OnceLock::new();
/// The world came back from a snapshot (`restore`, and its save loaded).
static RESTORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this server's world is its snapshot (run-time references keep their numbers).
pub fn restored() -> bool {
    RESTORED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The snapshot did not load after all (main): a new world.
pub fn not_restored() {
    RESTORED.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Note `--snapshot-minutes` (main, at start).
pub fn set_minutes(m: f32) {
    let _ = MINUTES.set(m);
}

/// The newest snapshot, written where it can be loaded, for a server started without
/// `--load` (main, before the world opens). `None` with no database or no snapshot.
pub fn restore() -> Option<std::path::PathBuf> {
    let home = fnv_install::EngineHome::user()?;
    let db = home.root.join("server.sqlite3");
    if !db.exists() {
        return None;
    }
    let bytes = match nvf_store::Store::open(&db).and_then(|s| s.newest_world()) {
        Ok(Some(b)) => b,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("server: the world snapshot could not be read from {}: {e}; a new world", db.display());
            return None;
        }
    };
    let path = home.root.join(RESTORE_FILE);
    match std::fs::write(&path, &bytes) {
        Ok(()) => {
            eprintln!("server: the world comes back from its newest snapshot ({} KB)", bytes.len() / 1024);
            RESTORED.store(true, std::sync::atomic::Ordering::Relaxed);
            Some(path)
        }
        Err(e) => {
            eprintln!("server: the world snapshot could not be written to {}: {e}; a new world", path.display());
            None
        }
    }
}

/// The server's snapshots (module notes): when the last was asked for.
#[derive(Default)]
pub struct Snapshots {
    last: Option<f32>,
    pub(in crate::online) taken: u32,
    /// One is asked for now (the server's `save` command, `online::admin`).
    pub(in crate::online) now: bool,
}

/// Each frame on a server (module notes).
pub(in crate::online) fn take_snapshots(
    time: Res<Time<Real>>,
    mut online_state: ResMut<OnlineState>, chars: Res<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>,
    mut saves: MessageWriter<nvf_play::save::SaveRequest>,
    mut done: MessageReader<nvf_play::save::SaveDone>,
) {
    let chars = &*chars;
    let online_state = &mut *online_state;
    let done: Vec<nvf_play::save::SaveDone> = done.read().cloned().collect();
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    let now = time.elapsed_secs();
    let every = MINUTES.get().copied().unwrap_or(5.0) * 60.0;
    let st = &mut persist.snapshot;
    // The first a minute after the start, then every `every`.
    let last = *st.last.get_or_insert(now - every + 60.0);
    if st.now || now - last >= every {
        st.now = false;
        st.last = Some(now);
        saves.write(nvf_play::save::SaveRequest { name: NAME.into(), kind: fnv_save::SaveKind::Manual });
    }
    for d in done {
        if d.path.file_stem().and_then(|s| s.to_str()) != Some(NAME) {
            continue;
        }
        match (&d.result, std::fs::read(&d.path)) {
            (Ok(()), Ok(bytes)) => {
                st.taken += 1;
                info!("snapshot: the world kept in the database ({} KB, snapshot {})", bytes.len() / 1024, st.taken);
                if let Some(store) = chars.characters.store() {
                    store.save_world(bytes, 0);
                }
            }
            (Err(e), _) => warn!("snapshot: the world's save was not made: {e}"),
            (_, Err(e)) => warn!("snapshot: the world's save {} cannot be read: {e}", d.path.display()),
        }
    }
}
