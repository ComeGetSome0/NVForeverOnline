//! A server's mod packages (private fork, docs/design/online-server.md §26.17): a folder (or a
//! `.zip`) in the server's home `mods` folder with a `mod.toml`:
//!
//! ```toml
//! format = 1
//! name = "Daily Sample"
//! version = "1.0"
//! author = "someone"
//! depends = ["Other Package"]        # packages loaded before this one
//! plugins = ["Sample.esm", "Sample.esp"]  # their order (default: .esm then .esp, by name)
//! ```
//!
//! - **What a package holds**: its plugins (`.esp`, `.esm`) and archives (`.bsa`, mounted
//!   when named after one of its plugins, as the game mounts them) at its top, loose files in
//!   `meshes`, `textures`, `sound`, `music` (and the like, [`SHARED_DIRS`]): these go to the
//!   players. `content` and `scripts` stay on the server, with anything else.
//! - **The load order**: the server's `plugins` (server.ini; names in quotes may hold spaces),
//!   then each package's plugins, packages after those they depend on (by name, then
//!   alphabetically). A package that names one that is not there, or that depends on itself
//!   through others, is left out, said on the console.
//! - **A zip** is unpacked once into the server's home (`mod-cache/<name>-<hash>/`), the
//!   same rules for what it may hold as a folder's (no path out of it).
//! - `mod.toml` is read as a small part of TOML: `key = "text"`, `key = 1`, and lists of
//!   texts in `[...]` (over several lines too); `#` starts a comment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The file that makes a folder a package.
pub const MANIFEST: &str = "mod.toml";
/// The `mod.toml` format this reads.
pub const FORMAT: u32 = 1;
/// The folders of a package whose files go to the players.
pub const SHARED_DIRS: [&str; 7] = ["meshes", "textures", "sound", "music", "menus", "fonts", "shaders"];
/// Where a server unpacks its zipped packages, in its home.
pub const ZIP_CACHE: &str = "mod-cache";

/// One package, read.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub author: String,
    pub depends: Vec<String>,
    /// Its folder (a zip's unpacked one).
    pub dir: PathBuf,
    /// Its plugins in load order.
    pub plugins: Vec<String>,
    /// The files that go to the players besides its plugins: `/`-separated paths in the
    /// package, lowest first ([`shared_files`]).
    pub files: Vec<String>,
}

/// A value of `mod.toml`.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Text(String),
    Number(i64),
    List(Vec<String>),
}

/// The texts of `s` between double quotes (`\"` and `\\` read as such).
fn quoted(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let mut t = String::new();
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => t.push(chars.next().ok_or("a text ends in \\")?),
                        Some(c) => t.push(c),
                        None => return Err("a text is not closed with \"".into()),
                    }
                }
                out.push(t);
            }
            ',' | ' ' | '\t' | '[' | ']' => {}
            c => return Err(format!("{c:?} outside quotes")),
        }
    }
    Ok(out)
}

/// `mod.toml`'s keys (module notes).
fn parse(text: &str) -> Result<BTreeMap<String, Value>, String> {
    let mut out = BTreeMap::new();
    let mut lines = text.lines().enumerate();
    while let Some((n, raw)) = lines.next() {
        let line = strip_comment(raw).trim().to_string();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            return Err(format!("line {}: tables are not read in mod.toml", n + 1));
        }
        let (key, value) = line.split_once('=').ok_or_else(|| format!("line {}: expected key = value", n + 1))?;
        let (key, mut value) = (key.trim().to_ascii_lowercase(), value.trim().to_string());
        let v = if value.starts_with('[') {
            while !value.trim_end().ends_with(']') {
                let (_, more) = lines.next().ok_or_else(|| format!("line {}: a list is not closed with ]", n + 1))?;
                value.push(' ');
                value.push_str(strip_comment(more).trim());
            }
            Value::List(quoted(&value).map_err(|e| format!("line {}: {e}", n + 1))?)
        } else if value.starts_with('"') {
            match quoted(&value).map_err(|e| format!("line {}: {e}", n + 1))?.as_slice() {
                [one] => Value::Text(one.clone()),
                _ => return Err(format!("line {}: one text expected", n + 1)),
            }
        } else {
            Value::Number(value.parse().map_err(|_| format!("line {}: {key}: a number or a text in quotes expected", n + 1))?)
        };
        out.insert(key, v);
    }
    Ok(out)
}

