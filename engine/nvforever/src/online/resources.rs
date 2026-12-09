//! The meshes, textures, animations and sounds a player's game draws on an online server
//! (private fork, docs/design/online-server.md §26.24). The owner's decision (2026-12-05):
//! a game whose archives were changed (see-through walls, faster animations) does not play
//! there, and a server's mods come from the server, its loose files too.
//!
//! - **The game's own archives** (`Fallout - *.bsa`, `Update.bsa`, the add-ons' [`compared`])
//!   are compared by fingerprint (`fnv_bsa::fingerprint`: what their files hold, by path,
//!   leaving out voices, menus, fonts, interface pictures, music and videos, which a copy in
//!   another language changes). The server sends its own in its manifest; a player's game
//!   whose mounted ones differ (another archive, one missing or added, another order) is
//!   told which and does not play there; the server checks the list each game sends
//!   before its log-in too ([`differs`]). Never handed out: they are the game's data.
//! - **A player's mount is locked** ([`lock`]): on a run joining a server, the game mounts
//!   the game's own archives from Data, the server's folder (only what its list names), and
//!   of its own loose files only those in `fnv_bsa::fingerprint::OWN_FOLDERS`; NVForever's
//!   own files beside the program add files, never replace one. Its own mods (Data's loose
//!   meshes and textures, the home's mods folder, other archives) are left out there, said
//!   in the log, and stay for its other games.
//! - **The server hands out what it loads** ([`server_files`]): besides its packages
//!   (§26.17), the archives it mounts that are not the game's, and the loose files of its
//!   Data and its home's mods folder in [`SERVER_LOOSE`], but for those the game has the
//!   same in its archives.
//! - **A fingerprint is kept** in the home (`server-content/archive-prints.json`, by file,
//!   size and time), so the game's 5 GB are read once.
//!
//! A game whose program was changed can still send what it likes: these checks keep honest
//! games on the server's files and stop a swapped file; what a player does is the server's
//! own check, against its own data (its line of sight through its own meshes, §26.22).

use fnv_bsa::fingerprint as fp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// One archive's fingerprint, as the manifest and a game's list carry it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivePrint {
    pub name: String,
    pub fingerprint: String,
    /// The files counted.
    pub files: u64,
    /// By top folder: `"<folder> <files> <16 hex>"`, to say which differ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
}

/// The top folders of a server's Data and mods folder whose loose files go to its players:
/// what the game draws, plays and moves by. Music, radio songs, videos and the original's
/// shader packages lie loose in the game's own Data [observed: the Steam install,
/// 2026-12-05] and are never handed out; nor is anything else (the script extender's DLLs).
pub const SERVER_LOOSE: [&str; 9] = ["meshes", "textures", "sound", "menus", "fonts", "trees", "lsdata", "lodsettings", "facegen"];

/// Whether archive `name` is one of the game's own that a server and its players compare:
/// the game's own (`plugins::is_official_archive`) but a mod manager's invalidation archive
/// (`Fallout - Invalidation.bsa`: an empty picture, made by a mod manager on some installs
/// and not others [observed: the owner's Data]).
pub fn compared(name: &str) -> bool {
    super::plugins::is_official_archive(name) && !name.to_ascii_lowercase().contains("invalidation")
}

/// Whether a loose file of normalised path `key` (`meshes\x.nif`) of the server's Data or
/// mods folder goes to its players.
pub fn server_shares_loose(key: &str) -> bool {
    let top = key.split('\\').next().unwrap_or("");
    key.contains('\\') && SERVER_LOOSE.contains(&top) && !key.starts_with("sound\\songs\\")
}

/// NVForever's own files of the online package (perk icons, voice sets), a folder beside
/// the program laid over the data as loose files.
pub const ASSETS_DIR: &str = "online-assets";

/// The folders of a player's mount (module notes).
pub struct Mount {
    pub data: PathBuf,
    /// The server's folder (`--plugin-dir`), and the paths its list names, normalised.
    pub server: Option<(PathBuf, std::collections::HashSet<String>)>,
    /// NVForever's own files beside the program ([`ASSETS_DIR`]).
    pub own: Option<PathBuf>,
}

