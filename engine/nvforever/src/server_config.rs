//! An online server's settings file (`--server-config <file>`, docs/design/online-server.md
//! §26, §26.58): `server.toml`, the server's options as TOML keys, read before the command
//! line is parsed and added to it as the options they name. What the command line says
//! itself wins. The template, with every key and what it does: `tools/online/server/server.toml`.
//!
//! - `[section]` tables are only headings; a key is an option's name without its dashes
//!   (`max-players`, `timescale`); `port` is `--host`'s. Only the keys in [`KEYS`] are
//!   taken; another is an error, so a typo is not silently ignored.
//! - A value is a string, a number or `true`/`false`. A switch (`predict`) is on with
//!   `true`, `"on"`, `"yes"` or `1`, off with `false`, `"off"`, `"no"`, `0` or `""`.
//! - A file's path (`keep-quests`, `spawn-points`…) is relative to the settings file's
//!   folder; `plugins` and `admins` are lists: an array of names, or one string split at
//!   spaces or commas with a name with spaces in double quotes; an empty value is left out.
//! - `[bank]` is the bank's settings (§26.59, `online::bank::KEYS`), not options.
//! - `[party]` is the parties' settings (§26.84, `online::party::KEYS`), not options.
//! - `[faction]` is the players' factions' settings (§26.123, `online::factions::KEYS`),
//!   not options.
//! - `[gate]` is the rates of the messages a player may send (§26.180,
//!   `online::server::gate::settings_from`), not options.
//! - Each of those three may instead hold only `file = '<path>'`: its keys are then that
//!   file's (§26.166, [`own_keys`]).
//! - `[settings]` is the server's rules of the settings page (§26.163): a row's key as
//!   `NVForever.ini` names it (`tweak-run-ap-cost = 0.5`), one of
//!   `nvf_settings_layout::online::SERVER`; not options.
//!
//! The server's other settings files (`events`, `loot`, `vendors`) are TOML too, read by
//! [`read_toml`]. A file of the builds before online stage 9 (`server.ini`, `*.txt`) is
//! converted once by [`crate::config_migration`].

use std::path::{Path, PathBuf};

/// One value of a settings file: a string, a number or a switch as its text (`on`/`off`
/// for `true`/`false`), or an array's items.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    One(String),
    Many(Vec<String>),
}

impl Val {
    /// One value's text; an array is an error naming `what`.
    pub fn one(&self, what: &str) -> Result<&str, String> {
        match self {
            Val::One(s) => Ok(s),
            Val::Many(_) => Err(format!("{what} is one value, not a list")),
        }
    }

    /// The items: an array's, or a string's split by `split`.
    pub fn items(&self, split: impl Fn(&str) -> Result<Vec<String>, String>) -> Result<Vec<String>, String> {
        match self {
            Val::One(s) => split(s),
            Val::Many(v) => Ok(v.iter().filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string()).collect()),
        }
    }
}

/// A table of a settings file: its name (`""` for the keys before the first table) and its
/// keys in the file's order.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub name: String,
    pub keys: Vec<(String, Val)>,
}

fn scalar(v: &toml::Value, what: &str) -> Result<String, String> {
    match v {
        toml::Value::String(s) => Ok(s.clone()),
        toml::Value::Integer(i) => Ok(i.to_string()),
        toml::Value::Float(f) => Ok(f.to_string()),
        toml::Value::Boolean(b) => Ok(if *b { "on" } else { "off" }.into()),
        _ => Err(format!("{what} is a string, a number or true/false")),
    }
}

/// A settings file's tables (module notes), in the file's order; an error says where.
pub fn read_toml(text: &str) -> Result<Vec<Section>, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string().trim().to_string())?;
    let mut top = Section { name: String::new(), keys: Vec::new() };
    let mut out = Vec::new();
    for (k, v) in table {
        match v {
            toml::Value::Table(t) => {
                let mut s = Section { name: k.clone(), keys: Vec::new() };
                for (key, v) in t {
                    let what = format!("[{k}] {key}");
                    let val = match &v {
                        toml::Value::Array(a) => Val::Many(a.iter().map(|x| scalar(x, &what)).collect::<Result<_, _>>()?),
                        toml::Value::Table(_) => return Err(format!("{what}: a table inside a table is not taken")),
                        x => Val::One(scalar(x, &what)?),
                    };
                    s.keys.push((key.to_ascii_lowercase(), val));
                }
                out.push(s);
            }
            toml::Value::Array(a) => top.keys.push((k.to_ascii_lowercase(), Val::Many(a.iter().map(|x| scalar(x, &k)).collect::<Result<_, _>>()?))),
            x => top.keys.push((k.to_ascii_lowercase(), Val::One(scalar(&x, &k)?))),
        }
    }
    if !top.keys.is_empty() {
        out.insert(0, top);
    }
    Ok(out)
}

