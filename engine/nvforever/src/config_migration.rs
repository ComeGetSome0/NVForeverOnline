//! One-shot conversion of an online server's settings files of the builds before online
//! stage 9 (docs/design/online-server.md §26.58): `server.ini` → `server.toml`, and the
//! events, loot and vendors files (`*.txt`) → `*.toml`. Each value is kept as it was, the
//! comments too; the file read back as TOML must give exactly the keys and values the old
//! file gave, or nothing is written. The old file is renamed `<name>.bak` (never read
//! again). Done when the server starts with a file of the old kind, or with a `.toml` that
//! is missing while the old file lies beside it. **Goes** in the first release after the one
//! that carries stage 9, with `fnv_save::rename_migration`.

use crate::server_config::{read_toml, Section, Val};
use std::path::{Path, PathBuf};

/// Which settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Server,
    Events,
    Loot,
    Vendors,
}

/// The old files' extensions.
const OLD_SERVER_EXT: &str = "ini";
const OLD_DATA_EXT: &str = "txt";

/// The server's settings file to read for `named` (`--server-config`): its `.toml`,
/// converted first from the `.ini` of the same name when only that is there.
pub fn server_file(named: &Path) -> Result<PathBuf, String> {
    settle(named, Kind::Server)
}

/// An events, loot or vendors file to read for `named` (`--events` and the like): as
/// [`server_file`], from the `.txt` of the same name.
pub fn data_file(named: &Path, kind: Kind) -> Result<PathBuf, String> {
    settle(named, kind)
}

fn settle(named: &Path, kind: Kind) -> Result<PathBuf, String> {
    let old_ext = if kind == Kind::Server { OLD_SERVER_EXT } else { OLD_DATA_EXT };
    let is_old = named.extension().is_some_and(|e| e.eq_ignore_ascii_case(old_ext));
    let new = if is_old { named.with_extension("toml") } else { named.to_path_buf() };
    if new.exists() {
        if is_old {
            eprintln!("server: {} named; {} is read (the file was converted before)", named.display(), new.display());
        }
        return Ok(new);
    }
    let old = if is_old { named.to_path_buf() } else { named.with_extension(old_ext) };
    if old.is_file() {
        convert_file(&old, &new, kind)?;
    }
    Ok(new)
}

/// Convert `old` into `new` (module notes) and keep `old` as `<old>.bak`.
pub fn convert_file(old: &Path, new: &Path, kind: Kind) -> Result<(), String> {
    let text = std::fs::read_to_string(old).map_err(|e| format!("{}: {e}", old.display()))?;
    let name = old.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let out = convert(&text, kind, &name).map_err(|e| format!("{} could not be converted to TOML: {e}", old.display()))?;
    let mut tmp = new.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, &out).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, new).map_err(|e| format!("{}: {e}", new.display()))?;
    let bak = backup_name(old);
    std::fs::rename(old, &bak).map_err(|e| format!("{} converted to {}, but it could not be renamed {}: {e}", old.display(), new.display(), bak.display()))?;
    eprintln!("server: {} converted to {} (every value kept; the old file is {})", old.display(), new.display(), bak.display());
    Ok(())
}

/// `<old>.bak`, or `<old>.bak-2`… when that is taken.
fn backup_name(old: &Path) -> PathBuf {
    let with = |s: &str| {
        let mut p = old.as_os_str().to_os_string();
        p.push(s);
        PathBuf::from(p)
    };
    let first = with(".bak");
    if !first.exists() {
        return first;
    }
    (2..).map(|n| with(&format!(".bak-{n}"))).find(|p| !p.exists()).expect("a free name")
}

/// One line of an old file.
#[derive(Clone, Debug)]
enum Tok {
    Blank,
    Comment(String),
    Table(String, Option<String>),
    Key { key: String, raw: String, comment: Option<String> },
    /// A loot file's item line.
    Item(String, Option<String>),
}