/// A path of a server's folder's list (`a/b.nif`) as the VFS names it (`a\b.nif`).
pub fn key_of(rel: &str) -> String {
    fnv_vfs::normalize(rel)
}

/// Lock this run's mount as a player's on a server (main, before the game's data opens).
pub fn lock(m: Mount) {
    let allow = move |s: fnv_vfs::Source<'_>| -> bool {
        match s {
            fnv_vfs::Source::Archive { name, file } => {
                let in_server = m.server.as_ref().is_some_and(|(dir, listed)| file.parent() == Some(dir.as_path()) && listed.contains(&key_of(name)));
                in_server || (compared(name) && file.parent() == Some(m.data.as_path()))
            }
            fnv_vfs::Source::Loose { root, key, replaces } => {
                if let Some((dir, listed)) = &m.server {
                    if root == dir.as_path() {
                        return listed.contains(key);
                    }
                }
                if m.own.as_deref() == Some(root) {
                    return !replaces;
                }
                !fp::counted(key)
            }
        }
    };
    if !fnv_vfs::set_lock(Box::new(allow)) {
        eprintln!("warning: online: the mount was locked already");
    }
}

/// The archives fingerprinted (main, after the game's data opened: the game's own it
/// mounted, in order).
static TO_PRINT: OnceLock<Vec<(String, PathBuf)>> = OnceLock::new();
/// Their fingerprints, once made.
static PRINTS: OnceLock<Vec<ArchivePrint>> = OnceLock::new();

/// Note the game's own archives this run mounted, lowest first (main).
pub fn set_archives(list: Vec<(String, PathBuf)>) {
    let _ = TO_PRINT.set(list.into_iter().filter(|(n, _)| compared(n)).collect());
}

/// This run's archives' fingerprints, once made (on the plugins' thread, before its
/// plugins are noted: `plugins::local` being there means these are).
pub fn local() -> &'static [ArchivePrint] {
    PRINTS.get().map_or(&[], Vec::as_slice)
}

/// Make the fingerprints (the plugins' thread).
pub fn print_all() {
    let started = std::time::Instant::now();
    let list = TO_PRINT.get().cloned().unwrap_or_default();
    let cache_file = fnv_install::EngineHome::default_root().map(|h| h.join(super::plugins::CACHE_DIR).join(CACHE));
    let mut cache: Cache = cache_file.as_deref().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut fresh = 0;
    let mut out = Vec::new();
    for (name, path) in &list {
        let stamp = stamp(path);
        let k = path.to_string_lossy().into_owned();
        let cached = cache.0.get(&k).filter(|c| stamp.is_some_and(|s| s == (c.size, c.modified))).map(|c| c.print.clone());
        let print = match cached {
            Some(p) => p,
            None => match fp::fingerprint(path, fp::counted) {
                Ok(p) => {
                    let p = ArchivePrint { name: String::new(), fingerprint: p.sha256, files: p.files, folders: p.folders.iter().map(|f| format!("{} {} {}", f.name, f.files, &f.sha256[..16])).collect() };
                    if let Some((size, modified)) = stamp {
                        cache.0.insert(k, Cached { size, modified, print: p.clone() });
                    }
                    fresh += 1;
                    p
                }
                Err(e) => {
                    eprintln!("warning: online: {name} cannot be fingerprinted: {e}");
                    ArchivePrint::default()
                }
            },
        };
        out.push(ArchivePrint { name: name.clone(), ..print });
    }
    if fresh > 0 {
        if let Some(p) = &cache_file {
            let write = fnv_install::guard_write(p, None).map_err(|e| e.to_string()).and_then(|_| {
                std::fs::create_dir_all(p.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
                std::fs::write(p, serde_json::to_vec(&cache).unwrap_or_default()).map_err(|e| e.to_string())
            });
            if let Err(e) = write {
                eprintln!("warning: online: the archives' fingerprints cannot be kept in {}: {e}", p.display());
            }
        }
    }
    eprintln!("online: the game's {} archives fingerprinted ({fresh} read, the others kept from before) in {:.2} s", out.len(), started.elapsed().as_secs_f64());
    let _ = PRINTS.set(out);
}

/// The file the fingerprints are kept in, in the home's `server-content`.
pub const CACHE: &str = "archive-prints.json";

#[derive(Default, Serialize, Deserialize)]
struct Cache(BTreeMap<String, Cached>);

#[derive(Serialize, Deserialize)]
struct Cached {
    size: u64,
    /// Nanoseconds since 1970 of the file's last change.
    modified: u128,
    print: ArchivePrint,
}

fn stamp(path: &Path) -> Option<(u64, u128)> {
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((m.len(), t))
}

/// The archives compared: those with a file counted (one holding only voices is the
/// player's own language).
fn counted(l: &[ArchivePrint]) -> Vec<&ArchivePrint> {
    l.iter().filter(|a| a.files > 0 || a.fingerprint.is_empty()).collect()
}

/// The top folders whose fingerprints differ, in words.
fn folders_differ(a: &ArchivePrint, b: &ArchivePrint) -> String {
    let split = |l: &[String]| l.iter().filter_map(|t| t.split_once(' ').map(|(f, rest)| (f.to_string(), rest.to_string()))).collect::<BTreeMap<_, _>>();
    let (x, y) = (split(&a.folders), split(&b.folders));
    let names: Vec<&str> = x.keys().chain(y.keys()).filter(|k| x.get(*k) != y.get(*k)).map(String::as_str).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" (its {} differ)", names.join(", "))
    }
}