/// How a key's value becomes options.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// `--flag <value>`.
    Value,
    /// `--flag` when on.
    Switch,
    /// `--flag <path>`, relative to the file's folder.
    File,
    /// `--flag <a> <b> …`.
    List,
}

/// The tables that are another part's settings, not options (module notes).
const OWN_SECTIONS: [&str; 5] = ["bank", "party", "faction", "settings", "gate"];

/// The keys taken: (key, option, kind).
const KEYS: &[(&str, &str, Kind)] = &[
    ("data", "--data", Kind::File),
    ("plugins", "--plugins", Kind::List),
    ("port", "--host", Kind::Value),
    ("max-players", "--max-players", Kind::Value),
    ("players-per-address", "--players-per-address", Kind::Value),
    ("login-seconds", "--login-seconds", Kind::Value),
    ("state-queue-kb", "--state-queue-kb", Kind::Value),
    ("ops-queue-kb", "--ops-queue-kb", Kind::Value),
    ("bulk-queue-kb", "--bulk-queue-kb", Kind::Value),
    ("plugin-share-mb", "--plugin-share-mb", Kind::Value),
    ("http-port", "--http-port", Kind::Value),
    ("update-key", "--update-key", Kind::Value),
    ("update-warn-seconds", "--update-warn-seconds", Kind::Value),
    ("cell", "--cell", Kind::Value),
    ("hour", "--hour", Kind::Value),
    ("timescale", "--timescale", Kind::Value),
    ("pvp", "--pvp", Kind::Value),
    ("nametag-range", "--nametag-range", Kind::Value),
    ("still-things", "--still-things", Kind::Value),
    ("voice", "--voice", Kind::Value),
    ("voice-range", "--voice-range", Kind::Value),
    ("unlock", "--unlock", Kind::Value),
    ("server-quests", "--server-quests", Kind::Value),
    ("keep-quests", "--keep-quests", Kind::File),
    ("personal-quests", "--personal-quests", Kind::File),
    ("spawn-points", "--spawn-points", Kind::File),
    ("first-join", "--first-join", Kind::File),
    ("start-kit", "--start-kit", Kind::File),
    ("safe-zones", "--safe-zones", Kind::File),
    ("snapshot-minutes", "--snapshot-minutes", Kind::Value),
    ("corpse-minutes", "--corpse-minutes", Kind::Value),
    ("respawn-seconds", "--respawn-seconds", Kind::Value),
    ("offline-body-seconds", "--offline-body-seconds", Kind::Value),
    ("combat-timeout-seconds", "--combat-timeout-seconds", Kind::Value),
    ("predict", "--predict", Kind::Switch),
    ("tick-hz", "--tick-hz", Kind::Value),
    ("admins", "--admins", Kind::List),
    ("hardcore", "--hardcore", Kind::Switch),
    ("xp-multiplier", "--xp-multiplier", Kind::Value),
    ("quick-use-ap", "--quick-use-ap", Kind::Value),
    ("heal-cooldown-seconds", "--heal-cooldown-seconds", Kind::Value),
    ("npc-health", "--npc-health", Kind::Value),
    ("npc-damage", "--npc-damage", Kind::Value),
    ("npc-schedule", "--npc-schedule", Kind::Value),
    ("npc-hours", "--respawn-npc-hours", Kind::Value),
    ("container-hours", "--respawn-container-hours", Kind::Value),
    ("containers", "--respawn-containers", Kind::Value),
    ("zones", "--respawn-zones", Kind::Value),
    ("lock-hours", "--respawn-lock-hours", Kind::Value),
    ("see-distance", "--respawn-see-distance", Kind::Value),
    ("zone-level", "--zone-level", Kind::Value),
    ("items", "--respawn-items", Kind::Value),
    ("item-hours", "--respawn-item-hours", Kind::Value),
    ("dropped-minutes", "--respawn-dropped-minutes", Kind::Value),
    ("ash-minutes", "--respawn-ash-minutes", Kind::Value),
    ("corpse-cleanup-hours", "--respawn-corpse-hours", Kind::Value),
    ("unique", "--respawn-unique", Kind::Value),
    ("unique-hours", "--respawn-unique-hours", Kind::Value),
    ("events", "--events", Kind::File),
    ("captures", "--captures", Kind::File),
    ("housing", "--housing", Kind::File),
    ("building", "--building", Kind::File),
    ("loot", "--loot", Kind::File),
    ("vendors", "--vendors", Kind::File),
    ("scripts", "--scripts", Kind::File),
    ("lua-budget-ms", "--lua-budget-ms", Kind::Value),
    ("lua-call-ms", "--lua-call-ms", Kind::Value),
    ("lua-hook-ms", "--lua-hook-ms", Kind::Value),
    ("lua-memory-mb", "--lua-memory-mb", Kind::Value),
];

