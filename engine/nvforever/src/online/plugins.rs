//! The plugins a player's game loads against the server's (private fork,
//! docs/design/online-server.md §26.6, §26.14). Every FormID on the wire is a load-order
//! one, so a game with other plugins, or other bytes in a plugin of the same name, names
//! other things by the same numbers. The owner's decision (2026-12-04): a game that does
//! not load exactly the server's plugins does not play there, and the plugins the server
//! may hand out are fetched from it.
//!
//! - **What a plugin is here** ([`Entry`]): its file name, its size and the SHA-256 of
//!   its bytes (the thread's lines go to the console: it may start before the log). A game's list ([`local`]) is its load order, hashed once on a thread of
//!   its own ([`start_hashing`]: the game's masters are about 600 MB, under a second).
//! - **The server's** ([`Manifest`]) goes to each player before its log-in
//!   (`online::plugin_sync`), with the largest plugin it hands out.
//! - **The game's own masters** ([`is_official`]: `FalloutNV.esm` and the add-ons) are
//!   compared by name and fingerprint (§26.15: what their records say but for their shown
//!   text, `fnv_esm::fingerprint`), and never sent: they are the game's data, which the
//!   project does not hand out (CLAUDE.md's charter). A copy of the game in another
//!   language plays; one of another patch, or an edited master, is told so (with the
//!   record types that differ) and does not play there.
//! - **Language plugins** (`<master>_lang.esp`, a localized install's text): one that
//!   changes nothing of its master but shown text ([`Entry::text_only`]) is the player's own
//!   business: a server loads none (main), and a player loads its own after the server's
//!   list, where it moves no other plugin's number. One that changes more is left out.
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// A game master's fingerprint (module notes; empty for other plugins, or when it could
    /// not be read).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    /// A game master's fingerprint by record type: `"<type> <records> <16 hex>"`, to say
    /// which types differ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// A language plugin that changes nothing of its master but shown text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_only: bool,
}

/// A file the server hands out besides its plugins: an archive or loose file of one of its
/// packages (`online::packages`, §26.17), by its `/`-separated path in the package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// The server's plugins, as sent to its players.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub plugins: Vec<Entry>,
    /// The largest file the server hands out (bytes; 0: none). Never one of the game's
    /// own masters or archives.
    pub share_max: u64,
    /// Its packages' other files (§26.17).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<Asset>,
    /// The port its files come from over HTTP (0: over the game's link only).
    #[serde(default)]
    pub http_port: u16,
    /// The game's own archives it mounts, by fingerprint (§26.24; never handed out).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archives: Vec<super::resources::ArchivePrint>,
}

/// The most plugins a list may name (FormIDs have one byte for it).
pub const MOST: usize = 255;
/// The most bytes of a refusal (`repl::ACCOUNT_TEXT_MAX`).
const WORDS: usize = nvf_coop::repl::ACCOUNT_TEXT_MAX;
/// How the server's refusal of a game's plugins begins (the client keeps such a refusal
/// as the reason it was sent away, `online::leave`).
pub const REFUSAL: &str = "your plugins are not the server's";
/// The folder in NVForever's home the servers' files are kept in (§26.17): `files/<sha256>`
/// once for every server, and `servers/<address>/` for each, the files it loads there by
/// their paths (links to those).
pub const CACHE_DIR: &str = "server-content";
/// The files by hash, in [`CACHE_DIR`].
pub const BLOBS: &str = "files";
/// The servers' folders, in [`CACHE_DIR`].
pub const SERVERS: &str = "servers";
/// The most other files a manifest may name.
pub const ASSETS_MOST: usize = 200_000;
/// The list in a server's folder of what it holds (`<sha256> <path>` lines).
pub const VIEW_LIST: &str = "content.txt";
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

/// Whether `name` is one of the game's own archives: `Fallout - <part>.bsa`, `Update.bsa`, or
/// a master's `<master> - <part>.bsa` (`DeadMoney - Main.bsa`) [observed: the Steam
/// install's Data folder, 2026-12-04]. A mod's archive beside them in Data is not
/// (online-server.md §26.19: a mod's `.esm` or `.bsa` in Data is still handed out).
pub fn is_official_archive(name: &str) -> bool {
    let low = name.to_lowercase();
    let Some(stem) = low.strip_suffix(".bsa") else { return false };
    stem == "update"
        || stem.split_once(" - ").is_some_and(|(owner, _)| owner == "fallout" || OFFICIAL.iter().any(|m| m.strip_suffix(".esm") == Some(owner)))
}

