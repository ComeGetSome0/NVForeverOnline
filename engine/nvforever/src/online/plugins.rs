//! The plugins a player's game loads against the server's (private fork,
//! docs/design/online-server.md §26.6, §26.14). Every FormID on the wire is a load-order
//! one, so a game with other plugins, or other bytes in a plugin of the same name, names
//! other things by the same numbers. The owner's decision (2026-12-04): a game that does
//! not load exactly the server's plugins does not play there, and the plugins the server
//! may hand out are fetched from it.
//!
//! - **What a plugin is here** ([`Entry`]): its file name, its size and the SHA-256 of
//!   its bytes. A game's list ([`local`]) is its load order, hashed once on a thread of
//!   its own ([`start_hashing`]: the game's masters are about 600 MB, under a second).
//! - **The server's** ([`Manifest`]) goes to each player before its log-in
//!   (`online::plugin_sync`), with the largest plugin it hands out.
//! - **The game's own masters** ([`is_official`]: `FalloutNV.esm` and the add-ons) are
//!   compared by name and hash, and never sent: they are the game's data, which the
//!   project does not hand out (CLAUDE.md's charter). A player whose copy differs (another
//!   version or language of the game) is told so and does not play there.
//! - **The client's plan** ([`plan`]): the same list, or a restart with the server's list
//!   (its own extra plugins left out), after fetching what it lacks; or why it cannot.
//! - **The server's check** ([`differs`]): the list the client sends before its log-in
//!   must be the server's, names (without case), order, sizes and hashes; a log-in from a
//!   game whose list differs, or that sent none, is refused and the player sent away
//!   (`online::accounts`). A forged list still passes this: it keeps honest games from
//!   playing on a world they misread; the server's own checks are against its own data.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// One plugin: its file name, size in bytes and SHA-256 (lowercase hex; empty when the
/// file could not be read).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// The server's plugins, as sent to its players.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub plugins: Vec<Entry>,
    /// The largest plugin the server hands out (bytes; 0: none). Never one of the game's
    /// own masters.
    pub share_max: u64,
}

/// The most plugins a list may name (FormIDs have one byte for it).
pub const MOST: usize = 255;
/// The most bytes of a refusal (`repl::ACCOUNT_TEXT_MAX`).
const WORDS: usize = nvf_coop::repl::ACCOUNT_TEXT_MAX;
/// How the server's refusal of a game's plugins begins (the client keeps such a refusal
/// as the reason it was sent away, `online::leave`).
pub const REFUSAL: &str = "your plugins are not the server's";
/// The folder in NVForever's home the servers' plugins are kept in, one folder a server.
pub const CACHE_DIR: &str = "server-plugins";
/// The largest plugin a game fetches, whatever its server says (bytes).
pub const FETCH_MOST: u64 = 1 << 30;
/// A server's default for the largest plugin it hands out (MB; `--plugin-share-mb`).
pub const DEFAULT_SHARE_MB: u64 = 256;

/// The game's own masters: compared by hash, never handed out (module notes).
const OFFICIAL: [&str; 10] = [
    "falloutnv.esm",
    "deadmoney.esm",
    "honesthearts.esm",
    "oldworldblues.esm",
    "lonesomeroad.esm",
    "gunrunnersarsenal.esm",
    "caravanpack.esm",
    "classicpack.esm",
    "mercenarypack.esm",
    "tribalpack.esm",
];

/// Whether `name` is one of the game's own masters.
pub fn is_official(name: &str) -> bool {
    OFFICIAL.contains(&name.to_lowercase().as_str())
}

/// Whether `name` may be a file a game writes into its server's folder: an `.esp` or
/// `.esm` with a plain file name (no folder, no `..`, nothing Windows refuses or reads as
/// a device), at most 200 bytes, and not starting with `-` (it goes on a command line).
pub fn valid_name(name: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7",
        "lpt8", "lpt9",
    ];
    let lower = name.to_lowercase();
    let Some(stem) = lower.strip_suffix(".esp").or_else(|| lower.strip_suffix(".esm")) else { return false };
    let device = stem.split('.').next().is_some_and(|s| RESERVED.contains(&s.trim_end()));
    !stem.is_empty()
        && name.len() <= 200
        && !name.starts_with(['-', '.', ' '])
        && !stem.ends_with(['.', ' '])
        && !name.contains("..")
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        && !device
}

/// Whether the server hands out plugin `e` of its manifest `m`.
pub fn shared(m: &Manifest, e: &Entry) -> bool {
    !is_official(&e.name) && valid_name(&e.name) && e.size <= m.share_max && e.size <= FETCH_MOST && !e.sha256.is_empty()
}

