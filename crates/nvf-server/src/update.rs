//! A new build put in place before the server starts (docs/design/online-server.md
//! §26.168). The server took the files from its owner's online launcher (`--publish`) into
//! `update\blobs\` and wrote the plan `update\ready.txt` (engine/nvforever's
//! `online::server::update`):
//!
//! ```text
//! nvf-update 1
//! id <new build>
//! from <old build>
//! put <sha256> <path>
//! remove <path>
//! ```
//!
//! Before the server starts, [`apply`] copies the database (`home-server\server.sqlite3*`)
//! into `backups\<time>-<old build>\`, moves each file the plan replaces or removes into its
//! `files\` there and the new ones into place. The window itself may be one of them: Windows
//! lets a running program be moved, so the new one is used the next time the window opens.
//! A step that fails puts back what was done. [`rollback`] undoes a whole update (the files
//! and the database) when the new build does not start ([`TRIAL`]). The last [`BACKUPS_KEPT`]
//! backups are kept.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The plan, beside the window.
pub const READY: &str = "update/ready.txt";
/// The backups' folder, beside the window.
pub const BACKUPS: &str = "backups";
/// Backups kept.
pub const BACKUPS_KEPT: usize = 5;
/// How long a new build has to send its first status line before it is undone.
pub const TRIAL: Duration = Duration::from_secs(300);

/// An update carried out.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    pub id: String,
    pub from: String,
    /// Its backup folder.
    pub backup: PathBuf,
    /// Files put, removed.
    pub put: usize,
    pub removed: usize,
    /// The window itself is new: used the next time it opens.
    pub window: bool,
}

#[derive(Debug, Default, PartialEq)]
struct Plan {
    id: String,
    from: String,
    put: Vec<(String, String)>,
    remove: Vec<String>,
}

fn safe(p: &str) -> Option<PathBuf> {
    if p.is_empty() || p.contains(':') || p.contains('\\') {
        return None;
    }
    let path = Path::new(p);
    let first = p.split('/').next().unwrap_or("").to_ascii_lowercase();
    if !path.components().all(|c| matches!(c, Component::Normal(_))) || first.starts_with("home-") || first == "update" || first == BACKUPS {
        return None;
    }
    Some(path.to_path_buf())
}

fn parse(text: &str) -> Result<Plan, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("nvf-update 1") {
        return Err("not an update's plan".into());
    }
    let mut p = Plan::default();
    for l in lines {
        let l = l.trim_end_matches('\r');
        let (word, rest) = l.split_once(' ').unwrap_or((l, ""));
        match word {
            "id" => p.id = rest.trim().to_string(),
            "from" => p.from = rest.trim().to_string(),
            "put" => {
                let (sha, path) = rest.split_once(' ').ok_or_else(|| format!("a line cannot be read: {l}"))?;
                if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) || safe(path).is_none() {
                    return Err(format!("a line cannot be read: {l}"));
                }
                p.put.push((sha.to_string(), path.to_string()));
            }
            "remove" => {
                safe(rest).ok_or_else(|| format!("a line cannot be read: {l}"))?;
                p.remove.push(rest.to_string());
            }
            "" => {}
            _ => return Err(format!("a line cannot be read: {l}")),
        }
    }
    let name_ok = |n: &str| !n.is_empty() && !n.contains(['/', '\\', ':', '.', ' ']);
    if !name_ok(&p.id) || !name_ok(&p.from) {
        return Err("the plan names no build".into());
    }
    Ok(p)
}

/// The time as a folder's name: `2026-12-18_1130` (UTC).
fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a date (the civil calendar).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}_{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// One move, from → to (creating to's folder).
fn mv(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::rename(from, to).map_err(|e| format!("{} → {}: {e}", from.display(), to.display()))
}

/// The database's files (`server.sqlite3` and its `-wal`, `-shm`) in `home`.
fn database(home: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(home).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("server.sqlite3"))).collect()).unwrap_or_default()
}

/// Carry out the plan beside the window, when there is one (module notes).
pub fn apply(dir: &Path) -> Result<Option<Applied>, String> {
    let ready = dir.join(READY);
    let Ok(text) = std::fs::read_to_string(&ready) else { return Ok(None) };
    let plan = match parse(&text) {
        Ok(p) => p,
        Err(e) => {
            let _ = std::fs::rename(&ready, ready.with_extension("bad"));
            return Err(format!("the update's plan is set aside (update\\ready.bad): {e}"));
        }
    };
    let blobs = dir.join("update").join("blobs");
    if let Some((sha, path)) = plan.put.iter().find(|(sha, _)| !blobs.join(sha).is_file()) {
        let _ = std::fs::rename(&ready, ready.with_extension("bad"));
        return Err(format!("the update's file for {path} ({sha}) is not there: the update is set aside"));
    }
    let backup = dir.join(BACKUPS).join(format!("{}-{}", stamp(), plan.from));
    let files = backup.join("files");
    std::fs::create_dir_all(&files).map_err(|e| format!("{}: {e}", files.display()))?;
    for db in database(&crate::server::home_of(&dir.join("nvforever.exe"))) {
        let to = backup.join("home-server").join(db.file_name().unwrap_or_default());
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::copy(&db, &to).map_err(|e| format!("the database's copy {}: {e}", db.display()))?;
    }
    // Each move done, to undo them in turn when one fails.
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut step = || -> Result<(), String> {
        for path in plan.remove.iter().chain(plan.put.iter().map(|(_, p)| p)) {
            let (here, kept) = (dir.join(path), files.join(path));
            if here.is_file() && !kept.exists() {
                mv(&here, &kept)?;
                done.push((here, kept));
            }
        }
        for (i, (sha, path)) in plan.put.iter().enumerate() {
            let (blob, here) = (blobs.join(sha), dir.join(path));
            // A blob two paths share: copied for all but its last.
            if plan.put[i + 1..].iter().any(|(s, _)| s == sha) {
                if let Some(d) = here.parent() {
                    std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
                }
                std::fs::copy(&blob, &here).map_err(|e| format!("{}: {e}", here.display()))?;
                done.push((PathBuf::new(), here));
            } else {
                mv(&blob, &here)?;
                done.push((blob, here));
            }
        }
        Ok(())
    };
    if let Err(e) = step() {
        for (from, to) in done.into_iter().rev() {
            if from.as_os_str().is_empty() {
                let _ = std::fs::remove_file(&to);
            } else {
                let _ = std::fs::rename(&to, &from);
            }
        }
        return Err(format!("the update could not be put in place, the old build is back: {e}"));
    }
    let list: String = plan.put.iter().map(|(_, p)| format!("put {p}\n")).chain(plan.remove.iter().map(|p| format!("remove {p}\n"))).collect();
    let _ = std::fs::write(backup.join("undo.txt"), format!("id {}\nfrom {}\n{list}", plan.id, plan.from));
    let _ = std::fs::rename(&ready, backup.join("ready.txt"));
    let _ = std::fs::remove_dir_all(dir.join("update"));
    prune(&dir.join(BACKUPS));
    let window = plan.put.iter().any(|(_, p)| p.eq_ignore_ascii_case("nvf-server.exe") || p == "nvf-server");
    Ok(Some(Applied { id: plan.id, from: plan.from, backup, put: plan.put.len(), removed: plan.remove.len(), window }))
}

