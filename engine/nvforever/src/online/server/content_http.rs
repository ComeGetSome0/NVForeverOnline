//! The server's side of [`crate::online::content_http`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::content_http::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The file naming a test build, in the server's own folder: only such a folder is handed out.
pub const BUILD_ID: &str = "build-id.txt";

/// The most files a build may hold (a guard against a folder that is not a build).
pub(super) const BUILD_MOST_FILES: usize = 20_000;

/// A file of the build's folder (its path there, `/` between folders) the server never lists:
/// the players' own (`home-*` folders, ads_sway.ini, the server's settings `server.toml` and
/// the `server.ini` it was converted from with its backups, beside the game or in `server/`
/// (§26.166), the Discord bot's settings with its token `discord.toml` and its message's id
/// (§26.168), the launcher's settings, the owner's `nvfo-publish.ini` with its key, a quest
/// author's `nvf-editor.toml` and `quests-editor/`, §26.255, the quest authors' keys
/// `quest-authors.toml`, wherever the scripts are, §26.264) and
/// what is not the build (zips, half-fetched files, locks, logs, a new build's files in
/// `update/` and the old builds in `backups/`, §26.169).
pub fn build_keeps_out(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let first = lower.split('/').next().unwrap_or("");
    let top = !lower.contains('/');
    first.starts_with("home-")
        || (!top && matches!(first, "update" | "backups" | "quests-editor"))
        || (top && (matches!(lower.as_str(), "ads_sway.ini" | "server.toml" | "discord.toml" | "discord-message.txt" | "nvfo-launcher.ini" | "nvfo-publish.ini" | "nvf-editor.toml") || lower.starts_with("server.ini")))
        || lower == "server/server.toml"
        || matches!(lower.as_str(), "server/discord.toml" | "server/discord-message.txt")
        || lower.starts_with("server/server.ini")
        || lower.rsplit('/').next().is_some_and(|f| f.starts_with(nvf_quests::authors::FILE))
        || [".zip", ".part", ".lock", ".log", ".old", ".tmp", ".pdb"].iter().any(|e| lower.ends_with(e))
}

pub(super) fn walk_build(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let rel = rel.join("/");
        if ft.is_symlink() || build_keeps_out(&rel) {
            continue;
        }
        if ft.is_dir() {
            walk_build(root, &path, out)?;
        } else if ft.is_file() {
            out.push((rel, path));
            if out.len() > BUILD_MOST_FILES {
                return Err(format!("more than {BUILD_MOST_FILES} files: not a test build's folder"));
            }
        }
    }
    Ok(())
}

/// List the test build in `dir` (when it holds [`BUILD_ID`]) and hand it out: its name,
/// files and bytes; `None` when the folder is no build.
pub fn share_build(dir: &Path) -> Result<Option<(String, usize, u64)>, String> {
    let Ok(id) = std::fs::read_to_string(dir.join(BUILD_ID)) else { return Ok(None) };
    let id = id.lines().next().unwrap_or("").trim().to_string();
    let mut list = Vec::new();
    walk_build(dir, dir, &mut list)?;
    list.sort();
    let mut text = format!("nvf-build 1\nid {id}\n");
    let mut map = HashMap::new();
    let mut bytes = 0;
    for (rel, path) in list {
        let (size, sha) = super::plugins::hash_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        text.push_str(&format!("{sha} {size} {rel}\n"));
        bytes += size;
        map.insert(sha, path);
    }
    let n = map.len();
    if let Ok(mut b) = build().write() {
        *b = (text, map);
    }
    Ok(Some((id, n, bytes)))
}

/// The files the server hands out (replacing the list).
pub fn set_files(list: HashMap<String, PathBuf>) {
    if let Ok(mut f) = files().write() {
        *f = list;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::client::content_http::fetch;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    #[test]
    fn a_build_is_listed_without_the_players_own() {
        assert!(build_keeps_out("home-player/x.ini") && build_keeps_out("server.ini") && build_keeps_out("ads_sway.ini") && build_keeps_out("x.zip"));
        assert!(build_keeps_out("server.toml") && build_keeps_out("server.ini.bak") && !build_keeps_out("server/events.toml"));
        assert!(build_keeps_out("server/discord.toml") && build_keeps_out("server/discord-message.txt") && build_keeps_out("discord.toml") && !build_keeps_out("server/examples/discord.toml"));
        assert!(build_keeps_out("server/server.toml") && build_keeps_out("Server/server.ini.bak") && !build_keeps_out("server/world/events.toml") && !build_keeps_out("server/examples/server.toml"));
        assert!(!build_keeps_out("nvforever.exe") && build_keeps_out("server/server.ini") && !build_keeps_out("schemas/fnv/a.json"));
        assert!(build_keeps_out("nvf-editor.toml") && build_keeps_out("quests-editor/quests/a.toml") && !build_keeps_out("server/scripts/quests/quests/a.toml"));
        assert!(build_keeps_out("server/quest-authors.toml") && build_keeps_out("quest-authors.toml.new"));
        assert!(build_keeps_out("nvfo-publish.ini") && build_keeps_out("update/blobs/ab") && build_keeps_out("backups/2026-12-18_101010-abc/files/x.exe"));
        let dir = std::env::temp_dir().join(format!("nvf-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(share_build(&dir), Ok(None));
        for (p, b) in [("build-id.txt", "abc123\n"), ("game.exe", "exe"), ("schemas/a.json", "{}"), ("home-player/save.txt", "mine"), ("server.ini", "mine")] {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
        let (id, n, bytes) = share_build(&dir).unwrap().unwrap();
        assert_eq!((id.as_str(), n, bytes), ("abc123", 3, 12));
        let text = build().read().unwrap().0.clone();
        assert!(text.starts_with("nvf-build 1\nid abc123\n"));
        assert!(text.contains(" 3 game.exe\n") && text.contains(" 2 schemas/a.json\n") && text.contains(" 7 build-id.txt\n"));
        assert!(!text.contains("home-player") && !text.contains("server.ini"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_fetched_resumed_and_checked() {
        let dir = std::env::temp_dir().join(format!("nvf-http-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bytes: Vec<u8> = (0..300_000u32).map(|i| (i * 13) as u8).collect();
        let src = dir.join("src.bsa");
        std::fs::write(&src, &bytes).unwrap();
        let sha = fnv_util::sha256::hex(&bytes);
        set_files(HashMap::from([(sha.clone(), src)]));
        let port = {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        start(port).unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let dest = dir.join("blob");
        // Half of it there already: resumed.
        std::fs::write(dest.with_extension("part"), &bytes[..120_000]).unwrap();
        let got = Arc::new(AtomicU64::new(0));
        fetch(&base, &sha, bytes.len() as u64, &dest, &got).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
        assert_eq!(got.load(Ordering::Relaxed), bytes.len() as u64);
        // A wrong start is thrown away.
        let other = dir.join("blob2");
        std::fs::write(other.with_extension("part"), vec![0u8; 1000]).unwrap();
        assert!(fetch(&base, &sha, bytes.len() as u64, &other, &got).unwrap_err().contains("SHA-256"));
        assert!(!other.exists() && !other.with_extension("part").exists());
        // Not handed out: refused.
        assert!(fetch(&base, &"cd".repeat(32), 10, &dir.join("blob3"), &got).unwrap_err().contains("404"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