/// A list or a manifest as bytes, and back (`None`: not one, or too long a one).
pub fn to_bytes<T: Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).unwrap_or_default()
}

pub fn list_from_bytes(b: &[u8]) -> Option<Vec<Entry>> {
    serde_json::from_slice::<Vec<Entry>>(b).ok().filter(|l| l.len() <= MOST)
}

pub fn manifest_from_bytes(b: &[u8]) -> Option<Manifest> {
    serde_json::from_slice::<Manifest>(b).ok().filter(|m| m.plugins.len() <= MOST && !m.plugins.is_empty())
}

/// `names` in a few words: the first ones, and how many more.
fn some(names: &[&str]) -> String {
    let shown: Vec<String> = names.iter().take(2).map(|n| n.chars().take(40).collect()).collect();
    match names.len().saturating_sub(2) {
        0 => shown.join(", "),
        n => format!("{} and {n} more", shown.join(", ")),
    }
}

/// `line` cut to a message's length, on a character's edge.
fn fit(mut line: String) -> String {
    while line.len() > WORDS {
        line.pop();
    }
    line
}

fn same(a: &Entry, b: &Entry) -> bool {
    a.name.eq_ignore_ascii_case(&b.name) && a.size == b.size && a.sha256 == b.sha256 && !a.sha256.is_empty()
}

/// How `theirs` differs from `ours` (the server's), in words for the player; `None`: the
/// same plugins in the same order, every one the same bytes.
pub fn differs(ours: &[Entry], theirs: &[Entry]) -> Option<String> {
    let low = |l: &[Entry]| l.iter().map(|e| e.name.to_lowercase()).collect::<Vec<_>>();
    let (a, b) = (low(ours), low(theirs));
    let missing: Vec<&str> = ours.iter().zip(&a).filter(|(_, n)| !b.contains(n)).map(|(e, _)| e.name.as_str()).collect();
    let extra: Vec<&str> = theirs.iter().zip(&b).filter(|(_, n)| !a.contains(n)).map(|(e, _)| e.name.as_str()).collect();
    let mut words = Vec::new();
    if !missing.is_empty() {
        words.push(format!("turn on {}", some(&missing)));
    }
    if !extra.is_empty() {
        words.push(format!("turn off {}", some(&extra)));
    }
    if words.is_empty() {
        if a != b {
            let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            words.push(match ours.get(i) {
                Some(e) => format!("load order: {} must be number {}", some(&[e.name.as_str()]), i + 1),
                None => "a plugin is listed twice".into(),
            });
        } else {
            let other: Vec<&str> = ours.iter().zip(theirs).filter(|(x, y)| !same(x, y)).map(|(x, _)| x.name.as_str()).collect();
            if other.is_empty() {
                return None;
            }
            words.push(format!("another version of {}", some(&other)));
        }
    }
    Some(fit(format!("{REFUSAL}: {}", words.join("; "))))
}

/// What a game does with its server's manifest ([`plan`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// It loads the server's plugins already: it logs in.
    Same,
    /// It has every plugin, but loads others too or in another order: it starts again
    /// with the server's list.
    Restart,
    /// It fetches these plugins (places in the manifest) first, then starts again.
    Fetch(Vec<usize>),
    /// It cannot play there: why, in words.
    Refuse(String),
}

/// A size in words.
pub fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// What a game that loads `ours` does with the server's manifest `server`: `cached` says
/// whether a plugin of the server's is in this server's folder of the home already, the
/// same bytes; `restarted`: this run was started again with that folder, so a list that
/// still differs is not fixed by another restart.
pub fn plan(server: &Manifest, ours: &[Entry], cached: impl Fn(&Entry) -> bool, restarted: bool) -> Plan {
    let mut refused = Vec::new();
    let mut fetch = Vec::new();
    for (i, e) in server.plugins.iter().enumerate() {
        let mine = ours.iter().find(|o| o.name.eq_ignore_ascii_case(&e.name));
        if mine.is_some_and(|m| same(m, e)) {
            continue;
        }
        if is_official(&e.name) {
            refused.push(match mine {
                None => format!("{} (a part of the game) is needed: install it", e.name),
                Some(_) => format!("your {} is not the server's: another version or language of the game", e.name),
            });
        } else if cached(e) {
        } else if shared(server, e) {
            fetch.push(i);
        } else {
            refused.push(format!("{} ({}) is needed and the server does not hand it out: get it from the server's owner", e.name, megabytes(e.size)));
        }
    }
    if !refused.is_empty() {
        return Plan::Refuse(fit(refused.join("; ")));
    }
    if !fetch.is_empty() {
        return Plan::Fetch(fetch);
    }
    match differs(&server.plugins, ours) {
        None => Plan::Same,
        Some(why) if restarted => Plan::Refuse(fit(format!("the server's plugins did not load as the server has them ({why})"))),
        Some(_) => Plan::Restart,
    }
}