/// `line` without a `#` comment outside quotes.
fn strip_comment(line: &str) -> &str {
    let mut inside = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match c {
            '\\' if inside && !escaped => {
                escaped = true;
                continue;
            }
            '"' if !escaped => inside = !inside,
            '#' if !inside => return &line[..i],
            _ => {}
        }
        escaped = false;
    }
    line
}

/// Whether `rel` (a `/`-separated path in a package) is a plain path: no `..`, no root, no
/// name Windows refuses or reads as a device, at most 200 bytes.
pub fn plain_path(rel: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7",
        "lpt8", "lpt9",
    ];
    !rel.is_empty()
        && rel.len() <= 200
        && rel.split('/').all(|part| {
            let lower = part.to_lowercase();
            let stem = lower.split('.').next().unwrap_or("").trim_end();
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.starts_with(['.', ' ', '-'])
                && !part.ends_with(['.', ' '])
                && !part.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
                && !RESERVED.contains(&stem)
        })
}

/// The files of package folder `dir` that go to the players, besides its plugins: its
/// top's archives and the loose files of [`SHARED_DIRS`] (module notes), by path.
pub fn shared_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(top) = std::fs::read_dir(dir) else { return out };
    for e in top.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_file() && name.to_ascii_lowercase().ends_with(".bsa") && plain_path(&name) {
            out.push(name);
        } else if kind.is_dir() && SHARED_DIRS.contains(&name.to_ascii_lowercase().as_str()) {
            walk(&e.path(), &name, &mut out);
        }
    }
    out.sort_by_key(|p| p.to_lowercase());
    out
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = format!("{rel}/{name}");
        match e.file_type() {
            Ok(k) if k.is_dir() => walk(&e.path(), &path, out),
            Ok(k) if k.is_file() && plain_path(&path) => out.push(path),
            _ => {}
        }
    }
}

/// The plugins at the top of package folder `dir`: `.esm` then `.esp`, by name.
/// The plugins lying in `dir` itself (not in its folders), masters (`.esm`) first, then by
/// name: a package's, or those of a server's mods folder when no plugins line names its
/// list (online-server.md §26.18).
pub fn loose_plugins(dir: &Path) -> Vec<String> {
    plugins_in(dir)
}

fn plugins_in(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|k| k.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| super::plugins::valid_name(n))
        .collect();
    found.sort_by_key(|n| (!n.to_ascii_lowercase().ends_with(".esm"), n.to_lowercase()));
    found
}

/// The package in folder `dir` (its `mod.toml` read), or why not.
pub fn read(dir: &Path) -> Result<Package, String> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let keys = parse(&text).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let text_of = |k: &str| match keys.get(k) {
        Some(Value::Text(t)) => Ok(t.clone()),
        None => Ok(String::new()),
        Some(_) => Err(format!("{MANIFEST}: {k} is a text in quotes")),
    };
    let list_of = |k: &str| match keys.get(k) {
        Some(Value::List(l)) => Ok(l.clone()),
        None => Ok(Vec::new()),
        Some(_) => Err(format!("{MANIFEST}: {k} is a list, [\"...\"]")),
    };
    match keys.get("format") {
        Some(Value::Number(n)) if *n == FORMAT as i64 => {}
        Some(Value::Number(n)) => return Err(format!("{MANIFEST}: format {n}; this server reads format {FORMAT}")),
        _ => return Err(format!("{MANIFEST}: format = {FORMAT} is needed")),
    }
    let name = text_of("name")?;
    if name.trim().is_empty() {
        return Err(format!("{MANIFEST}: name is needed"));
    }
    let listed = list_of("plugins")?;
    let found = plugins_in(dir);
    let plugins = if listed.is_empty() {
        found
    } else {
        for p in &listed {
            if !found.iter().any(|f| f.eq_ignore_ascii_case(p)) {
                return Err(format!("{MANIFEST}: plugin {p} is not in the package's folder"));
            }
        }
        listed
    };
    if let Some(off) = plugins.iter().find(|p| super::plugins::is_official(p)) {
        return Err(format!("{off} is a part of the game: a package never holds one"));
    }
    Ok(Package { name, version: text_of("version")?, author: text_of("author")?, depends: list_of("depends")?, dir: dir.to_path_buf(), plugins, files: shared_files(dir) })
}