/// How `theirs` (a player's mounted archives) differs from `ours` (the server's), in words
/// for the player; `None`: the same archives, in the same order, the same fingerprints.
pub fn differs(ours: &[ArchivePrint], theirs: &[ArchivePrint]) -> Option<String> {
    let (ours, theirs) = (counted(ours), counted(theirs));
    let low = |l: &[&ArchivePrint]| l.iter().map(|a| a.name.to_lowercase()).collect::<Vec<_>>();
    let (a, b) = (low(&ours), low(&theirs));
    let mut words = Vec::new();
    for (e, n) in ours.iter().zip(&a) {
        match theirs.iter().zip(&b).find(|(_, m)| *m == n) {
            None => words.push(format!("{} (a part of the game) is needed: install it", e.name)),
            Some((t, _)) if t.fingerprint.is_empty() || t.fingerprint != e.fingerprint => {
                words.push(format!("your {} is not the server's: another version of the game, or an edited one{}", e.name, folders_differ(e, t)))
            }
            Some(_) => {}
        }
    }
    for (t, n) in theirs.iter().zip(&b) {
        if !a.contains(n) {
            words.push(format!("{} is not the server's: take it out of the game's Data folder", t.name));
        }
    }
    if words.is_empty() && a != b {
        let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(0);
        words.push(format!("the game's archives load in another order ({} must be number {}): check the archive list in NVForever's settings and .override files in Data", ours[i].name, i + 1));
    }
    if words.is_empty() {
        return None;
    }
    let mut line = words.join("; ");
    while line.len() > nvf_net::repl::ACCOUNT_TEXT_MAX {
        line.pop();
    }
    Some(line)
}

/// What a game sends the server before its log-in: its plugins and its archives.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub plugins: Vec<super::plugins::Entry>,
    pub archives: Vec<ArchivePrint>,
}

/// A game's report as bytes, and back (`None`: not one, or too long a one).
pub fn report_from_bytes(b: &[u8]) -> Option<Report> {
    serde_json::from_slice::<Report>(b).ok().filter(|r| r.plugins.len() <= super::plugins::MOST && r.archives.len() <= 1000)
}