/// The settings file the command line names (`--server-config <file>` or
/// `--server-config=<file>`), if any.
fn named(args: &[String]) -> Option<PathBuf> {
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--server-config" {
            return it.next().map(PathBuf::from);
        }
        if let Some(p) = a.strip_prefix("--server-config=") {
            return Some(PathBuf::from(p));
        }
    }
    None
}

/// Whether the command line gives `flag` itself.
fn given(args: &[String], flag: &str) -> bool {
    args.iter().skip(1).any(|a| a.split('=').next() == Some(flag))
}

/// A switch's value: `Some(on)`, or `None` when it is not one.
fn switch(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" | "" => Some(false),
        _ => None,
    }
}

/// The options a settings file's `sections` (the file in `dir`) add to `args`: those `args`
/// does not give itself. An unknown key or a switch that is neither on nor off is an error
/// naming its key.
pub fn options(sections: &[Section], dir: &Path, args: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    // `[bank]` is the bank's own (`online::bank::settings_from`), `[party]` the parties'
    // (`online::party::settings_from`), `[faction]` the factions'
    // (`online::factions::settings_from`), `[settings]` the settings page's
    // (`nvf_play::online::settings::rows_from`): no options.
    for (key, val) in sections.iter().filter(|s| !OWN_SECTIONS.contains(&s.name.as_str())).flat_map(|s| s.keys.iter()) {
        let Some(&(_, flag, kind)) = KEYS.iter().find(|(k, ..)| k == key) else {
            let known: Vec<&str> = KEYS.iter().map(|(k, ..)| *k).collect();
            return Err(format!("unknown key {key:?} (known: {})", known.join(", ")));
        };
        if given(args, flag) || given(&out, flag) {
            continue;
        }
        if kind == Kind::List {
            let items = val.items(list).map_err(|e| format!("{key}: {e}"))?;
            if !items.is_empty() {
                out.push(flag.to_string());
                out.extend(items);
            }
            continue;
        }
        let value = val.one(key)?.trim();
        match kind {
            Kind::Switch => match switch(value) {
                Some(true) => out.push(flag.to_string()),
                Some(false) => {}
                None => return Err(format!("{key} is on or off, got {value:?}")),
            },
            _ if value.is_empty() => {}
            Kind::Value => out.extend([flag.to_string(), value.to_string()]),
            Kind::File => {
                let p = Path::new(value);
                let p = if p.is_absolute() { p.to_path_buf() } else { dir.join(p) };
                out.extend([flag.to_string(), p.display().to_string()]);
            }
            Kind::List => unreachable!("taken above"),
        }
    }
    Ok(out)
}

/// A list's items (as [`list`]), for the conversion of the old files.
pub(crate) fn list_items(value: &str) -> Result<Vec<String>, String> {
    list(value)
}