/// `packages` in load order: each after those it depends on, by name otherwise; and why
/// each one left out was.
pub fn order(packages: Vec<Package>) -> (Vec<Package>, Vec<String>) {
    let mut left: Vec<Package> = packages;
    left.sort_by_key(|p| p.name.to_lowercase());
    let mut dropped = Vec::new();
    // Two of one name: the second is left out.
    let mut seen = std::collections::BTreeSet::new();
    left.retain(|p| {
        let fresh = seen.insert(p.name.to_lowercase());
        if !fresh {
            dropped.push(format!("package {} ({}) left out: another package has its name", p.name, p.dir.display()));
        }
        fresh
    });
    // Those that need one not there, until none does.
    loop {
        let names: Vec<String> = left.iter().map(|p| p.name.to_lowercase()).collect();
        let before = left.len();
        left.retain(|p| match p.depends.iter().find(|d| !names.contains(&d.to_lowercase())) {
            Some(d) => {
                dropped.push(format!("package {} left out: it needs package {d}, which is not there", p.name));
                false
            }
            None => true,
        });
        if left.len() == before {
            break;
        }
    }
    let mut out: Vec<Package> = Vec::new();
    while !left.is_empty() {
        let placed: Vec<String> = out.iter().map(|p| p.name.to_lowercase()).collect();
        match left.iter().position(|p| p.depends.iter().all(|d| placed.contains(&d.to_lowercase()))) {
            Some(i) => out.push(left.remove(i)),
            None => {
                for p in left.drain(..) {
                    dropped.push(format!("package {} left out: it depends on itself through {}", p.name, p.depends.join(", ")));
                }
            }
        }
    }
    (out, dropped)
}

/// The packages of the server's mods folder `mods`, in load order (zips unpacked into
/// `cache`), and why any was left out.
pub fn discover(mods: &Path, cache: &Path) -> (Vec<Package>, Vec<String>) {
    let mut found = Vec::new();
    let mut dropped = Vec::new();
    let Ok(rd) = std::fs::read_dir(mods) else { return (found, dropped) };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let dir = if path.is_dir() && path.join(MANIFEST).is_file() {
            path.clone()
        } else if path.is_file() && name.to_ascii_lowercase().ends_with(".zip") {
            match super::zip::unpack_package(&path, cache) {
                Ok(Some(d)) => d,
                Ok(None) => continue,
                Err(why) => {
                    dropped.push(format!("package {name} left out: {why}"));
                    continue;
                }
            }
        } else {
            continue;
        };
        match read(&dir) {
            Ok(p) => found.push(p),
            Err(why) => dropped.push(format!("package {name} left out: {why}")),
        }
    }
    let (ordered, more) = order(found);
    dropped.extend(more);
    (ordered, dropped)
}

