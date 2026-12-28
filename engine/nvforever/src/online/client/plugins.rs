//! The player's game's side of [`crate::online::plugins`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::plugins::*;
use std::path::{Path, PathBuf};

/// The files by hash, in [`CACHE_DIR`].
pub const BLOBS: &str = "files";

/// The most other files a manifest may name.
pub const ASSETS_MOST: usize = 200_000;

pub fn manifest_from_bytes(b: &[u8]) -> Option<Manifest> {
    serde_json::from_slice::<Manifest>(b).ok().filter(|m| m.plugins.len() <= MOST && !m.plugins.is_empty() && m.assets.len() <= ASSETS_MOST)
}

/// What this run took of its game's language plugins, for the log (it is laid over the
/// server's plugins before the log is up).
static OWN_TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The line said of this game's own text ([`own_languages`]), if it had any.
pub fn own_text_line() -> Option<&'static str> {
    OWN_TEXT.get().map(String::as_str)
}

/// The language plugins of the game's masters in `list`, from the player's mods folders
/// `mods` or its `data`: looked for at each start, so a game whose language was changed
/// since it last played on the server is read in the new one (§26.287).
pub fn own_languages(data: &Path, mods: &[PathBuf], list: &[String]) -> Vec<fnv_esm::Plugin> {
    let mut out = Vec::new();
    for master in list.iter().filter(|n| is_official(n)) {
        let name = format!("{}_lang.esp", master.rsplit_once('.').map_or(master.as_str(), |(stem, _)| stem));
        let path = fnv_install::plugins::plugin_path_in(data, mods, &name);
        if !path.is_file() {
            continue;
        }
        match fnv_esm::Plugin::open(&path) {
            Ok(mut p) => {
                p.name = name;
                out.push(p);
            }
            Err(e) => eprintln!("warning: plugins: {name} cannot be read: {e}"),
        }
    }
    out
}

/// Lay the text of `langs` over the plugins this run loads (`fnv_esm::text_overlay`), and say
/// what it did.
pub fn take_own_text(plugins: &mut [fnv_esm::Plugin], langs: &[fnv_esm::Plugin]) {
    let started = std::time::Instant::now();
    let did = fnv_esm::text_overlay::overlay(plugins, langs);
    let line = format!(
        "this game's own text from {} ({} fields of {} records, {} string settings; {} with a plugin's own words kept, {} records not used) in {:.2} s",
        did.languages.join(", "),
        did.fields,
        did.records,
        did.settings,
        did.own_words,
        did.skipped,
        started.elapsed().as_secs_f64()
    );
    eprintln!("setup: {line}");
    let _ = OWN_TEXT.set(line);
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
        let with_servers_own = Manifest { plugins: vec![server_list[0].clone(), lang("FalloutNV_lang.esp", true), server_list[1].clone()], share_max: 0, ..Default::default() };
        assert_eq!(plan(&with_servers_own, &server_list, |_| false, false), Plan::Same, "a server's own is not asked for");
    }

    #[test]
    fn the_masters_language_plugins_are_found_at_each_start() {
        let dir = std::env::temp_dir().join(format!("nvf-own-languages-{}", std::process::id()));
        let (data, mods) = (dir.join("Data"), dir.join("mods"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&mods).unwrap();
        // A plugin of a header alone.
        let mut esp = b"TES4".to_vec();
        for n in [18u32, 0, 0, 0, 15] {
            esp.extend_from_slice(&n.to_le_bytes());
        }
        esp.extend_from_slice(b"HEDR\x0C\0");
        esp.extend_from_slice(&[0; 12]);
        let list: Vec<String> = ["FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm", "Mod.esp"].map(String::from).to_vec();
        let names = |mods: &[PathBuf]| own_languages(&data, mods, &list).into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert!(names(&[]).is_empty(), "an English game");
        std::fs::write(data.join("falloutnv_lang.esp"), &esp).unwrap();
        std::fs::write(data.join("Mod_lang.esp"), &esp).unwrap();
        std::fs::write(data.join("DeadMoney_lang.esp"), b"broken").unwrap();
        std::fs::write(mods.join("HonestHearts_lang.esp"), &esp).unwrap();
        assert_eq!(names(&[]), ["FalloutNV_lang.esp"], "the masters' own only, a broken one left out");
        assert_eq!(names(std::slice::from_ref(&mods)), ["FalloutNV_lang.esp", "HonestHearts_lang.esp"]);
        std::fs::remove_dir_all(&dir).unwrap();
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
        let m = nvf_net::repl::Account::Answer { name: String::new(), why: why.clone() };
        assert_eq!(nvf_net::repl::unpack_account(&nvf_net::repl::pack_account(&m)), Some(m));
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