/// The old files' lines, as their readers took them.
fn lex(text: &str, kind: Kind) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let at = |e: String| format!("line {}: {e}", n + 1);
        let t = raw.trim();
        if t.is_empty() {
            out.push(Tok::Blank);
            continue;
        }
        if let Some(c) = t.strip_prefix('#').or_else(|| t.strip_prefix(';')) {
            out.push(Tok::Comment(c.to_string()));
            continue;
        }
        // What the reader took of the line, and its comment after: the events' reader cut a
        // value at " #", the loot's and vendors' readers a line at "#".
        let (content, comment) = match kind {
            Kind::Server => (t, None),
            Kind::Events => match t.split_once('=') {
                Some((_, v)) if v.contains(" #") => {
                    let cut = t.len() - v.len() + v.find(" #").expect("found");
                    (t[..cut].trim(), Some(t[cut + 2..].to_string()))
                }
                _ => (t, None),
            },
            Kind::Loot | Kind::Vendors => match t.split_once('#') {
                Some((c, rest)) => (c.trim(), Some(rest.to_string())),
                None => (t, None),
            },
        };
        if content.is_empty() {
            out.push(Tok::Comment(comment.unwrap_or_default()));
            continue;
        }
        if content.starts_with('[') && content.ends_with(']') {
            out.push(Tok::Table(content[1..content.len() - 1].trim().to_string(), comment));
            continue;
        }
        match content.split_once('=') {
            Some((k, v)) => out.push(Tok::Key { key: k.trim().to_ascii_lowercase(), raw: v.trim().to_string(), comment }),
            None if kind == Kind::Loot => out.push(Tok::Item(content.to_string(), comment)),
            None => return Err(at(format!("expected key = value, got {content:?}"))),
        }
    }
    Ok(out)
}

/// A value as TOML writes it, and as [`read_toml`] reads it back.
#[derive(Clone, Debug)]
enum Typed {
    Str(String),
    /// A number written as the old file wrote it (only one that reads back the same).
    Num(String),
    Arr(Vec<Typed>),
}

impl Typed {
    fn text(&self) -> String {
        match self {
            Typed::Str(s) => quote(s),
            Typed::Num(n) => n.clone(),
            Typed::Arr(v) => format!("[{}]", v.iter().map(Typed::text).collect::<Vec<_>>().join(", ")),
        }
    }

    fn read(&self) -> Val {
        match self {
            Typed::Str(s) | Typed::Num(s) => Val::One(s.clone()),
            Typed::Arr(v) => Val::Many(v.iter().map(|t| match t {
                Typed::Str(s) | Typed::Num(s) => s.clone(),
                Typed::Arr(_) => unreachable!("no nested arrays"),
            }).collect()),
        }
    }
}

/// A number only when it reads back as written (`2`, `1.5`; not `0.10` or `1e3`).
fn number_or_text(raw: &str) -> Typed {
    if raw.parse::<i64>().is_ok_and(|i| i.to_string() == raw) {
        return Typed::Num(raw.into());
    }
    if raw.contains('.') && raw.parse::<f64>().is_ok_and(|f| f.is_finite() && f.to_string() == raw) {
        return Typed::Num(raw.into());
    }
    Typed::Str(raw.into())
}

/// A TOML string: a literal one ('…', backslashes as they are) when it can be.
fn quote(s: &str) -> String {
    if !s.contains('\'') && !s.chars().any(char::is_control) {
        format!("'{s}'")
    } else {
        toml::Value::String(s.to_string()).to_string()
    }
}

/// A key or a table name as TOML writes it.
fn bare_or_quoted(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        s.to_string()
    } else {
        toml::Value::String(s.to_string()).to_string()
    }
}

/// The keys whose lines gather into one array (several lines of the old file, or a list in
/// one line), and how one line's value splits.
/// How one line's value splits into an array's items.
type Split = fn(&str) -> Result<Vec<String>, String>;