/// A list's items: split at spaces, tabs or commas, an item in double quotes taken whole
/// (spaces and commas in it).
fn list(value: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in value.chars() {
        match c {
            '"' => {
                if quoted || cur.is_empty() {
                    quoted = !quoted;
                    if !quoted {
                        out.push(std::mem::take(&mut cur));
                    }
                } else {
                    return Err("a quote in the middle of a name".into());
                }
            }
            ' ' | ',' | '\t' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if quoted {
        return Err("a name in quotes is not closed".into());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Ok(out.into_iter().filter(|s| !s.trim().is_empty()).collect())
}

/// The server's folder for a settings file in `dir` (online-server.md §26.166): `dir` itself
/// when it is a `server` folder (`server\server.toml`), else the `server` folder beside the
/// file (the older layout, `server.toml` beside the game, whose `lang` there is the game's).
fn server_folder(dir: &Path) -> PathBuf {
    if dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("server")) {
        dir.to_path_buf()
    } else {
        dir.join("server")
    }
}

/// A section's own settings (`[bank]`, `[party]`, `[faction]`; online-server.md §26.166):
/// its keys in the settings file, or, when it holds only `file = '<path>'`, that file's keys
/// (TOML, at its top; the path relative to the settings file's folder `dir`). Both at once is
/// an error, so a value is never read from two places.
fn own_keys(sections: &[Section], name: &str, dir: &Path) -> Result<Vec<(String, Val)>, String> {
    let keys: Vec<(String, Val)> = sections.iter().filter(|s| s.name == name).flat_map(|s| s.keys.iter().cloned()).collect();
    let Some(file) = keys.iter().find(|(k, _)| k == "file").map(|(_, v)| v.clone()) else { return Ok(keys) };
    if keys.len() > 1 {
        return Err(format!("[{name}] holds file = ... or its keys, not both"));
    }
    let file = file.one(&format!("[{name}] file"))?.trim().to_string();
    if file.is_empty() {
        return Ok(Vec::new());
    }
    let path = if Path::new(&file).is_absolute() { PathBuf::from(&file) } else { dir.join(&file) };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("[{name}] file {}: {e}", path.display()))?;
    file_keys(&text).map_err(|e| format!("[{name}] file {}: {e}", path.display()))
}

/// The keys at the top of a section's own file ([`own_keys`]); a table in it is an error.
fn file_keys(text: &str) -> Result<Vec<(String, Val)>, String> {
    let mut out = Vec::new();
    for s in read_toml(text)? {
        if !s.name.is_empty() {
            return Err(format!("[{}]: this file holds its keys at the top, with no [table]", s.name));
        }
        out.extend(s.keys);
    }
    Ok(out)
}

/// The command line with the options of the settings file it names added (module notes);
/// unchanged without one. A file of the builds before online stage 9 (`server.ini`, named
/// or beside the `server.toml` named) is converted first, once
/// ([`crate::config_migration`]). A file that cannot be read or has an error ends the run,
/// said on the console.
pub fn with_server_config(mut args: Vec<String>) -> Vec<String> {
    let Some(named) = named(&args) else { return args };
    let path = match crate::config_migration::server_file(&named) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("server: the settings file {}: {e}", named.display());
            std::process::exit(2);
        }
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("server: the settings file {} cannot be read: {e}", path.display());
            std::process::exit(2);
        }
    };
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    // The server's own pages' texts, beside it (online-server.md §26.59, §26.166).
    for line in crate::online::lang::load(Some(&server_folder(&dir).join("lang"))) {
        eprintln!("server: {line}");
    }
    let bank = |s: &[Section]| -> Result<(), String> {
        let keys = own_keys(s, "bank", &dir)?;
        let b = crate::online::bank::settings_from(&keys)?;
        eprintln!("server: the bank: {}", crate::online::bank::shown(&b));
        crate::online::bank::set_settings(b);
        Ok(())
    };
    let party = |s: &[Section]| -> Result<(), String> {
        let keys = own_keys(s, "party", &dir)?;
        let p = crate::online::party::settings_from(&keys)?;
        eprintln!("server: the parties: {}", crate::online::party::shown(&p));
        crate::online::party::set_settings(p);
        Ok(())
    };
    let faction = |s: &[Section]| -> Result<(), String> {
        let keys = own_keys(s, "faction", &dir)?;
        let f = crate::online::factions::settings_from(&keys)?;
        eprintln!("server: the factions: {}", crate::online::factions::shown(&f));
        crate::online::factions::set_settings(f);
        Ok(())
    };
    let gate = |s: &[Section]| -> Result<(), String> {
        let keys: Vec<(String, Val)> = s.iter().filter(|s| s.name == "gate").flat_map(|s| s.keys.iter().cloned()).collect();
        let r = crate::online::gate::settings_from(&keys)?;
        eprintln!("server: the gate: {}", crate::online::gate::shown(&r));
        crate::online::gate::set_settings(r);
        Ok(())
    };
    let settings = |s: &[Section]| -> Result<(), String> {
        let keys: Vec<(String, String)> = s.iter().filter(|s| s.name == "settings").flat_map(|s| s.keys.iter()).map(|(k, v)| Ok((k.clone(), v.one(k)?.to_string()))).collect::<Result<_, String>>()?;
        let rows = nvf_play::online::settings::rows_from(&keys)?;
        eprintln!("server: the settings page's rules: {}", if rows.is_empty() { "the original's (none named)".to_string() } else { rows.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join(", ") });
        crate::online::set_server_settings(rows);
        Ok(())
    };
    match read_toml(&text).and_then(|s| bank(&s).and_then(|()| party(&s)).and_then(|()| faction(&s)).and_then(|()| settings(&s)).and_then(|()| gate(&s)).and_then(|()| options(&s, &dir, &args))) {
        Ok(more) => {
            // The update key is a secret: never in the log (§26.169).
            let shown: Vec<&str> = more.iter().enumerate().map(|(i, a)| if i > 0 && more[i - 1] == "--update-key" { "<hidden>" } else { a.as_str() }).collect();
            eprintln!("server: settings from {}: {}", path.display(), if shown.is_empty() { "none over the command line".to_string() } else { shown.join(" ") });
            args.extend(more);
            args
        }
        Err(e) => {
            eprintln!("server: the settings file {}: {e}", path.display());
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: &[&str]) -> Vec<String> {
        std::iter::once("nvforever").chain(a.iter().copied()).map(str::to_string).collect()
    }

    fn opts(text: &str, dir: &Path, args: &[String]) -> Result<Vec<String>, String> {
        options(&read_toml(text)?, dir, args)
    }

    #[test]
    fn a_settings_file_adds_what_the_command_line_does_not_give() {
        let text = "[server]\n# a comment\nport = 47961\nmax-players = 40\ntimescale = 30\npredict = \"on\"\nplugins = [\"FalloutNV.esm\", \"DeadMoney.esm\"]\nkeep-quests = \"server/keep-quests.txt\"\nsafe-zones = \"\"\n";
        let dir = Path::new("C:/srv");
        let got = opts(text, dir, &line(&["--server", "--max-players", "10"])).unwrap();
        let keep = dir.join("server/keep-quests.txt").display().to_string();
        assert_eq!(got, ["--host", "47961", "--timescale", "30", "--predict", "--plugins", "FalloutNV.esm", "DeadMoney.esm", "--keep-quests", &keep]);
    }

    #[test]
    fn a_plugin_name_with_spaces_is_in_quotes() {
        assert_eq!(list("FalloutNV.esm \"New Vegas Additions.esm\", Mod.esp").unwrap(), ["FalloutNV.esm", "New Vegas Additions.esm", "Mod.esp"]);
        assert_eq!(list("\"a, b.esp\"").unwrap(), ["a, b.esp"]);
        assert!(list("\"open.esp").is_err());
        assert!(list("mi\"d.esp").is_err());
        let got = opts("plugins = 'FalloutNV.esm \"New Vegas Additions.esm\"'\n", Path::new("."), &line(&[])).unwrap();
        assert_eq!(got, ["--plugins", "FalloutNV.esm", "New Vegas Additions.esm"]);
        let got = opts("plugins = [\"FalloutNV.esm\", \"New Vegas Additions.esm\"]\n", Path::new("."), &line(&[])).unwrap();
        assert_eq!(got, ["--plugins", "FalloutNV.esm", "New Vegas Additions.esm"]);
    }

    #[test]
    fn an_unknown_key_or_a_bad_switch_is_an_error_naming_it() {
        assert!(opts("prot = 1\n", Path::new("."), &line(&[])).unwrap_err().starts_with("unknown key \"prot\""));
        assert!(opts("[x]\npredict = \"maybe\"\n", Path::new("."), &line(&[])).unwrap_err().starts_with("predict is on or off"));
        assert!(opts("port = [1, 2]\n", Path::new("."), &line(&[])).is_err());
        assert!(opts("port = \n", Path::new("."), &line(&[])).is_err(), "not TOML");
    }

    #[test]
    fn switches_take_true_and_false() {
        assert_eq!(opts("predict = true\nhardcore = false\n", Path::new("."), &line(&[])).unwrap(), ["--predict"]);
    }

    #[test]
    fn the_file_is_named_either_way() {
        assert_eq!(named(&line(&["--server-config", "a.toml"])), Some(PathBuf::from("a.toml")));
        assert_eq!(named(&line(&["--server-config=b.toml"])), Some(PathBuf::from("b.toml")));
        assert_eq!(named(&line(&["--server"])), None);
    }

    #[test]
    fn the_npc_multipliers_are_values() {
        let got = opts("npc-health = 2\nnpc-damage = 1.5\n", Path::new("."), &line(&["--npc-damage", "3"])).unwrap();
        assert_eq!(got, ["--npc-health", "2"], "the command line's npc-damage wins");
        let template = opts(include_str!("../../../tools/online/server/server.toml"), Path::new("."), &line(&[])).unwrap();
        assert!(template.windows(2).any(|w| w == ["--npc-health", "1"]) && template.windows(2).any(|w| w == ["--npc-damage", "1"]), "the template names both at 1");
        assert!(template.windows(2).any(|w| w == ["--npc-schedule", "on"]), "the template keeps the routine");
        let hour = opts("npc-schedule = 22\n", Path::new("."), &line(&[])).unwrap();
        assert_eq!(hour, ["--npc-schedule", "22"], "an hour may be a number");
    }

    #[test]
    fn a_section_reads_its_own_file_or_its_keys_never_both() {
        let dir = std::env::temp_dir().join(format!("nvf-own-keys-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("economy")).unwrap();
        std::fs::write(dir.join("economy/bank.toml"), "# the bank\nwithdraw-fee = 3\n").unwrap();
        let s = read_toml("[bank]\nfile = 'economy/bank.toml'\n").unwrap();
        assert_eq!(own_keys(&s, "bank", &dir).unwrap(), [("withdraw-fee".to_string(), Val::One("3".into()))]);
        let s = read_toml("[bank]\nwithdraw-fee = 4\n").unwrap();
        assert_eq!(own_keys(&s, "bank", &dir).unwrap(), [("withdraw-fee".to_string(), Val::One("4".into()))]);
        assert!(own_keys(&read_toml("[bank]\nfile = 'economy/bank.toml'\nfee-min = 1\n").unwrap(), "bank", &dir).is_err());
        assert!(own_keys(&read_toml("[bank]\nfile = 'nowhere.toml'\n").unwrap(), "bank", &dir).unwrap_err().contains("nowhere.toml"));
        std::fs::write(dir.join("t.toml"), "[bank]\nfee-min = 1\n").unwrap();
        assert!(own_keys(&read_toml("[bank]\nfile = 't.toml'\n").unwrap(), "bank", &dir).is_err(), "no table in the file");
        assert!(own_keys(&read_toml("[party]\nmax-members = 4\n").unwrap(), "bank", &dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_server_folder_is_the_settings_files_own_or_beside_it() {
        assert_eq!(server_folder(Path::new("build/server")), Path::new("build/server"));
        assert_eq!(server_folder(Path::new("build")), Path::new("build/server"));
    }

    #[test]
    fn the_template_reads_without_error() {
        let text = include_str!("../../../tools/online/server/server.toml");
        assert!(opts(text, Path::new("."), &line(&[])).is_ok());
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server");
        let sections = read_toml(text).unwrap();
        let keys = own_keys(&sections, "bank", &dir).unwrap();
        assert_eq!(crate::online::bank::settings_from(&keys), Ok(crate::online::bank::Settings::default()), "the template's bank file is the defaults");
        let keys = own_keys(&sections, "party", &dir).unwrap();
        assert_eq!(crate::online::party::settings_from(&keys), Ok(crate::online::party::Settings::default()), "the template's party file is the defaults");
        let keys = own_keys(&sections, "faction", &dir).unwrap();
        assert_eq!((keys.len(), crate::online::factions::settings_from(&keys)), (crate::online::factions::KEYS.len(), Ok(crate::online::factions::Settings::default())), "the template's [faction] names every key at its default");
        // `[gate]` names every row, each with the table's own numbers (commented or not).
        let keys: Vec<(String, Val)> = sections.iter().filter(|s| s.name == "gate").flat_map(|s| s.keys.iter().cloned()).collect();
        let rates = crate::online::gate::settings_from(&keys).unwrap();
        for r in crate::online::gate::LIMITED {
            assert!(text.contains(&format!("{} = [{}, {}]", crate::online::gate::key_of(&r), r.rate, r.burst)), "the template names {}", r.kind);
            assert!(rates.get(r.kind).is_none_or(|v| *v == (r.rate, r.burst)));
        }
    }
}