/// The folder of the home server `at` (its address as `--join` names it) keeps its
/// plugins in: `<home>/server-plugins/<address with only letters, digits, '.' and '-'>`.
pub fn server_dir(home: &Path, at: &str) -> PathBuf {
    let id: String = at.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).take(80).collect();
    let id = if id.trim_matches(['.', '_']).is_empty() { "server".to_string() } else { id.trim_start_matches('.').to_string() };
    home.join(CACHE_DIR).join(id)
}

/// `args` without `--plugins` and its values and without `--plugin-dir` and its value
/// (either form), for a run started again with the server's.
pub fn without_plugin_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--plugins" {
            i += 1;
            while i < args.len() && !args[i].starts_with("--") {
                i += 1;
            }
            continue;
        }
        if a == "--plugin-dir" {
            i += 2;
            continue;
        }
        if a.starts_with("--plugins=") || a.starts_with("--plugin-dir=") {
            i += 1;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    out
}

/// SHA-256 of a file and its size, read in pieces.
pub fn hash_file(path: &Path) -> std::io::Result<(u64, String)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = fnv_util::sha256::Stream::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, fnv_util::sha256::to_hex(&h.finish())))
}

/// This run's plugins in load order, where each was opened from (main).
static PATHS: OnceLock<Vec<(String, PathBuf)>> = OnceLock::new();
/// Their entries, once hashed.
static LOCAL: OnceLock<Vec<Entry>> = OnceLock::new();
static HASHING: std::sync::Once = std::sync::Once::new();
/// The folder `--plugin-dir` named (a run started again for a server).
static PLUGIN_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The server's largest plugin handed out (bytes).
static SHARE_MAX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(DEFAULT_SHARE_MB << 20);

/// Note this run's plugins and their files (main, once they are opened).
pub fn set_paths(paths: Vec<(String, PathBuf)>) {
    let _ = PATHS.set(paths);
}

/// The file plugin `i` of this run's load order was opened from.
pub fn path_of(i: usize) -> Option<&'static Path> {
    PATHS.get()?.get(i).map(|(_, p)| p.as_path())
}

/// Note `--plugin-dir` (main).
pub fn set_plugin_dir(dir: &Path) {
    let _ = PLUGIN_DIR.set(dir.to_path_buf());
}

/// The folder `--plugin-dir` named, if any.
pub fn plugin_dir() -> Option<&'static Path> {
    PLUGIN_DIR.get().map(PathBuf::as_path)
}

/// Note a server's largest plugin handed out, MB (main: `--plugin-share-mb`; 0: none).
pub fn set_share_mb(mb: u64) {
    SHARE_MAX.store(mb.saturating_mul(1 << 20), std::sync::atomic::Ordering::Relaxed);
}

pub fn share_max() -> u64 {
    SHARE_MAX.load(std::sync::atomic::Ordering::Relaxed)
}

/// Hash this run's plugins on a thread of their own (once; module notes).
pub fn start_hashing() {
    HASHING.call_once(|| {
        let Some(paths) = PATHS.get() else { return };
        let _ = std::thread::Builder::new().name("plugin-hashes".into()).spawn(move || {
            let started = std::time::Instant::now();
            let list: Vec<Entry> = paths
                .iter()
                .map(|(name, path)| {
                    let (size, sha256) = hash_file(path).unwrap_or_else(|e| {
                        eprintln!("warning: plugins: {} cannot be read to hash it: {e}", path.display());
                        (0, String::new())
                    });
                    Entry { name: name.clone(), size, sha256 }
                })
                .collect();
            let bytes: u64 = list.iter().map(|e| e.size).sum();
            bevy::log::info!("plugins: {} plugins hashed ({}) in {:.2} s", list.len(), megabytes(bytes), started.elapsed().as_secs_f64());
            let _ = LOCAL.set(list);
        });
    });
}