/// Whether `name` is a language plugin of one of the game's masters (module notes).
pub fn is_language(name: &str) -> bool {
    fnv_install::plugins::is_language_plugin(name)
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

/// Whether `s` is a SHA-256 as the manifests write one (64 lowercase hex digits): the name
/// a fetched file is kept under.
pub fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether the server hands out plugin `e` of its manifest `m`.
pub fn shared(m: &Manifest, e: &Entry) -> bool {
    !is_official(&e.name) && valid_name(&e.name) && e.size <= m.share_max && e.size <= FETCH_MOST && !e.sha256.is_empty() && !is_game_file(&e.sha256)
}

/// Whether the server hands out file `a` of its manifest `m`.
pub fn shared_asset(m: &Manifest, a: &Asset) -> bool {
    super::packages::plain_path(&a.path) && is_hash(&a.sha256) && a.size <= m.share_max && a.size <= FETCH_MOST && !is_game_file(&a.sha256)
}

/// Item `i` of what a manifest hands out, its plugins then its other files: the name shown,
/// its size and SHA-256.
pub fn item(m: &Manifest, i: usize) -> Option<(String, u64, String)> {
    match m.plugins.get(i) {
        Some(e) => Some((e.name.clone(), e.size, e.sha256.clone())),
        None => m.assets.get(i - m.plugins.len()).map(|a| (a.path.clone(), a.size, a.sha256.clone())),
    }
}

/// Whether item `i` of `m` is handed out.
pub fn item_shared(m: &Manifest, i: usize) -> bool {
    match m.plugins.get(i) {
        Some(e) => shared(m, e),
        None => m.assets.get(i - m.plugins.len()).is_some_and(|a| shared_asset(m, a)),
    }
}

/// A list or a manifest as bytes, and back (`None`: not one, or too long a one).
pub fn to_bytes<T: Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).unwrap_or_default()
}

#[cfg(test)]
pub fn list_from_bytes(b: &[u8]) -> Option<Vec<Entry>> {
    serde_json::from_slice::<Vec<Entry>>(b).ok().filter(|l| l.len() <= MOST)
}

pub fn manifest_from_bytes(b: &[u8]) -> Option<Manifest> {
    serde_json::from_slice::<Manifest>(b).ok().filter(|m| m.plugins.len() <= MOST && !m.plugins.is_empty() && m.assets.len() <= ASSETS_MOST)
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
    if !a.name.eq_ignore_ascii_case(&b.name) {
        return false;
    }
    if is_official(&a.name) && !a.fingerprint.is_empty() && !b.fingerprint.is_empty() {
        return a.fingerprint == b.fingerprint;
    }
    a.size == b.size && a.sha256 == b.sha256 && !a.sha256.is_empty()
}

/// The record types whose fingerprints differ between two copies of a master, in words.
fn types_differ(a: &Entry, b: &Entry) -> String {
    let split = |l: &[String]| l.iter().filter_map(|t| t.split_once(' ').map(|(sig, rest)| (sig.to_string(), rest.to_string()))).collect::<std::collections::BTreeMap<_, _>>();
    let (x, y) = (split(&a.types), split(&b.types));
    let sigs: Vec<&str> = x.keys().chain(y.keys()).filter(|k| x.get(*k) != y.get(*k)).map(String::as_str).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if sigs.is_empty() {
        return String::new();
    }
    let shown: Vec<&str> = sigs.iter().take(4).copied().collect();
    match sigs.len().saturating_sub(4) {
        0 => format!(" (its {} records differ)", shown.join(", ")),
        n => format!(" (its {} and {n} more types of records differ)", shown.join(", ")),
    }
}

/// `list` without the language plugins a game loads after the server's list: those at
/// its end that change only text (module notes).
pub fn without_own_text(list: &[Entry]) -> Vec<Entry> {
    let tail = list.iter().rev().take_while(|e| is_language(&e.name)).count();
    let (head, end) = list.split_at(list.len() - tail);
    head.iter().cloned().chain(end.iter().filter(|e| !e.text_only).cloned()).collect()
}

/// A game's own text-only language plugins (put after the server's list when it starts
/// again for it) and the language plugins it leaves out, changing more than text.
pub fn own_text(list: &[Entry]) -> (Vec<String>, Vec<String>) {
    let (keep, out): (Vec<&Entry>, Vec<&Entry>) = list.iter().filter(|e| is_language(&e.name)).partition(|e| e.text_only);
    (keep.into_iter().map(|e| e.name.clone()).collect(), out.into_iter().map(|e| e.name.clone()).collect())
}

