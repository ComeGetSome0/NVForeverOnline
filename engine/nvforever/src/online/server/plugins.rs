//! The server's side of [`crate::online::plugins`]: what only an online server runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::plugins::*;
use std::path::{Path, PathBuf};

/// Whether item `i` of `m` is handed out.
pub fn item_shared(m: &Manifest, i: usize) -> bool {
    match m.plugins.get(i) {
        Some(e) => shared(m, e),
        None => m.assets.get(i - m.plugins.len()).is_some_and(|a| shared_asset(m, a)),
    }
}

/// The server's other files with their hashes and files, once hashed (with [`local`]).
pub fn local_assets() -> &'static [(Asset, PathBuf)] {
    LOCAL_ASSETS.get().map_or(&[], Vec::as_slice)
}

/// The file plugin `i` of this run's load order was opened from.
pub fn path_of(i: usize) -> Option<&'static Path> {
    PATHS.get()?.get(i).map(|(_, p)| p.as_path())
}