/// The loose files and archives a server hands out besides its packages' (module notes):
/// `(path in the players' server folder, file)`. `vfs` is the server's mount, `roots` its
/// Data and home's mods folder, `skip` the packages' folders (their files are listed
/// already) and the files of the game's own (`same_as_game`: a loose file the same as the
/// game's archives' copy).
pub fn server_files(vfs: &fnv_vfs::Vfs, roots: &[PathBuf], skip: &[PathBuf], same_as_game: impl Fn(&str, &Path) -> bool) -> (Vec<(String, PathBuf)>, usize) {
    let mut out = Vec::new();
    let mut games = 0;
    for (name, file) in vfs.archive_files() {
        if compared(name) || super::plugins::is_official_archive(name) || skip.iter().any(|s| file.starts_with(s)) {
            continue;
        }
        if file.parent().is_some_and(|p| roots.iter().any(|r| r == p)) && super::packages::plain_path(name) {
            out.push((name.to_string(), file.to_path_buf()));
        }
    }
    for key in vfs.paths(server_shares_loose) {
        let Some(file) = vfs.loose_path(&key) else { continue };
        let Some(root) = roots.iter().find(|r| file.starts_with(r)) else { continue };
        if skip.iter().any(|s| file.starts_with(s)) {
            continue;
        }
        let rel = file.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        if !super::packages::plain_path(&rel) {
            continue;
        }
        if same_as_game(&key, &file) {
            games += 1;
            continue;
        }
        out.push((rel, file));
    }
    (out, games)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, fp: &str, folders: &[&str]) -> ArchivePrint {
        ArchivePrint { name: name.into(), fingerprint: fp.into(), files: 3, folders: folders.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn archives_are_the_same_by_name_order_and_fingerprint() {
        let ours = vec![p("Fallout - Textures.bsa", "aa", &[]), p("Fallout - Meshes.bsa", "bb", &["meshes 3 11", "trees 1 22"]), p("Update.bsa", "cc", &[])];
        let upper: Vec<ArchivePrint> = ours.iter().map(|a| ArchivePrint { name: a.name.to_uppercase(), ..a.clone() }).collect();
        assert_eq!(differs(&ours, &upper), None);
        // Voices only (another language): not compared.
        let mut voices = ours.clone();
        voices.insert(1, ArchivePrint { name: "Fallout - Voices1.bsa".into(), fingerprint: "zz".into(), files: 0, folders: vec![] });
        assert_eq!(differs(&ours, &voices), None);
        let mut edited = ours.clone();
        edited[1] = p("Fallout - Meshes.bsa", "bx", &["meshes 3 19", "trees 1 22"]);
        let why = differs(&ours, &edited).unwrap();
        assert!(why.contains("your Fallout - Meshes.bsa is not the server's") && why.contains("(its meshes differ)"), "{why}");
        let why = differs(&ours, &ours[..2]).unwrap();
        assert!(why.contains("Update.bsa (a part of the game) is needed"), "{why}");
        let mut more = ours.clone();
        more.push(p("Fallout - Walls.bsa", "dd", &[]));
        assert!(differs(&ours, &more).unwrap().contains("Fallout - Walls.bsa is not the server's"));
        let swapped = vec![ours[1].clone(), ours[0].clone(), ours[2].clone()];
        assert!(differs(&ours, &swapped).unwrap().contains("Fallout - Textures.bsa must be number 1"));
        // One that could not be read is never the same.
        let mut unread = ours.clone();
        unread[2].fingerprint.clear();
        assert!(differs(&ours, &unread).is_some());
    }

    #[test]
    fn what_a_server_hands_out_loose() {
        for k in ["meshes\\characters\\_male\\locomotion\\mtrunforward.kf", "textures\\menus\\pool.dds", "sound\\fx\\x.wav", "sound\\voice\\mod.esp\\a.ogg", "menus\\minigames\\pool.xml"] {
            assert!(server_shares_loose(k), "{k}");
        }
        for k in ["music\\loc\\a.mp3", "sound\\songs\\radio\\a.mp3", "video\\fnvintro.bik", "shaders\\shaderpackage002.sdp", "nvse\\plugins\\x.dll", "meshes"] {
            assert!(!server_shares_loose(k), "{k}");
        }
        assert!(compared("Fallout - Meshes.bsa") && compared("DeadMoney - Main.bsa"));
        assert!(!compared("Fallout - Invalidation.bsa") && !compared("NewVegasAdditions - Main.bsa"));
    }

    #[test]
    fn a_report_reads_back() {
        let r = Report { plugins: vec![super::super::plugins::Entry { name: "FalloutNV.esm".into(), size: 3, sha256: "aa".into(), ..Default::default() }], archives: vec![p("Update.bsa", "cc", &[])] };
        assert_eq!(report_from_bytes(&serde_json::to_vec(&r).unwrap()), Some(r));
        assert_eq!(report_from_bytes(b"[]"), None, "a bare list (an older game) is none");
    }
}