/// How `theirs` differs from `ours` (the server's), in words for the player; `None`: the
/// same plugins in the same order, every one the same bytes.
pub fn differs(ours: &[Entry], theirs: &[Entry]) -> Option<String> {
    let ours: Vec<Entry> = ours.iter().filter(|e| !is_language(&e.name)).cloned().collect();
    let theirs = without_own_text(theirs);
    let (ours, theirs) = (ours.as_slice(), theirs.as_slice());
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
            let other: Vec<(&Entry, &Entry)> = ours.iter().zip(theirs).filter(|(x, y)| !same(x, y)).collect();
            let (x, y) = other.first()?;
            let names: Vec<&str> = other.iter().map(|(x, _)| x.name.as_str()).collect();
            words.push(format!("another version of {}{}", some(&names), if other.len() == 1 { types_differ(x, y) } else { String::new() }));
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
#[cfg(test)]
pub fn plan(server: &Manifest, ours: &[Entry], cached: impl Fn(&Entry) -> bool, restarted: bool) -> Plan {
    plan_with(server, ours, cached, |_| true, true, restarted)
}

/// [`plan`] with the server's other files (§26.17): `asset_cached` says whether one is in
/// the home's files already; `view_current`: this run loads the server's folder as it is
/// to be (its plugins and files), so nothing there calls for a start again. What a game
/// lacks of either is fetched (their places counted on from the plugins', [`item`]).
pub fn plan_with(server: &Manifest, ours: &[Entry], cached: impl Fn(&Entry) -> bool, asset_cached: impl Fn(&Asset) -> bool, view_current: bool, restarted: bool) -> Plan {
    let mut refused = Vec::new();
    let mut fetch = Vec::new();
    for (i, e) in server.plugins.iter().enumerate().filter(|(_, e)| !is_language(&e.name)) {
        let mine = ours.iter().find(|o| o.name.eq_ignore_ascii_case(&e.name));
        if mine.is_some_and(|m| same(m, e)) {
            continue;
        }
        if is_official(&e.name) {
            refused.push(match mine {
                None => format!("{} (a part of the game) is needed: install it", e.name),
                Some(m) => format!("your {} is not the server's: another version of the game, or an edited one{}", e.name, types_differ(e, m)),
            });
        } else if cached(e) {
        } else if shared(server, e) {
            fetch.push(i);
        } else {
            refused.push(format!("{} ({}) is needed and the server does not hand it out: get it from the server's owner", e.name, megabytes(e.size)));
        }
    }
    let np = server.plugins.len();
    for (i, a) in server.assets.iter().enumerate() {
        if asset_cached(a) {
        } else if shared_asset(server, a) {
            fetch.push(np + i);
        } else {
            refused.push(format!("{} ({}) is needed and the server does not hand it out: get it from the server's owner", a.path, megabytes(a.size)));
        }
    }
    if !refused.is_empty() {
        return Plan::Refuse(fit(refused.join("; ")));
    }
    if !fetch.is_empty() {
        return Plan::Fetch(fetch);
    }
    match differs(&server.plugins, ours) {
        None if view_current => Plan::Same,
        None if restarted => Plan::Refuse("the server's files did not load as the server has them".into()),
        None => Plan::Restart,
        Some(why) if restarted => Plan::Refuse(fit(format!("the server's plugins did not load as the server has them ({why})"))),
        Some(_) => Plan::Restart,
    }
}

/// What a server's folder is to hold for manifest `m` (`(sha256, path)`, by path): each of
/// its plugins but the game's whose file is in the home's files (`have`), and every other
/// file of its.
pub fn view_wanted(m: &Manifest, have: impl Fn(&str, u64) -> bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> =
        m.plugins.iter().filter(|e| !is_official(&e.name) && !is_language(&e.name) && valid_name(&e.name) && is_hash(&e.sha256) && have(&e.sha256, e.size)).map(|e| (e.sha256.clone(), e.name.clone())).collect();
    out.extend(m.assets.iter().filter(|a| super::packages::plain_path(&a.path) && is_hash(&a.sha256)).map(|a| (a.sha256.clone(), a.path.clone())));
    out.sort_by_key(|(_, p)| p.to_lowercase());
    out.dedup_by(|a, b| a.1.eq_ignore_ascii_case(&b.1));
    out
}

/// A server's folder's list as `content.txt` holds it.
pub fn view_list_from_text(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = text.lines().filter_map(|l| l.split_once(' ')).filter(|(h, p)| is_hash(h) && super::packages::plain_path(p)).map(|(h, p)| (h.to_string(), p.to_string())).collect();
    out.sort_by_key(|(_, p)| p.to_lowercase());
    out
}

/// Make the server's folder `view` hold `wanted` (links to the home's files in `blobs`, a
/// copy where a link cannot be made) and nothing else but its lists; whether anything
/// changed.
pub fn build_view(view: &Path, blobs: &Path, wanted: &[(String, String)]) -> Result<bool, String> {
    fnv_install::guard_write(view, None).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(view).map_err(|e| format!("{}: {e}", view.display()))?;
    let before = std::fs::read_to_string(view.join(VIEW_LIST)).map(|t| view_list_from_text(&t)).unwrap_or_default();
    let keep: std::collections::BTreeSet<String> = wanted.iter().map(|(_, p)| p.to_lowercase()).collect();
    // Files there that are not wanted go (the lists stay).
    let mut changed = false;
    let mut stack = vec![view.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(view).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if e.file_type().is_ok_and(|k| k.is_dir()) {
                stack.push(path);
            } else if rel != VIEW_LIST && rel != REMEMBERED && !keep.contains(&rel.to_lowercase()) {
                let _ = std::fs::remove_file(&path);
                changed = true;
            }
        }
    }
    for (sha, rel) in wanted {
        let to = view.join(rel);
        let blob = blobs.join(sha);
        let size = std::fs::metadata(&blob).map_err(|e| format!("{}: {e}", blob.display()))?.len();
        let there = before.iter().any(|(h, p)| h == sha && p.eq_ignore_ascii_case(rel)) && std::fs::metadata(&to).is_ok_and(|m| m.len() == size);
        if there {
            continue;
        }
        fnv_install::guard_write(&to, None).map_err(|e| e.to_string())?;
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let _ = std::fs::remove_file(&to);
        if std::fs::hard_link(&blob, &to).is_err() {
            std::fs::copy(&blob, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        changed = true;
    }
    let text: String = wanted.iter().map(|(h, p)| format!("{h} {p}\n")).collect();
    if before != view_list_from_text(&text) {
        changed = true;
    }
    let list = view.join(VIEW_LIST);
    fnv_install::guard_write(&list, None).map_err(|e| e.to_string())?;
    std::fs::write(&list, text).map_err(|e| format!("{}: {e}", list.display()))?;
    Ok(changed)
}

/// The folder of the home server `at` (its address as `--join` names it) keeps what it
/// loads there in: `<home>/server-content/servers/<address with only letters, digits, '.'
/// and '-'>`.
pub fn server_dir(home: &Path, at: &str) -> PathBuf {
    let id: String = at.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).take(80).collect();
    let id = if id.trim_matches(['.', '_']).is_empty() { "server".to_string() } else { id.trim_start_matches('.').to_string() };
    home.join(CACHE_DIR).join(SERVERS).join(id)
}

/// The home's files fetched from servers, by hash (`<home>/server-content/files`).
pub fn blob_dir(home: &Path) -> PathBuf {
    home.join(CACHE_DIR).join(BLOBS)
}

/// The address of a server's files over HTTP: `--join`'s host and `port`.
pub fn http_base(at: &str, port: u16) -> Option<String> {
    let at = at.trim();
    let host = match at.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() && !h.contains(':') => h,
        _ if at.contains(':') => return None,
        _ => at,
    };
    (port != 0 && !host.is_empty() && !host.contains(['/', '@', ' ', '?', '#'])).then(|| format!("http://{host}:{port}"))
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
/// A server's packages' other files: path in the package, file (main).
static ASSET_PATHS: OnceLock<Vec<(String, PathBuf)>> = OnceLock::new();
/// Their entries and files, once hashed (before [`LOCAL`]).
static LOCAL_ASSETS: OnceLock<Vec<(Asset, PathBuf)>> = OnceLock::new();
/// The game's Data folder (a server's: its files are never handed out).
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The hashes of the game's masters and archives a file handed out could be (same size).
static GAME_FILES: OnceLock<std::collections::BTreeSet<String>> = OnceLock::new();
/// The port a server's files go out on over HTTP (0: none).
static HTTP_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
/// What the server's folder held when this run started (its `content.txt`).
static VIEW_AT_START: OnceLock<Vec<(String, String)>> = OnceLock::new();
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

/// Note a server's packages' other files and the game's Data folder (main).
pub fn set_assets(list: Vec<(String, PathBuf)>, data: &Path) {
    let _ = ASSET_PATHS.set(list);
    let _ = DATA_DIR.set(data.to_path_buf());
}

/// The server's other files with their hashes and files, once hashed (with [`local`]).
pub fn local_assets() -> &'static [(Asset, PathBuf)] {
    LOCAL_ASSETS.get().map_or(&[], Vec::as_slice)
}