/// Undo an update: its new files go (into `failed\` of its backup), the old ones and the
/// database come back.
pub fn rollback(dir: &Path, a: &Applied) -> Result<(), String> {
    let undo = std::fs::read_to_string(a.backup.join("undo.txt")).map_err(|e| format!("{}: {e}", a.backup.join("undo.txt").display()))?;
    let failed = a.backup.join("failed");
    for l in undo.lines() {
        if let Some(path) = l.strip_prefix("put ").and_then(|p| safe(p).map(|_| p)) {
            let here = dir.join(path);
            if here.is_file() {
                mv(&here, &failed.join(path))?;
            }
        }
    }
    let files = a.backup.join("files");
    let mut kept = Vec::new();
    walk(&files, &mut kept);
    for f in kept {
        let rel = f.strip_prefix(&files).map_err(|e| e.to_string())?.to_path_buf();
        mv(&f, &dir.join(rel))?;
    }
    let home = crate::server::home_of(&dir.join("nvforever.exe"));
    for db in database(&home) {
        mv(&db, &failed.join("home-server").join(db.file_name().unwrap_or_default()))?;
    }
    for db in database(&a.backup.join("home-server")) {
        std::fs::copy(&db, home.join(db.file_name().unwrap_or_default())).map_err(|e| format!("{}: {e}", db.display()))?;
    }
    Ok(())
}

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// Keep the newest [`BACKUPS_KEPT`] backups (their names begin with the time).
fn prune(backups: &Path) {
    let mut all: Vec<PathBuf> = std::fs::read_dir(backups).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    all.sort();
    let n = all.len().saturating_sub(BACKUPS_KEPT);
    for old in all.into_iter().take(n) {
        let _ = std::fs::remove_dir_all(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_is_put_in_place_and_undone() {
        let dir = std::env::temp_dir().join(format!("nvf-server-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = |p: &str, b: &str| {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        };
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        w("nvforever.exe", "old exe");
        w("old.dll", "gone");
        w("home-server/server.sqlite3", "db1");
        w(&format!("update/blobs/{a}"), "new exe");
        w(&format!("update/blobs/{b}"), "same");
        w(READY, &format!("nvf-update 1\nid new1\nfrom old1\nput {a} nvforever.exe\nput {b} x/one.txt\nput {b} two.txt\nremove old.dll\n"));
        let got = apply(&dir).unwrap().unwrap();
        assert_eq!((got.id.as_str(), got.put, got.removed), ("new1", 3, 1));
        let read = |p: &str| std::fs::read_to_string(dir.join(p)).ok();
        assert_eq!((read("nvforever.exe"), read("x/one.txt"), read("two.txt"), read("old.dll")), (Some("new exe".into()), Some("same".into()), Some("same".into()), None));
        assert!(!dir.join("update").exists() && got.backup.join("home-server/server.sqlite3").is_file());
        assert_eq!(apply(&dir), Ok(None));
        // The new build's run changed the database; undone, the old one is back.
        w("home-server/server.sqlite3", "db2");
        rollback(&dir, &got).unwrap();
        assert_eq!((read("nvforever.exe"), read("old.dll"), read("x/one.txt"), read("home-server/server.sqlite3")), (Some("old exe".into()), Some("gone".into()), None, Some("db1".into())));
        // A plan whose file is missing is set aside.
        w(READY, &format!("nvf-update 1\nid n2\nfrom new1\nput {a} nvforever.exe\n"));
        assert!(apply(&dir).is_err() && dir.join("update/ready.bad").is_file() && read("nvforever.exe") == Some("old exe".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plans_stay_inside() {
        let h = "c".repeat(64);
        for bad in ["../x", "home-server/x", "backups/x", "update/x", "C:/x", "a\\b"] {
            assert!(parse(&format!("nvf-update 1\nid a\nfrom b\nput {h} {bad}\n")).is_err(), "{bad}");
        }
        assert!(parse("nvf-update 1\nid a/b\nfrom b\n").is_err());
        assert!(stamp().len() == 17 && stamp().starts_with("20"));
    }
}
