//! An online server's settings file (`--server-config <file>`, docs/design/online-server.md
//! §26): the server's options as `key = value` lines, read before the command line is
//! parsed and added to it as the options they name. What the command line says itself
//! wins. The template, with every key and what it does: `tools/online/server.ini`.
//!
//! - `#` and `;` start a comment line; `[section]` lines are only headings.
//! - A key is an option's name without its dashes (`max-players`, `timescale`); `port` is
//!   `--host`'s. Only the keys in [`KEYS`] are taken; another is an error, so a typo is
//!   not silently ignored.
//! - A switch (`predict`) is on with `true`, `on`, `yes` or `1`, off with
//!   `false`, `off`, `no`, `0` or nothing.
//! - A file's path (`keep-quests`, `spawn-points`…) is relative to the settings file's
//!   folder; `plugins` is a list split at spaces or commas, a name with spaces in double
//!   quotes (`"New Vegas Additions.esm"`); an empty value is left out.

use std::path::{Path, PathBuf};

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
    ("cell", "--cell", Kind::Value),
    ("hour", "--hour", Kind::Value),
    ("timescale", "--timescale", Kind::Value),
    ("pvp", "--pvp", Kind::Value),
    ("nametag-range", "--nametag-range", Kind::Value),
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
    ("predict", "--predict", Kind::Switch),
    ("tick-hz", "--tick-hz", Kind::Value),
    ("admins", "--admins", Kind::List),
    ("hardcore", "--hardcore", Kind::Switch),
    ("xp-multiplier", "--xp-multiplier", Kind::Value),
    ("npc-health", "--npc-health", Kind::Value),
    ("npc-damage", "--npc-damage", Kind::Value),
    ("npc-hours", "--respawn-npc-hours", Kind::Value),
    ("container-hours", "--respawn-container-hours", Kind::Value),
    ("lock-hours", "--respawn-lock-hours", Kind::Value),
    ("see-distance", "--respawn-see-distance", Kind::Value),
    ("zone-level", "--zone-level", Kind::Value),
    ("items", "--respawn-items", Kind::Value),
    ("item-hours", "--respawn-item-hours", Kind::Value),
    ("dropped-minutes", "--respawn-dropped-minutes", Kind::Value),
    ("corpse-cleanup-hours", "--respawn-corpse-hours", Kind::Value),
    ("unique", "--respawn-unique", Kind::Value),
    ("unique-hours", "--respawn-unique-hours", Kind::Value),
    ("events", "--events", Kind::File),
    ("loot", "--loot", Kind::File),
    ("vendors", "--vendors", Kind::File),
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

/// The options `text` (a settings file in `dir`) adds to `args`: those `args` does not
/// give itself. An unknown key or a switch that is neither on nor off is an error, with
/// its line number.
pub fn options(text: &str, dir: &Path, args: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || (line.starts_with('[') && line.ends_with(']')) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {}: expected key = value, got {line:?}", n + 1));
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let Some(&(_, flag, kind)) = KEYS.iter().find(|(k, ..)| *k == key) else {
            let known: Vec<&str> = KEYS.iter().map(|(k, ..)| *k).collect();
            return Err(format!("line {}: unknown key {key:?} (known: {})", n + 1, known.join(", ")));
        };
        if given(args, flag) || given(&out, flag) {
            continue;
        }
        match kind {
            Kind::Switch => match switch(value) {
                Some(true) => out.push(flag.to_string()),
                Some(false) => {}
                None => return Err(format!("line {}: {key} is on or off, got {value:?}", n + 1)),
            },
            _ if value.is_empty() => {}
            Kind::Value => out.extend([flag.to_string(), value.to_string()]),
            Kind::File => {
                let p = Path::new(value);
                let p = if p.is_absolute() { p.to_path_buf() } else { dir.join(p) };
                out.extend([flag.to_string(), p.display().to_string()]);
            }
            Kind::List => {
                out.push(flag.to_string());
                out.extend(list(value).map_err(|e| format!("line {}: {key}: {e}", n + 1))?);
            }
        }
    }
    Ok(out)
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

/// The command line with the options of the settings file it names added (module notes);
/// unchanged without one. A file that cannot be read or has an error ends the run, said
/// on the console.
pub fn with_server_config(mut args: Vec<String>) -> Vec<String> {
    let Some(path) = named(&args) else { return args };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("server: the settings file {} cannot be read: {e}", path.display());
            std::process::exit(2);
        }
    };
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    match options(&text, &dir, &args) {
        Ok(more) => {
            eprintln!("server: settings from {}: {}", path.display(), if more.is_empty() { "none over the command line".to_string() } else { more.join(" ") });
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

    #[test]
    fn a_settings_file_adds_what_the_command_line_does_not_give() {
        let text = "[server]\n# a comment\nport = 47961\nmax-players = 40\ntimescale = 30\npredict = on\nplugins = FalloutNV.esm, DeadMoney.esm\nkeep-quests = server/keep-quests.txt\nsafe-zones =\n";
        let dir = Path::new("C:/srv");
        let got = options(text, dir, &line(&["--server", "--max-players", "10"])).unwrap();
        let keep = dir.join("server/keep-quests.txt").display().to_string();
        assert_eq!(got, ["--host", "47961", "--timescale", "30", "--predict", "--plugins", "FalloutNV.esm", "DeadMoney.esm", "--keep-quests", &keep]);
    }

    #[test]
    fn a_plugin_name_with_spaces_is_in_quotes() {
        assert_eq!(list("FalloutNV.esm \"New Vegas Additions.esm\", Mod.esp").unwrap(), ["FalloutNV.esm", "New Vegas Additions.esm", "Mod.esp"]);
        assert_eq!(list("\"a, b.esp\"").unwrap(), ["a, b.esp"]);
        assert!(list("\"open.esp").is_err());
        assert!(list("mi\"d.esp").is_err());
        let got = options("plugins = FalloutNV.esm \"New Vegas Additions.esm\"\n", Path::new("."), &line(&[])).unwrap();
        assert_eq!(got, ["--plugins", "FalloutNV.esm", "New Vegas Additions.esm"]);
    }

    #[test]
    fn an_unknown_key_or_a_bad_switch_is_an_error_with_its_line() {
        assert!(options("prot = 1\n", Path::new("."), &line(&[])).unwrap_err().starts_with("line 1: unknown key \"prot\""));
        assert!(options("\npredict = maybe\n", Path::new("."), &line(&[])).unwrap_err().starts_with("line 2:"));
    }

    #[test]
    fn the_file_is_named_either_way() {
        assert_eq!(named(&line(&["--server-config", "a.ini"])), Some(PathBuf::from("a.ini")));
        assert_eq!(named(&line(&["--server-config=b.ini"])), Some(PathBuf::from("b.ini")));
        assert_eq!(named(&line(&["--server"])), None);
    }

    #[test]
    fn the_npc_multipliers_are_values() {
        let got = options("npc-health = 2\nnpc-damage = 1.5\n", Path::new("."), &line(&["--npc-damage", "3"])).unwrap();
        assert_eq!(got, ["--npc-health", "2"], "the command line's npc-damage wins");
        let template = options(include_str!("../../../tools/online/server.ini"), Path::new("."), &line(&[])).unwrap();
        assert!(template.windows(2).any(|w| w == ["--npc-health", "1"]) && template.windows(2).any(|w| w == ["--npc-damage", "1"]), "the template names both at 1");
    }

    #[test]
    fn the_template_reads_without_error() {
        let text = include_str!("../../../tools/online/server.ini");
        assert!(options(text, Path::new("."), &line(&[])).is_ok());
    }
}