/// Whether `sha256` is one of the game's own masters or archives (a server never hands
/// one out).
pub fn is_game_file(sha256: &str) -> bool {
    GAME_FILES.get().is_some_and(|s| s.contains(sha256))
}

/// Note the port a server's files go out on over HTTP (main; 0: none).
pub fn set_http_port(port: u16) {
    HTTP_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
}

pub fn http_port() -> u16 {
    HTTP_PORT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Note what the server's folder held as this run started (main, with `--plugin-dir`).
pub fn note_view_at_start(dir: &Path) {
    let list = std::fs::read_to_string(dir.join(VIEW_LIST)).map(|t| view_list_from_text(&t)).unwrap_or_default();
    let _ = VIEW_AT_START.set(list);
}

/// What the server's folder held as this run started (empty without one).
pub fn view_at_start() -> &'static [(String, String)] {
    VIEW_AT_START.get().map_or(&[], Vec::as_slice)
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
            let mut list: Vec<Entry> = paths
                .iter()
                .map(|(name, path)| {
                    let (size, sha256) = hash_file(path).unwrap_or_else(|e| {
                        eprintln!("warning: plugins: {} cannot be read to hash it: {e}", path.display());
                        (0, String::new())
                    });
                    Entry { name: name.clone(), size, sha256, ..Default::default() }
                })
                .collect();
            let bytes: u64 = list.iter().map(|e| e.size).sum();
            eprintln!("plugins: {} plugins hashed ({}) in {:.2} s", list.len(), megabytes(bytes), started.elapsed().as_secs_f64());
            fingerprint_masters(paths, &mut list);
            hash_assets(&list);
            super::resources::print_all();
            eprintln!("plugins: the game's masters fingerprinted, its language plugins checked, {:.2} s in all", started.elapsed().as_secs_f64());
            let _ = LOCAL.set(list);
        });
    });
}