/// This run's plugins with their hashes, once they are ([`start_hashing`], started here
/// if it was not).
pub fn local() -> Option<&'static [Entry]> {
    start_hashing();
    LOCAL.get().map(Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, size: u64, h: &str) -> Entry {
        Entry { name: name.into(), size, sha256: h.into() }
    }

    fn masters() -> Vec<Entry> {
        vec![e("FalloutNV.esm", 100, "aa"), e("DeadMoney.esm", 40, "bb")]
    }

    fn server(extra: &[Entry]) -> Manifest {
        let mut plugins = masters();
        plugins.extend_from_slice(extra);
        Manifest { plugins, share_max: 256 << 20 }
    }

    #[test]
    fn the_same_plugins_pass_whatever_the_case() {
        let ours = vec![e("FalloutNV.esm", 100, "aa"), e("Mod.esp", 3, "cc")];
        assert_eq!(differs(&ours, &[e("falloutnv.ESM", 100, "aa"), e("mod.esp", 3, "cc")]), None);
        assert_eq!(list_from_bytes(&to_bytes(&ours)), Some(ours.clone()));
        assert_eq!(list_from_bytes(b"not a list"), None);
        let m = Manifest { plugins: ours, share_max: 7 };
        assert_eq!(manifest_from_bytes(&to_bytes(&m)), Some(m));
        assert_eq!(manifest_from_bytes(&to_bytes(&Manifest::default())), None, "an empty manifest is none");
    }

    #[test]
    fn what_differs_is_said_in_words_and_masters_are_hashed_too() {
        let ours = vec![e("FalloutNV.esm", 100, "aa"), e("DeadMoney.esm", 40, "bb"), e("Mod.esp", 3, "cc")];
        let say = |theirs: &[Entry]| differs(&ours, theirs).unwrap();
        assert!(say(&[e("FalloutNV.esm", 100, "aa"), e("Mod.esp", 3, "cc")]).contains("turn on DeadMoney.esm"));
        let both = say(&[e("FalloutNV.esm", 100, "aa"), e("DeadMoney.esm", 40, "bb"), e("Other.esp", 3, "cc")]);
        assert!(both.contains("turn on Mod.esp") && both.contains("turn off Other.esp"), "{both}");
        assert!(say(&[e("FalloutNV.esm", 100, "aa"), e("Mod.esp", 3, "cc"), e("DeadMoney.esm", 40, "bb")]).contains("DeadMoney.esm must be number 2"));
        assert!(say(&[e("FalloutNV.esm", 100, "aa"), e("DeadMoney.esm", 40, "bb"), e("Mod.esp", 3, "cd")]).contains("another version of Mod.esp"));
        let master = say(&[e("FalloutNV.esm", 100, "a0"), e("DeadMoney.esm", 40, "bb"), e("Mod.esp", 3, "cc")]);
        assert!(master.starts_with(REFUSAL) && master.contains("another version of FalloutNV.esm"), "{master}");
        assert!(differs(&ours, &[e("FalloutNV.esm", 100, ""), e("DeadMoney.esm", 40, "bb"), e("Mod.esp", 3, "cc")]).is_some(), "an unread file is never the same");
    }

    #[test]
    fn a_refusal_fits_its_message() {
        let long: String = "й".repeat(200);
        let ours: Vec<Entry> = (0..9).map(|i| e(&format!("{long}{i}.esp"), 1, "x")).collect();
        let theirs: Vec<Entry> = (0..9).map(|i| e(&format!("{long}x{i}.esp"), 1, "x")).collect();
        let why = differs(&ours, &theirs).unwrap();
        assert!(why.len() <= WORDS);
        let m = nvf_coop::repl::Account::Answer { name: String::new(), why: why.clone() };
        assert_eq!(nvf_coop::repl::unpack_account(&nvf_coop::repl::pack_account(&m)), Some(m));
    }

    #[test]
    fn names_written_into_the_home_are_plain_plugin_files() {
        for ok in ["Mod.esp", "New Vegas Additions.esm", "OnlineDailySample.esp", "Ярмарка.esp", "a.b.esp", "console.esp", "x"] {
            assert_eq!(valid_name(ok), ok != "x", "{ok}");
        }
        for bad in [
            "../Mod.esp", "..\\Mod.esp", "a/b.esp", "C:Mod.esp", "Mod.bsa", "Mod.esp.exe", ".esp", "-x.esp", ".hidden.esp", "Mod .esp", "Mod..esp", "CON.esp", "nul.esm",
            "com1.esp", "lpt9.old.esp", "a\u{0}.esp", "a|b.esp", "a?.esp", "\"q\".esp",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(!valid_name(&format!("{}.esp", "a".repeat(200))));
    }

    #[test]
    fn a_game_with_the_servers_plugins_logs_in() {
        let m = server(&[e("Mod.esp", 3, "cc")]);
        let ours = [masters(), vec![e("mod.ESP", 3, "cc")]].concat();
        assert_eq!(plan(&m, &ours, |_| false, false), Plan::Same);
    }

    #[test]
    fn a_game_with_more_or_other_plugins_starts_again_with_the_servers() {
        let m = server(&[e("Mod.esp", 3, "cc")]);
        let mine = [masters(), vec![e("Mod.esp", 3, "cc"), e("Mine.esp", 9, "dd")]].concat();
        assert_eq!(plan(&m, &mine, |_| false, false), Plan::Restart, "its own extra plugin is left out");
        assert!(matches!(plan(&m, &mine, |_| false, true), Plan::Refuse(w) if w.contains("did not load")), "not again after a restart");
        let cached = masters();
        assert_eq!(plan(&m, &cached, |c| c.name == "Mod.esp", false), Plan::Restart, "the server's folder has it");
    }

    #[test]
    fn what_a_game_lacks_is_fetched_and_never_a_master() {
        let m = server(&[e("Mod.esp", 3, "cc"), e("Other.esm", 5, "ee")]);
        let ours = [masters(), vec![e("Other.esm", 5, "e0")]].concat();
        assert_eq!(plan(&m, &ours, |_| false, false), Plan::Fetch(vec![2, 3]), "missing and another version");
        let no_master = vec![e("FalloutNV.esm", 100, "aa")];
        assert!(matches!(plan(&m, &no_master, |_| true, false), Plan::Refuse(w) if w.contains("DeadMoney.esm (a part of the game) is needed")));
        let other_master = [vec![e("FalloutNV.esm", 101, "a1"), e("DeadMoney.esm", 40, "bb")]].concat();
        assert!(matches!(plan(&m, &other_master, |_| true, false), Plan::Refuse(w) if w.contains("your FalloutNV.esm is not the server's")));
        // A master is never fetched, even when the server would hand out its size.
        let mut odd = server(&[]);
        odd.plugins[1].sha256 = "b0".into();
        assert!(matches!(plan(&odd, &masters(), |_| false, false), Plan::Refuse(_)));
    }

    #[test]
    fn a_plugin_the_server_does_not_hand_out_is_refused_by_name() {
        let mut m = server(&[e("Big.esp", 300 << 20, "ff")]);
        assert!(matches!(plan(&m, &masters(), |_| false, false), Plan::Refuse(w) if w.contains("Big.esp (300.0 MB) is needed")));
        m.share_max = 400 << 20;
        assert_eq!(plan(&m, &masters(), |_| false, false), Plan::Fetch(vec![2]));
        m.share_max = 0;
        assert!(matches!(plan(&m, &masters(), |_| false, false), Plan::Refuse(_)), "sharing off");
        let bad = server(&[e("../evil.esp", 3, "ff")]);
        assert!(matches!(plan(&bad, &masters(), |_| false, false), Plan::Refuse(_)), "a name with a folder is never written");
    }

    #[test]
    fn a_servers_folder_is_named_by_its_address_only() {
        let home = Path::new("H");
        assert_eq!(server_dir(home, "127.0.0.1:47960"), home.join(CACHE_DIR).join("127.0.0.1_47960"));
        assert_eq!(server_dir(home, "..\\..\\x"), home.join(CACHE_DIR).join("_.._x"));
        assert_eq!(server_dir(home, ".."), home.join(CACHE_DIR).join("server"));
        assert_eq!(server_dir(home, ""), home.join(CACHE_DIR).join("server"));
    }

    #[test]
    fn plugin_arguments_are_taken_out_for_the_servers() {
        let a: Vec<String> = ["--data", "D", "--plugins", "A.esm", "B.esp", "--play", "--plugin-dir", "X", "--plugins=C.esp", "--plugin-dir=Y", "--no-music"].map(String::from).to_vec();
        assert_eq!(without_plugin_args(&a), ["--data", "D", "--play", "--no-music"]);
    }

    #[test]
    fn a_file_is_hashed_in_pieces_as_a_whole() {
        let dir = std::env::temp_dir().join(format!("nvf-plugin-hash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.esp");
        let bytes: Vec<u8> = (0..(3 << 20) + 17).map(|i: u32| (i * 7) as u8).collect();
        std::fs::write(&p, &bytes).unwrap();
        assert_eq!(hash_file(&p).unwrap(), (bytes.len() as u64, fnv_util::sha256::hex(&bytes)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
