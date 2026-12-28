//! The texts an online server's own pages show, in each player's language
//! (docs/design/online-server.md §26.59; the bank's terminals are the first to use them,
//! other server pages may use the same files).
//!
//! - **Files**: `server/lang/<language>.toml` (beside `server/server.toml`, §26.166; with the
//!   older `server.toml` beside the game, its `server/lang`), one per language
//!   (`en`, `ru`, ...: the id the player's game chose, `fnv_util::words::language`). Keys are
//!   dotted (`bank.deposited`, a table `[bank]` with `deposited = "..."`), values text with
//!   `{name}` places the server fills. The ones this build ships (tools/online/server/lang) are
//!   written there at the server's start when absent; a file there is never overwritten
//!   (the owner's edits stay), and a key it lacks comes from the build's own copy of that
//!   language. Without a server.toml the build's own copies serve.
//! - **Choosing**: each player's game says its language with its log-in
//!   (`repl::Account::LogIn`'s `lang`); the server keeps it by session
//!   (`OnlineState::langs`). A key missing in that language is shown in English, then as the
//!   key itself; the log warns once for each such key.
//! - **Again**: the console's `lang reload` reads the files again.
//!
//! Log: `lang: ...`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The language a text missing in the player's comes from.
pub const ENGLISH: &str = "en";

/// The languages this build ships, as written to the server's folder.
const SHIPPED: &[(&str, &str)] = &[("en", include_str!("../../../../../tools/online/server/lang/en.toml")), ("ru", include_str!("../../../../../tools/online/server/lang/ru.toml"))];

/// Every language's texts by key.
#[derive(Default)]
struct Langs {
    dir: Option<PathBuf>,
    tables: BTreeMap<String, BTreeMap<String, String>>,
    warned: BTreeSet<String>,
}

static LANGS: Mutex<Option<Langs>> = Mutex::new(None);

/// A file's texts by dotted key (strings only; `name`, the language's own name, kept too).
pub(crate) fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    fn walk(prefix: &str, t: &toml::Table, out: &mut BTreeMap<String, String>) -> Result<(), String> {
        for (k, v) in t {
            let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            match v {
                toml::Value::String(s) => {
                    out.insert(key, s.clone());
                }
                toml::Value::Table(t) => walk(&key, t, out)?,
                other => return Err(format!("{key}: text wanted, not {}", other.type_str())),
            }
        }
        Ok(())
    }
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string().trim().to_string())?;
    let mut out = BTreeMap::new();
    walk("", &table, &mut out)?;
    Ok(out)
}

/// A language id as the server keys it: lower case, its region left out (`pt-BR` → `pt`).
pub fn normal(lang: &str) -> String {
    let l = lang.trim().to_ascii_lowercase();
    let l = l.split(['-', '_']).next().unwrap_or("");
    if l.is_empty() || !l.chars().all(|c| c.is_ascii_alphanumeric()) {
        ENGLISH.to_string()
    } else {
        l.to_string()
    }
}

/// Read the languages: the build's own, then `dir`'s files over them (the build's written
/// there first when absent). Lines for the log.
fn read(dir: Option<&Path>) -> (Langs, Vec<String>) {
    let mut log = Vec::new();
    let mut tables = BTreeMap::new();
    for (id, text) in SHIPPED {
        match parse(text) {
            Ok(t) => {
                tables.insert((*id).to_string(), t);
            }
            Err(e) => log.push(format!("lang: the build's {id}.toml: {e}")),
        }
    }
    if let Some(dir) = dir {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log.push(format!("lang: {} cannot be made: {e}", dir.display()));
        }
        for (id, text) in SHIPPED {
            let path = dir.join(format!("{id}.toml"));
            if !path.exists() {
                match std::fs::write(&path, text) {
                    Ok(()) => log.push(format!("lang: wrote {}", path.display())),
                    Err(e) => log.push(format!("lang: {} cannot be written: {e}", path.display())),
                }
            }
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml"))).collect();
        files.sort();
        for path in files {
            let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(normal) else { continue };
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
                Ok(t) => {
                    let n = t.len();
                    tables.entry(id.clone()).or_default().extend(t);
                    log.push(format!("lang: {id}: {n} texts from {}", path.display()));
                }
                Err(e) => log.push(format!("lang: {} not read, the build's texts serve: {e}", path.display())),
            }
        }
    }
    (Langs { dir: dir.map(Path::to_path_buf), tables, warned: BTreeSet::new() }, log)
}