/// A server's other files hashed ([`LOCAL_ASSETS`]), and the game's own files any file it
/// hands out could be ([`GAME_FILES`]: its masters, and its archives of the same size as
/// one handed out, hashed).
fn hash_assets(list: &[Entry]) {
    let started = std::time::Instant::now();
    let assets: Vec<(Asset, PathBuf)> = ASSET_PATHS
        .get()
        .map(|l| {
            l.iter()
                .filter_map(|(rel, path)| match hash_file(path) {
                    Ok((size, sha256)) => Some((Asset { path: rel.clone(), size, sha256 }, path.clone())),
                    Err(e) => {
                        eprintln!("warning: plugins: {} cannot be read to hash it: {e}", path.display());
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let mut game: std::collections::BTreeSet<String> = list.iter().filter(|e| is_official(&e.name) && !e.sha256.is_empty()).map(|e| e.sha256.clone()).collect();
    let sizes: std::collections::BTreeSet<u64> = assets.iter().map(|(a, _)| a.size).chain(list.iter().filter(|e| !is_official(&e.name)).map(|e| e.size)).collect();
    if let Some(data) = DATA_DIR.get() {
        for e in std::fs::read_dir(data).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            // The game's own files only: a mod lying in Data (its .esm or .bsa) is a file
            // the server may hand out (§26.19).
            if (is_official_archive(&name) || is_official(&name)) && sizes.contains(&size) {
                if let Ok((_, h)) = hash_file(&e.path()) {
                    game.insert(h);
                }
            }
        }
    }
    let bytes: u64 = assets.iter().map(|(a, _)| a.size).sum();
    if !assets.is_empty() {
        eprintln!("plugins: {} other files of the server's packages hashed ({}) in {:.2} s", assets.len(), megabytes(bytes), started.elapsed().as_secs_f64());
    }
    let _ = GAME_FILES.set(game);
    let _ = LOCAL_ASSETS.set(assets);
}

/// The game's masters' fingerprints and their language plugins' check, into `list` (a
/// master read once for both).
fn fingerprint_masters(paths: &[(String, PathBuf)], list: &mut [Entry]) {
    for (i, (name, path)) in paths.iter().enumerate() {
        if !is_official(name) {
            continue;
        }
        let master = match fnv_esm::Plugin::open(path) {
            Ok(mut p) => {
                p.name = name.clone();
                p
            }
            Err(e) => {
                eprintln!("warning: plugins: {name} cannot be read to fingerprint it: {e}");
                continue;
            }
        };
        match fnv_esm::fingerprint::fingerprint(&master, false) {
            Ok(fp) => {
                list[i].fingerprint = fp.sha256;
                list[i].types = fp.types.iter().map(|t| format!("{} {} {}", t.sig, t.records, &t.sha256[..16])).collect();
            }
            Err(e) => eprintln!("warning: plugins: {name} cannot be fingerprinted: {e}"),
        }
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        let lang = format!("{stem}_lang.esp");
        for (j, (n, lpath)) in paths.iter().enumerate() {
            if !n.eq_ignore_ascii_case(&lang) {
                continue;
            }
            let checked = fnv_esm::Plugin::open(lpath).and_then(|l| fnv_esm::fingerprint::text_only(&l, &master));
            match checked {
                Ok(t) if t.is_text_only() => {
                    eprintln!("plugins: {n} changes only {name}'s text ({} records): this game's own", t.records);
                    list[j].text_only = true;
                }
                Ok(t) => {
                    let other: Vec<String> = t.other_fields.iter().map(|(k, v)| format!("{k} {v}")).collect();
                    eprintln!(
                        "warning: plugins: {n} changes more of {name} than its text ({} of its {} records are not {name}'s; other fields changed: {}): an online server's game leaves it out",
                        t.not_the_masters,
                        t.records,
                        if other.is_empty() { "none".to_string() } else { other.join(", ") }
                    );
                }
                Err(e) => eprintln!("warning: plugins: {n} cannot be checked against {name}: {e}"),
            }
        }
    }
}

/// The file in a server's folder of the home naming the plugins a game loaded there last
/// (§26.16): a game joining that server starts with them, so it starts once.
pub const REMEMBERED: &str = "load-order.txt";
/// This run took its plugins from [`REMEMBERED`] (not started again by a server).
static REMEMBERED_START: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The plugins a game loaded last on the server whose folder is `dir`, if it noted them
/// and every name is a plugin's.
pub fn remembered(dir: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(dir.join(REMEMBERED)).ok()?;
    let names: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    (!names.is_empty() && names.len() <= MOST && names.iter().all(|n| valid_name(n))).then_some(names)
}

/// Note the plugins this game loads on the server whose folder is `dir` ([`REMEMBERED`]).
pub fn remember(dir: &Path, names: &[String]) -> Result<(), String> {
    let dest = dir.join(REMEMBERED);
    if remembered(dir).is_some_and(|l| l == names) {
        return Ok(());
    }
    fnv_install::guard_write(&dest, None).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = dir.join(format!("{REMEMBERED}.part"));
    std::fs::write(&part, names.join("\n") + "\n").map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, &dest).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Note that this run's plugins are the remembered ones (main).
pub fn set_remembered_start() {
    REMEMBERED_START.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// This run was started again by its server's plan (`--plugin-dir` given, not
/// remembered): a list that still differs is not fixed by starting again.
pub fn restarted() -> bool {
    plugin_dir().is_some() && !REMEMBERED_START.load(std::sync::atomic::Ordering::Relaxed)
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

    #[test]
    fn only_the_games_own_archives_are_official() {
        for n in ["Fallout - Meshes.bsa", "fallout - textures2.BSA", "Update.bsa", "DeadMoney - Main.bsa", "CaravanPack - Main.bsa", "OldWorldBlues - Sounds.bsa"] {
            assert!(is_official_archive(n), "{n}");
        }
        for n in ["LiveSample - Main.bsa", "NVA - Main.bsa", "Fallout.bsa", "DeadMoney.esm", "New Vegas Additions.esm", "Update.esm"] {
            assert!(!is_official_archive(n), "{n}");
        }
    }

    fn e(name: &str, size: u64, h: &str) -> Entry {
        Entry { name: name.into(), size, sha256: h.into(), ..Default::default() }
    }

    fn fp(name: &str, fingerprint: &str, types: &[&str]) -> Entry {
        Entry { fingerprint: fingerprint.into(), types: types.iter().map(|t| t.to_string()).collect(), ..e(name, 100, fingerprint) }
    }

    fn lang(name: &str, text_only: bool) -> Entry {
        Entry { text_only, ..e(name, 56, "11") }
    }

    #[test]
    fn a_master_in_another_language_is_the_same_by_its_fingerprint() {
        let ours = vec![fp("FalloutNV.esm", "f1", &["NPC_ 3 aa", "WEAP 2 bb"]), e("Mod.esp", 3, "cc")];
        let russian = vec![Entry { size: 999, sha256: "other bytes".into(), ..ours[0].clone() }, e("Mod.esp", 3, "cc")];
        assert_eq!(differs(&ours, &russian), None, "other bytes, the same fingerprint");
        let patched = vec![fp("FalloutNV.esm", "f2", &["NPC_ 3 aa", "WEAP 2 b0"]), e("Mod.esp", 3, "cc")];
        let why = differs(&ours, &patched).unwrap();
        assert!(why.contains("another version of FalloutNV.esm (its WEAP records differ)"), "{why}");
        let m = Manifest { plugins: ours.clone(), share_max: 0, ..Default::default() };
        assert!(matches!(plan(&m, &patched, |_| true, false), Plan::Refuse(w) if w.contains("its WEAP records differ")));
        assert_eq!(plan(&m, &russian, |_| false, false), Plan::Same);
    }

    #[test]
    fn a_language_plugin_that_changes_only_text_goes_after_the_servers_list() {
        let server_list = vec![fp("FalloutNV.esm", "f1", &[]), e("Mod.esp", 3, "cc")];
        let m = Manifest { plugins: server_list.clone(), share_max: 0, ..Default::default() };
        let middle = vec![server_list[0].clone(), lang("FalloutNV_lang.esp", true), server_list[1].clone()];
        assert_eq!(plan(&m, &middle, |_| false, false), Plan::Restart, "it would move Mod.esp's number");
        assert!(differs(&server_list, &middle).is_some());
        let after = vec![server_list[0].clone(), server_list[1].clone(), lang("FalloutNV_lang.esp", true)];
        assert_eq!(differs(&server_list, &after), None);
        assert_eq!(plan(&m, &after, |_| false, true), Plan::Same);
        let more = vec![server_list[0].clone(), server_list[1].clone(), lang("FalloutNV_lang.esp", false)];
        assert!(differs(&server_list, &more).unwrap().contains("turn off FalloutNV_lang.esp"));
        assert_eq!(plan(&m, &more, |_| false, false), Plan::Restart, "started again without it");
        assert_eq!(own_text(&more), (vec![], vec!["FalloutNV_lang.esp".to_string()]));
        assert_eq!(own_text(&after), (vec!["FalloutNV_lang.esp".to_string()], vec![]));
        let with_servers_own = Manifest { plugins: vec![server_list[0].clone(), lang("FalloutNV_lang.esp", true), server_list[1].clone()], share_max: 0, ..Default::default() };
        assert_eq!(plan(&with_servers_own, &server_list, |_| false, false), Plan::Same, "a server's own is not asked for");
    }

    fn masters() -> Vec<Entry> {
        vec![e("FalloutNV.esm", 100, "aa"), e("DeadMoney.esm", 40, "bb")]
    }

    fn server(extra: &[Entry]) -> Manifest {
        let mut plugins = masters();
        plugins.extend_from_slice(extra);
        Manifest { plugins, share_max: 256 << 20, ..Default::default() }
    }

    #[test]
    fn the_same_plugins_pass_whatever_the_case() {
        let ours = vec![e("FalloutNV.esm", 100, "aa"), e("Mod.esp", 3, "cc")];
        assert_eq!(differs(&ours, &[e("falloutnv.ESM", 100, "aa"), e("mod.esp", 3, "cc")]), None);
        assert_eq!(list_from_bytes(&to_bytes(&ours)), Some(ours.clone()));
        assert_eq!(list_from_bytes(b"not a list"), None);
        let m = Manifest { plugins: ours, share_max: 7, ..Default::default() };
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
        let at = |id: &str| home.join(CACHE_DIR).join(SERVERS).join(id);
        assert_eq!(server_dir(home, "127.0.0.1:47960"), at("127.0.0.1_47960"));
        assert_eq!(server_dir(home, "..\\..\\x"), at("_.._x"));
        assert_eq!(server_dir(home, ".."), at("server"));
        assert_eq!(server_dir(home, ""), at("server"));
        assert_eq!(http_base("1.2.3.4:47960", 47961).as_deref(), Some("http://1.2.3.4:47961"));
        assert_eq!(http_base("localhost", 47961).as_deref(), Some("http://localhost:47961"));
        assert_eq!(http_base("evil.com/x:1", 2), None);
        assert_eq!(http_base("1.2.3.4:47960", 0), None);
    }

    #[test]
    fn plugin_arguments_are_taken_out_for_the_servers() {
        let a: Vec<String> = ["--data", "D", "--plugins", "A.esm", "B.esp", "--play", "--plugin-dir", "X", "--plugins=C.esp", "--plugin-dir=Y", "--no-music"].map(String::from).to_vec();
        assert_eq!(without_plugin_args(&a), ["--data", "D", "--play", "--no-music"]);
    }

    #[test]
    fn the_last_servers_plugins_are_remembered_in_its_folder() {
        let dir = std::env::temp_dir().join(format!("nvf-plugin-remember-{}", std::process::id()));
        let names: Vec<String> = ["FalloutNV.esm", "New Vegas Additions.esm", "Mod.esp", "FalloutNV_lang.esp"].map(String::from).to_vec();
        assert_eq!(remembered(&dir), None);
        remember(&dir, &names).unwrap();
        assert_eq!(remembered(&dir), Some(names));
        std::fs::write(dir.join(REMEMBERED), "FalloutNV.esm\n..\\x.esp\n").unwrap();
        assert_eq!(remembered(&dir), None, "a name with a folder is not taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn asset(path: &str, size: u64, c: char) -> Asset {
        Asset { path: path.into(), size, sha256: c.to_string().repeat(64) }
    }

    #[test]
    fn a_packages_files_are_fetched_and_the_folder_loaded() {
        let mut m = server(&[]);
        m.assets = vec![asset("Sample.bsa", 10, 'a'), asset("meshes/x.nif", 5, 'b')];
        assert_eq!(plan_with(&m, &masters(), |_| false, |_| false, false, false), Plan::Fetch(vec![2, 3]), "counted on from the plugins");
        assert_eq!(plan_with(&m, &masters(), |_| false, |a| a.path == "Sample.bsa", false, false), Plan::Fetch(vec![3]));
        assert_eq!(plan_with(&m, &masters(), |_| false, |_| true, false, false), Plan::Restart, "all there: started again with the folder");
        assert_eq!(plan_with(&m, &masters(), |_| false, |_| true, true, false), Plan::Same);
        assert!(matches!(plan_with(&m, &masters(), |_| false, |_| true, false, true), Plan::Refuse(_)), "not twice");
        m.assets.push(asset("textures/big.dds", 300 << 20, 'c'));
        assert!(matches!(plan_with(&m, &masters(), |_| false, |_| false, false, false), Plan::Refuse(w) if w.contains("textures/big.dds (300.0 MB)")));
        m.assets = vec![asset("../x.nif", 5, 'd')];
        assert!(matches!(plan_with(&m, &masters(), |_| false, |_| false, false, false), Plan::Refuse(_)), "never a path out of the folder");
        assert_eq!(item(&server(&[]), 0).map(|i| i.0), Some("FalloutNV.esm".to_string()));
    }

    #[test]
    fn a_servers_folder_holds_links_to_the_fetched_files() {
        let dir = std::env::temp_dir().join(format!("nvf-plugin-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (blobs, view) = (dir.join("files"), dir.join("servers/x"));
        std::fs::create_dir_all(&blobs).unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        std::fs::write(blobs.join(&a), b"bsa").unwrap();
        std::fs::write(blobs.join(&b), b"plugin").unwrap();
        let mut m = server(&[Entry { sha256: b.clone(), ..e("Mod.esp", 6, "") }]);
        m.assets = vec![Asset { path: "meshes/x/a.nif".into(), size: 3, sha256: a.clone() }];
        let wanted = view_wanted(&m, |h, _| std::path::Path::new(&blobs.join(h)).exists());
        assert_eq!(wanted, [(a.clone(), "meshes/x/a.nif".to_string()), (b.clone(), "Mod.esp".to_string())]);
        std::fs::create_dir_all(&view).unwrap();
        std::fs::write(view.join("Old.esp"), b"old").unwrap();
        std::fs::write(view.join(REMEMBERED), "FalloutNV.esm\n").unwrap();
        assert!(build_view(&view, &blobs, &wanted).unwrap());
        assert_eq!(std::fs::read(view.join("meshes/x/a.nif")).unwrap(), b"bsa");
        assert_eq!(std::fs::read(view.join("Mod.esp")).unwrap(), b"plugin");
        assert!(!view.join("Old.esp").exists() && view.join(REMEMBERED).exists());
        assert!(!build_view(&view, &blobs, &wanted).unwrap(), "nothing changed the second time");
        assert_eq!(view_list_from_text(&std::fs::read_to_string(view.join(VIEW_LIST)).unwrap()), wanted);
        let _ = std::fs::remove_dir_all(&dir);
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