/// The server's load order: `base` (server.ini's `plugins`), then each package's plugins
/// not named there already.
pub fn load_order(base: &[String], packages: &[Package]) -> Vec<String> {
    let mut out: Vec<String> = base.to_vec();
    for p in packages.iter().flat_map(|p| &p.plugins) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(p)) {
            out.push(p.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, depends: &[&str]) -> Package {
        Package { name: name.into(), version: "1".into(), author: String::new(), depends: depends.iter().map(|d| d.to_string()).collect(), dir: PathBuf::from(name), plugins: vec![format!("{name}.esp")], files: vec![] }
    }

    fn names(l: &[Package]) -> Vec<&str> {
        l.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn mod_toml_reads_texts_numbers_and_lists() {
        let k = parse("format = 1 # the first\nname = \"Daily # Sample\"\ndepends = [\n  \"A\", # one\n  \"B \\\"x\\\"\",\n]\nplugins = []\n").unwrap();
        assert_eq!(k.get("format"), Some(&Value::Number(1)));
        assert_eq!(k.get("name"), Some(&Value::Text("Daily # Sample".into())));
        assert_eq!(k.get("depends"), Some(&Value::List(vec!["A".into(), "B \"x\"".into()])));
        assert_eq!(k.get("plugins"), Some(&Value::List(vec![])));
        assert!(parse("name = Sample\n").is_err(), "a text needs its quotes");
        assert!(parse("depends = [\"A\"\n").is_err());
        assert!(parse("[table]\n").is_err());
    }

    #[test]
    fn packages_load_after_those_they_depend_on() {
        let (o, dropped) = order(vec![pkg("Zeta", &[]), pkg("Alpha", &["zeta"]), pkg("Mid", &[])]);
        assert_eq!(names(&o), ["Mid", "Zeta", "Alpha"]);
        assert!(dropped.is_empty());
        let (o, dropped) = order(vec![pkg("A", &["Missing"]), pkg("B", &["A"]), pkg("C", &[])]);
        assert_eq!(names(&o), ["C"], "one that needs one left out is left out too");
        assert_eq!(dropped.len(), 2);
        let (o, dropped) = order(vec![pkg("A", &["B"]), pkg("B", &["A"]), pkg("C", &[])]);
        assert_eq!(names(&o), ["C"]);
        assert!(dropped.iter().all(|d| d.contains("depends on itself")), "{dropped:?}");
        let (o, dropped) = order(vec![pkg("A", &[]), pkg("a", &[])]);
        assert_eq!((o.len(), dropped.len()), (1, 1));
    }

    #[test]
    fn the_load_order_is_the_servers_list_then_the_packages() {
        let base: Vec<String> = ["FalloutNV.esm", "Zeta.esp"].map(String::from).to_vec();
        assert_eq!(load_order(&base, &[pkg("Alpha", &[]), pkg("Zeta", &[])]), ["FalloutNV.esm", "Zeta.esp", "Alpha.esp"]);
    }

    #[test]
    fn a_package_path_is_plain() {
        for ok in ["meshes/a/b.nif", "Sample.bsa", "textures/Ярмарка/x.dds"] {
            assert!(plain_path(ok), "{ok}");
        }
        for bad in ["../x", "meshes/../../x", "/x", "meshes//x", "meshes/c:x", "meshes/con.nif", "meshes/.hidden", "meshes/a\\b", ""] {
            assert!(!plain_path(bad), "{bad}");
        }
    }

    #[test]
    fn a_folder_with_mod_toml_is_a_package_and_what_it_shares_is_listed() {
        let dir = std::env::temp_dir().join(format!("nvf-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in ["Sample.esp", "Sample.esm", "Sample.bsa", "meshes/x/a.nif", "Textures/b.dds", "content/server.txt", "scripts/s.txt", "readme.txt"] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, f).unwrap();
        }
        std::fs::write(dir.join(MANIFEST), "format = 1\nname = \"Sample\"\nversion = \"1.2\"\n").unwrap();
        let p = read(&dir).unwrap();
        assert_eq!(p.plugins, ["Sample.esm", "Sample.esp"], ".esm first");
        assert_eq!(p.files, ["meshes/x/a.nif", "Sample.bsa", "Textures/b.dds"], "content, scripts and the rest stay");
        std::fs::write(dir.join(MANIFEST), "format = 1\nname = \"Sample\"\nplugins = [\"Sample.esp\"]\n").unwrap();
        assert_eq!(read(&dir).unwrap().plugins, ["Sample.esp"]);
        std::fs::write(dir.join(MANIFEST), "format = 2\nname = \"Sample\"\n").unwrap();
        assert!(read(&dir).unwrap_err().contains("format 2"));
        std::fs::write(dir.join(MANIFEST), "format = 1\nname = \"Sample\"\nplugins = [\"FalloutNV.esm\"]\n").unwrap();
        assert!(read(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