/// Read the languages from `dir` (module notes; `None`: the build's own only). Lines for
/// the log.
pub fn load(dir: Option<&Path>) -> Vec<String> {
    let (langs, log) = read(dir);
    *LANGS.lock().unwrap_or_else(|p| p.into_inner()) = Some(langs);
    log
}

/// Read the files again (`lang reload`): what was read.
pub fn reload() -> Vec<String> {
    let dir = LANGS.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|l| l.dir.clone());
    let mut log = load(dir.as_deref());
    let langs = LANGS.lock().unwrap_or_else(|p| p.into_inner());
    let ids: Vec<&str> = langs.as_ref().map(|l| l.tables.keys().map(String::as_str).collect()).unwrap_or_default();
    log.push(format!("lang: languages {}", ids.join(", ")));
    log
}

/// The text of `key` in `lang` (module notes), its places filled from `with`; `None` when
/// neither `lang` nor English has it.
pub fn find(lang: &str, key: &str, with: &[(&str, &dyn Display)]) -> Option<String> {
    let mut g = LANGS.lock().unwrap_or_else(|p| p.into_inner());
    let langs = g.get_or_insert_with(|| read(None).0);
    let of = |l: &str| langs.tables.get(l).and_then(|t| t.get(key));
    let text = of(lang).or_else(|| of(ENGLISH))?;
    Some(fnv_util::words::fill(text, with))
}

/// The text of `key` in `lang`, its places filled from `with`: English when `lang` lacks
/// it, the key itself when English does too (the log says so once for each key).
pub fn text(lang: &str, key: &str, with: &[(&str, &dyn Display)]) -> String {
    {
        let mut g = LANGS.lock().unwrap_or_else(|p| p.into_inner());
        let langs = g.get_or_insert_with(|| read(None).0);
        let missing = !langs.tables.get(lang).is_some_and(|t| t.contains_key(key));
        if missing && langs.warned.insert(format!("{lang}:{key}")) {
            bevy::log::warn!("lang: no text {key:?} in {lang:?}: {}", if langs.tables.get(ENGLISH).is_some_and(|t| t.contains_key(key)) { "English shown" } else { "the key shown" });
        }
    }
    find(lang, key, with).unwrap_or_else(|| key.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shipped_language_has_every_english_key() {
        let en = parse(SHIPPED[0].1).unwrap();
        for (id, text) in SHIPPED {
            let t = parse(text).unwrap();
            let lacks: Vec<&String> = en.keys().filter(|k| !t.contains_key(*k)).collect();
            assert!(lacks.is_empty(), "{id} lacks {lacks:?}");
            for (k, v) in &t {
                for place in ["{name}", "{balance}", "{held}", "{max}", "{credit}", "{fee}", "{why}", "{n}", "{amount}", "{wanted}", "{min}", "{delta}", "{kind}", "{left}", "{total}", "{stacks}", "{weight}", "{price}", "{upkeep}", "{days}", "{owner}", "{names}", "{caps}", "{periods}", "{player}", "{count}", "{seconds}", "{bank}", "{faction}", "{here}", "{need}", "{minutes}"] {
                    if en.get(k).is_some_and(|e| e.contains(place)) {
                        assert!(v.contains(place), "{id} {k} lacks {place}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_folder_gets_the_shipped_files_keeps_its_own_and_falls_back() {
        let dir = std::env::temp_dir().join(format!("nvf-lang-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ru.toml"), "[bank]\ndeposited = \"Положено {credit}\"\n").unwrap();
        std::fs::write(dir.join("de.toml"), "[bank]\nback = \"Zurück\"\n").unwrap();
        let (langs, _) = read(Some(&dir));
        assert!(dir.join("en.toml").exists());
        assert_eq!(std::fs::read_to_string(dir.join("ru.toml")).unwrap(), "[bank]\ndeposited = \"Положено {credit}\"\n", "the owner's file kept");
        assert_eq!(langs.tables["ru"]["bank.deposited"], "Положено {credit}");
        assert_eq!(langs.tables["ru"]["bank.back"], "Назад", "a key the file lacks from the build's copy");
        assert_eq!(langs.tables["de"]["bank.back"], "Zurück");
        assert!(!langs.tables["de"].contains_key("bank.closed"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((normal("pt-BR"), normal(""), normal("RU"), normal("../x")), ("pt".to_string(), "en".to_string(), "ru".to_string(), "en".to_string()));
        assert_eq!(fnv_util::words::fill("{a} of {b}", &[("a", &1), ("b", &"x")]), "1 of x");
    }
}