fn gathered(kind: Kind, key: &str) -> Option<Split> {
    match (kind, key) {
        (Kind::Server, "plugins" | "admins") => Some(crate::server_config::list_items),
        (Kind::Events, "loot") => Some(|v| Ok(vec![v.to_string()])),
        (Kind::Vendors, "merchant" | "merchants" | "goods") => Some(|v| Ok(v.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect())),
        _ => None,
    }
}

/// One line's value typed.
fn typed(kind: Kind, key: &str, raw: &str) -> Typed {
    match (kind, key) {
        // The files the server's settings name are the converted ones.
        (Kind::Server, "events" | "loot" | "vendors") => {
            let lower = raw.to_ascii_lowercase();
            Typed::Str(if lower.ends_with(".txt") { format!("{}.toml", &raw[..raw.len() - 4]) } else { raw.to_string() })
        }
        (Kind::Server, _) => number_or_text(raw),
        (Kind::Events, "every" | "first" | "open") => number_or_text(raw),
        (Kind::Vendors, "restock" | "buy" | "sell") => number_or_text(raw),
        _ => Typed::Str(raw.to_string()),
    }
}

/// An old file's text as TOML (module notes), checked: read back, it gives the old file's
/// keys and values. `name` is the old file's name, for the first line.
pub fn convert(text: &str, kind: Kind, name: &str) -> Result<String, String> {
    let toks = lex(text, kind)?;
    let mut out = format!("# Converted from {name} by NVForever (online stage 9, docs/design/online-server.md 26.58); the\n# old file is kept as {name}.bak. Every value is as it was.\n");
    let mut model: Vec<Section> = Vec::new();
    let mut seen_server_keys: Vec<String> = Vec::new();
    let line = |out: &mut String, s: &str, comment: &Option<String>| {
        out.push_str(s);
        if let Some(c) = comment {
            out.push_str(" #");
            out.push_str(c);
        }
        out.push('\n');
    };
    // The tables, each its tokens.
    // A table: its heading (name and the heading line's comment) and its tokens.
    type Table = (Option<(String, Option<String>)>, Vec<Tok>);
    let mut tables: Vec<Table> = vec![(None, Vec::new())];
    for t in toks {
        match t {
            Tok::Table(n, c) => tables.push((Some((n, c)), Vec::new())),
            t => tables.last_mut().expect("one").1.push(t),
        }
    }
    let mut names_seen: Vec<String> = Vec::new();
    for (head, body) in tables {
        let section_name = head.as_ref().map(|(n, _)| n.clone()).unwrap_or_default();
        if let Some((n, c)) = &head {
            if kind != Kind::Server {
                if n.is_empty() || names_seen.iter().any(|m| m.eq_ignore_ascii_case(n)) {
                    return Err(format!("[{n}]: a block needs a name of its own"));
                }
                names_seen.push(n.clone());
            }
            if kind == Kind::Server && names_seen.iter().any(|m| m.eq_ignore_ascii_case(n)) {
                // A heading again: TOML has a table once, and the server's headings name
                // nothing, so its keys go on in the table before.
                line(&mut out, &format!("# [{n}] (again)"), c);
            } else {
                names_seen.push(n.clone());
                line(&mut out, &format!("[{}]", bare_or_quoted(n)), c);
            }
        } else if kind != Kind::Server && body.iter().any(|t| matches!(t, Tok::Key { .. } | Tok::Item(..))) {
            return Err("a key or an item before the first [block]".into());
        }
        let mut sec = Section { name: if kind == Kind::Server && head.is_none() { String::new() } else { section_name.clone() }, keys: Vec::new() };
        // The gathered keys' items, by key (the first spelling of the key names the array).
        let mut gather: Vec<(String, Vec<String>)> = Vec::new();
        for t in &body {
            if let Tok::Key { key, raw, .. } = t {
                if let Some(split) = gathered(kind, key) {
                    let canon = if key == "merchants" { "merchant" } else { key.as_str() };
                    let items = split(raw).map_err(|e| format!("[{section_name}] {key}: {e}"))?;
                    match gather.iter_mut().find(|(k, _)| k == canon || (k == "merchants" && canon == "merchant")) {
                        Some((_, v)) => v.extend(items),
                        None => gather.push((key.clone(), items)),
                    }
                }
            }
        }
        let first_item = body.iter().position(|t| matches!(t, Tok::Item(..)));
        let last_item = body.iter().rposition(|t| matches!(t, Tok::Item(..)));
        let mut hoisted: Vec<&Tok> = Vec::new();
        let mut items_model: Vec<String> = Vec::new();
        for (i, t) in body.iter().enumerate() {
            let inside = first_item.is_some_and(|f| i > f) && last_item.is_some_and(|l| i <= l);
            match t {
                Tok::Blank => out.push('\n'),
                Tok::Comment(c) => line(&mut out, &format!("{}#{c}", if inside { "  " } else { "" }), &None),
                Tok::Item(raw, c) => {
                    if Some(i) == first_item {
                        out.push_str("items = [\n");
                    }
                    line(&mut out, &format!("  {},", quote(raw)), c);
                    items_model.push(raw.clone());
                    if Some(i) == last_item {
                        out.push_str("]\n");
                        for h in hoisted.drain(..) {
                            emit_key(&mut out, &mut sec, &mut gather, &mut seen_server_keys, kind, h, &line)?;
                        }
                    }
                }
                Tok::Key { .. } if inside => hoisted.push(t),
                Tok::Key { .. } => emit_key(&mut out, &mut sec, &mut gather, &mut seen_server_keys, kind, t, &line)?,
                Tok::Table(..) => unreachable!("split above"),
            }
        }
        if !items_model.is_empty() {
            sec.keys.push(("items".into(), Val::Many(items_model)));
        }
        if head.is_some() || !sec.keys.is_empty() {
            model.push(sec);
        }
    }
    // The check (module notes).
    let back = read_toml(&out).map_err(|e| format!("the TOML written does not read: {e}"))?;
    // The server's tables are only headings: its keys are compared as one list.
    let flat = |v: &[Section]| -> Vec<Section> {
        let mut v: Vec<Section> = if kind == Kind::Server {
            vec![Section { name: String::new(), keys: v.iter().flat_map(|s| s.keys.clone()).collect() }]
        } else {
            v.iter().filter(|s| !s.keys.is_empty() || !s.name.is_empty()).cloned().collect()
        };
        for s in &mut v {
            s.keys.sort_by(|a, b| a.0.cmp(&b.0));
        }
        v
    };
    if flat(&back) != flat(&model) {
        return Err(format!("the TOML written reads back otherwise:\n{:?}\nnot\n{:?}", flat(&back), flat(&model)));
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn emit_key(
    out: &mut String,
    sec: &mut Section,
    gather: &mut Vec<(String, Vec<String>)>,
    seen_server_keys: &mut Vec<String>,
    kind: Kind,
    t: &Tok,
    line: &dyn Fn(&mut String, &str, &Option<String>),
) -> Result<(), String> {
    let Tok::Key { key, raw, comment } = t else { return Ok(()) };
    // The server's reader took a key's first line and passed over the others.
    if kind == Kind::Server {
        if seen_server_keys.contains(key) {
            line(out, &format!("# (a second {key}: the first one counts, as before) {key} = {raw}"), comment);
            return Ok(());
        }
        seen_server_keys.push(key.clone());
    }
    if gathered(kind, key).is_some() {
        let canon = |k: &str| if k == "merchants" { "merchant".to_string() } else { k.to_string() };
        let Some(pos) = gather.iter().position(|(k, _)| canon(k) == canon(key)) else {
            // Written already at its first line.
            if let Some(c) = comment {
                line(out, &format!("#{c}"), &None);
            }
            return Ok(());
        };
        let (k, items) = gather.remove(pos);
        let arr = Typed::Arr(items.iter().map(|s| Typed::Str(s.clone())).collect());
        line(out, &format!("{} = {}", bare_or_quoted(&k), arr.text()), comment);
        sec.keys.push((k, arr.read()));
        return Ok(());
    }
    if kind != Kind::Server && sec.keys.iter().any(|(k, _)| k == key) {
        return Err(format!("[{}] {key} twice", sec.name));
    }
    let v = typed(kind, key, raw);
    line(out, &format!("{} = {}", bare_or_quoted(key), v.text()), comment);
    sec.keys.push((key.clone(), v.read()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's server.ini (its form: a quoted plugin, paths with spaces and backslashes,
    /// a list of admins, empty values, sections): the TOML gives the same options.
    #[test]
    fn a_server_ini_converts_with_every_value() {
        let ini = "# NVForever online server settings\r\n[game]\r\n# The game's Data folder.\r\ndata = E:\\SteamLibrary\\steamapps\\common\\Fallout New Vegas enplczru\r\nplugins = FalloutNV.esm DeadMoney.esm \"New Vegas Additions.esm\", OnlineDailySample.esp abbunker.esp\r\n[network]\r\nport = 47960\r\nhttp-port =\r\n; an old comment\r\nplugin-share-mb = 256\r\n[world]\r\ntimescale = 30\r\npvp = on\r\nnpc-health = 2\r\nnpc-damage = 1.5\r\nevents = server/events.txt\r\nloot = server/loot.txt\r\nvendors = server/vendors.txt\r\nkeep-quests = server/keep-quests.txt\r\n[respawn]\r\nnpc-hours =\r\nsee-distance = 4096\r\nitems = on\r\n[admins]\r\nadmins = Pavel, sex\r\n[performance]\r\ntick-hz = 144\r\nport = 1\r\n";
        let toml_text = convert(ini, Kind::Server, "server.ini").unwrap();
        let dir = Path::new("C:/srv");
        let args = vec!["nvforever".to_string()];
        let got = crate::server_config::options(&read_toml(&toml_text).unwrap(), dir, &args).unwrap();
        let f = |p: &str| dir.join(p).display().to_string();
        assert_eq!(
            got,
            [
                "--data".to_string(), f("E:\\SteamLibrary\\steamapps\\common\\Fallout New Vegas enplczru"),
                "--plugins".into(), "FalloutNV.esm".into(), "DeadMoney.esm".into(), "New Vegas Additions.esm".into(), "OnlineDailySample.esp".into(), "abbunker.esp".into(),
                "--host".into(), "47960".into(), "--plugin-share-mb".into(), "256".into(), "--timescale".into(), "30".into(), "--pvp".into(), "on".into(),
                "--npc-health".into(), "2".into(), "--npc-damage".into(), "1.5".into(),
                "--events".into(), f("server/events.toml"), "--loot".into(), f("server/loot.toml"), "--vendors".into(), f("server/vendors.toml"),
                "--keep-quests".into(), f("server/keep-quests.txt"),
                "--respawn-see-distance".into(), "4096".into(), "--respawn-items".into(), "on".into(),
                "--admins".into(), "Pavel".into(), "sex".into(), "--tick-hz".into(), "144".into(),
            ]
        );
        assert!(toml_text.contains("# The game's Data folder."), "comments kept:\n{toml_text}");
        assert!(toml_text.contains("# an old comment"));
        assert!(toml_text.contains("# (a second port"), "the second port is passed over as before");
    }

    /// The template events file and an event as the owner's: the rules read the same.
    #[test]
    fn the_events_file_converts() {
        let old = "# events\n\n[bunker]\ndoor = abbunker.esp:000B30\ncell = bunkermultiplayer1\nevery = 120\nfirst = 5\nopen = 30\nwarn = 10 5 1\nclose-warn = 5 1\non-close = out\nreset = on\nname = The Enclave bunker\nsay-open = {name} is open for {minutes} minutes! # said\nloot = LockerEnclave01Empty: enclave-locker\nloot = MetalBox02Empty: enclave-ammo\n# a note\nloot = LootSafeEmpty: safe\n";
        let t = convert(old, Kind::Events, "events.txt").unwrap();
        let rules = crate::online::events::parse(&t).unwrap();
        assert_eq!(rules.len(), 1);
        let r = &rules[0];
        assert_eq!((r.door.as_str(), r.every, r.first, r.open), ("abbunker.esp:000B30", 120.0, 5.0, 30.0));
        assert_eq!(r.warn, [10.0, 5.0, 1.0]);
        assert_eq!(r.loot, [("LockerEnclave01Empty".to_string(), "enclave-locker".to_string()), ("MetalBox02Empty".into(), "enclave-ammo".into()), ("LootSafeEmpty".into(), "safe".into())]);
        assert_eq!(r.say_open, "{name} is open for {minutes} minutes!");
        assert!(t.contains("# a note"));
    }

    /// Loot presets: items with their counts and chances, picks, comments between items.
    #[test]
    fn the_loot_file_converts() {
        let old = "# loot\n[enclave-ammo]\npicks = 2-3\nAmmoMicroFusionCell 60-120 60%\n# between\nAmmoFatMans 1-2 8%   # rare\n\n# the next one\n[cabinet]\nStimpak\nCaps001 10-50\n";
        let t = convert(old, Kind::Loot, "loot.txt").unwrap();
        let p = crate::online::loot::parse(&t).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].picks, Some(crate::online::loot::Span(2, 3)));
        assert_eq!(p[0].entries.len(), 2);
        assert_eq!((p[0].entries[1].form.as_str(), p[0].entries[1].count, p[0].entries[1].chance), ("AmmoFatMans", crate::online::loot::Span(1, 2), 8.0));
        assert_eq!(p[1].entries.len(), 2);
        assert!(t.contains("  # between") && t.contains("# the next one\n[cabinet]"), "{t}");
    }

    /// Vendor presets: merchants and goods lists, the default rule's numbers.
    #[test]
    fn the_vendors_file_converts() {
        let old = "[default]\nrestock = 120\nbuy = 1\nsell = 0.9\n[chet]\nmerchant = GSChet, GSChetRef\nkeep = yes\ncaps = 300-600\nrestock = 30\n";
        let t = convert(old, Kind::Vendors, "vendors.txt").unwrap();
        let back = read_toml(&t).unwrap();
        assert_eq!(back[0].keys, [("restock".to_string(), Val::One("120".into())), ("buy".into(), Val::One("1".into())), ("sell".into(), Val::One("0.9".into()))]);
        assert_eq!(back[1].keys[0], ("merchant".to_string(), Val::Many(vec!["GSChet".into(), "GSChetRef".into()])));
    }

    /// A conversion that would change a value is refused; a file names its backup.
    #[test]
    fn values_that_would_not_read_back_are_kept_as_text() {
        assert!(matches!(number_or_text("0.10"), Typed::Str(_)));
        assert!(matches!(number_or_text("1e3"), Typed::Str(_)));
        assert!(matches!(number_or_text("12"), Typed::Num(_)));
        assert_eq!(quote("it's"), "\"it's\"");
        assert_eq!(quote("E:\\a b"), "'E:\\a b'");
    }

    /// The files: the `.toml` made beside, the old one kept as `.bak`, read once.
    #[test]
    fn the_files_convert_once() {
        let d = std::env::temp_dir().join(format!("nvf-config-migration-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("server.ini"), "[network]\nport = 47971\n").unwrap();
        let p = server_file(&d.join("server.toml")).unwrap();
        assert_eq!(p, d.join("server.toml"));
        assert!(d.join("server.ini.bak").exists() && !d.join("server.ini").exists());
        assert!(std::fs::read_to_string(&p).unwrap().contains("port = 47971"));
        // Named by its old name after: the new one is read.
        assert_eq!(server_file(&d.join("server.ini")).unwrap(), p);
        std::fs::write(d.join("loot.txt"), "[a]\nStimpak\n").unwrap();
        assert_eq!(data_file(&d.join("loot.txt"), Kind::Loot).unwrap(), d.join("loot.toml"));
        assert!(d.join("loot.txt.bak").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
