//! Where the quests lie, and how they are read and kept there.
//!
//! With a **server's folder** (the one nvf-server.exe is in) they are its `quests` package's,
//! `server\scripts\quests`, and the plugin goes to `home-server\mods`. Without one the same
//! folders are made in `quests-editor` beside the editor, for an author who sends the
//! quests to whoever has the server, or the copy of a server's reached by its address
//! (`quests-editor/<address>`, [`Place::copy_of`]): there the server writes the plugin.
//!
//! **Two authors.** Only the files of what was changed here are written, and only if they
//! still say what they said when they were read: one that another wrote since is a
//! [`Clash`], and nothing is written until the author has said whose stays. The plugin is
//! then written from everything in the folder, the other's new quests too.

use crate::chests::{self, Chest};
use crate::items::{self, Item};
use crate::model::{good_id, Book, Lang, Npc, Quest};
use crate::plugin;
use crate::points::{self, Point};
use crate::rows::{self, Row, Sort};
use crate::sites::{self, Site};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Place {
    /// The `quests` package's folder.
    pub package: PathBuf,
    /// Where the plugin goes, and where the server's other plugins are.
    pub mods: PathBuf,
    /// The game's Data folder, if the server's settings name it.
    pub data: Option<PathBuf>,
    pub server: bool,
    /// The server runs its scripts (`scripts` in server.toml says where).
    pub scripts: bool,
    /// The load order server.toml names (`plugins`); `None`: it names none, and the server
    /// loads what lies in `mods`.
    pub plugins: Option<Vec<String>>,
    /// A copy of a server's quests on an author's computer: what that server said of its
    /// package.
    pub remote: Option<Package>,
    /// The plugin is written beside its place ([`STAGED`]): a running server hands its
    /// plugins to joining players as it read them, so it changes one only at its next start
    /// ([`Place::put_staged`]).
    pub aside: bool,
    /// The files of the server's rules (`rows`), those its settings name.
    pub files: BTreeMap<Sort, PathBuf>,
}

/// The plugin that waits for the server's next start; empty: none is wanted any more.
pub const STAGED: &str = "OnlineQuests.esp.staged";

/// Whether a file named in server.toml is one whose rows are changed here: the older text
/// files are converted by the server's own start.
pub fn rules_file(name: &str) -> bool {
    Path::new(name.trim()).extension().is_some_and(|e| e.eq_ignore_ascii_case("toml"))
}

/// The value of `key` in `t` or in a table of it.
fn setting<'a>(t: &'a toml::Table, key: &str) -> Option<&'a str> {
    t.get(key).and_then(toml::Value::as_str).or_else(|| t.values().filter_map(toml::Value::as_table).find_map(|t| t.get(key)?.as_str()))
}

/// The plugins `plugins` of server.toml names: a list, or one text with names of spaces in
/// quotes, as the server reads it.
fn named_plugins(t: &toml::Table) -> Option<Vec<String>> {
    let v = t.get("plugins").or_else(|| t.values().filter_map(toml::Value::as_table).find_map(|t| t.get("plugins")))?;
    let names: Vec<String> = match v {
        toml::Value::Array(a) => a.iter().filter_map(toml::Value::as_str).map(str::to_string).collect(),
        toml::Value::String(s) => s.split('"').enumerate().flat_map(|(i, part)| if i % 2 == 1 { vec![part] } else { part.split_whitespace().collect() }).map(str::to_string).collect(),
        _ => Vec::new(),
    };
    Some(names).filter(|n| !n.is_empty())
}

impl Place {
    /// The server in `dir`: `server\server.toml` there, or the older `server.toml`.
    pub fn of_server(dir: &Path) -> Option<Place> {
        let config = [dir.join("server").join("server.toml"), dir.join("server.toml")].into_iter().find(|p| p.is_file())?;
        let text = std::fs::read_to_string(&config).ok()?;
        let table: toml::Table = text.trim_start_matches('\u{feff}').parse().unwrap_or_default();
        let beside = config.parent()?;
        let named = setting(&table, "scripts").filter(|s| !s.is_empty());
        Some(Place {
            package: beside.join(named.unwrap_or("scripts")).join("quests"),
            mods: dir.join("home-server").join("mods"),
            data: setting(&table, "data").filter(|s| !s.is_empty()).map(|d| beside.join(d)),
            server: true,
            scripts: named.is_some(),
            plugins: named_plugins(&table),
            files: rows::SORTS.into_iter().filter_map(|s| Some((s, beside.join(setting(&table, s.key()).filter(|f| rules_file(f))?)))).collect(),
            ..Default::default()
        })
    }

    pub fn beside(dir: &Path) -> Place {
        let at = dir.join("quests-editor");
        Place { package: at.clone(), mods: at, ..Default::default() }
    }

    /// The copy an author at `dir` has of the quests of the server `name` (a folder's name).
    pub fn copy_of(dir: &Path, name: &str) -> Place {
        let at = dir.join("quests-editor").join(name);
        let files = rows::SORTS.into_iter().map(|s| (s, at.join("rules").join(format!("{}.toml", s.key())))).collect();
        Place { package: at.clone(), mods: at, remote: Some(Package::default()), files, ..Default::default() }
    }

    pub fn plugin(&self) -> PathBuf {
        self.mods.join(plugin::NAME)
    }

    pub fn staged(&self) -> PathBuf {
        self.mods.join(STAGED)
    }

    /// Put the plugin that waits in its place (a server's start, before it reads its
    /// plugins). `Ok(true)`: there was one.
    pub fn put_staged(&self) -> Result<bool, String> {
        let staged = self.staged();
        let Ok(bytes) = std::fs::read(&staged) else { return Ok(false) };
        let path = self.plugin();
        if !bytes.is_empty() {
            put(&path, &bytes)?;
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        std::fs::remove_file(&staged).map_err(|e| format!("{}: {e}", staged.display()))?;
        Ok(true)
    }

    /// The plugin the server has after its next start.
    pub fn plugin_bytes(&self) -> Option<Vec<u8>> {
        match std::fs::read(self.staged()) {
            Ok(b) => Some(b).filter(|b| !b.is_empty()),
            Err(_) => std::fs::read(self.plugin()).ok(),
        }
    }
}

/// What the package's own file and code say, for the checks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Package {
    /// There is a package.toml.
    pub there: bool,
    pub on: bool,
    pub lang: Option<Lang>,
    /// Its main.luau reads a file a quest (§26.255); an older one does not.
    pub reads_files: bool,
    /// The topics of the quests that are rows of package.toml, by quest.
    pub rows: BTreeMap<String, usize>,
    /// The server's rules that may be changed: those its settings name a file for.
    pub sorts: BTreeSet<Sort>,
}

impl Package {
    fn read(dir: &Path) -> Package {
        let Ok(text) = std::fs::read_to_string(dir.join("package.toml")) else { return Package::default() };
        let t: toml::Table = text.trim_start_matches('\u{feff}').parse().unwrap_or_default();
        let config = t.get("config").and_then(toml::Value::as_table).cloned().unwrap_or_default();
        let topics = |q: &toml::Table| ["offer", "done", "to"].iter().filter(|k| q.get(**k).and_then(toml::Value::as_str).is_some_and(|s| !s.is_empty())).count();
        Package {
            there: true,
            on: t.get("enabled").and_then(toml::Value::as_bool).unwrap_or(true),
            lang: config.get("lang").and_then(toml::Value::as_str).and_then(Lang::from_code),
            reads_files: std::fs::read_to_string(dir.join("main.luau")).is_ok_and(|m| m.contains("nvf.files")),
            rows: config.get("quests").and_then(toml::Value::as_array).into_iter().flatten().filter_map(toml::Value::as_table).filter_map(|q| Some((q.get("id")?.as_str()?.to_string(), topics(q)))).collect(),
            sorts: BTreeSet::new(),
        }
    }

    /// Put `key = value` in place of the first line that sets `key` in `dir`'s package.toml;
    /// the rest of the file stays as its owner wrote it.
    pub fn set(dir: &Path, key: &str, value: &str) -> Result<(), String> {
        let path = dir.join("package.toml");
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut done = false;
        let lines: Vec<String> = text
            .split_inclusive('\n')
            .map(|l| {
                if done || l.split('=').next().map(str::trim) != Some(key) || !l.contains('=') {
                    return l.to_string();
                }
                done = true;
                let end = &l[l.trim_end_matches(['\r', '\n']).len()..];
                format!("{key} = {value}{end}")
            })
            .collect();
        if !done {
            return Err(format!("{} sets no {key}", path.display()));
        }
        put(&path, lines.concat().as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thing {
    Npc(String),
    Quest(String),
    Point(String),
    Site(String),
    Chest(String),
    Item(String),
    Row(rows::Id),
    Retired,
}

/// The one thing asked of another author's file: whose it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Whose {
    author: String,
}

/// A file as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    path: PathBuf,
    text: String,
}

/// Another author wrote the file since it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    pub thing: Thing,
    /// Who, if the file says; `None`: the file is gone or cannot be read.
    pub theirs: Option<String>,
}

/// The folder as it was read, and what is in it.
#[derive(Debug, Clone, Default)]
pub struct Folder {
    pub place: Place,
    pub package: Package,
    /// The book as the files have it.
    pub kept: Book,
    seen: BTreeMap<Thing, Seen>,
    /// The texts the rows were read from: a server's file with a row that has gone wrong
    /// is not here, and stays as it is.
    rules: BTreeMap<Sort, String>,
    /// The files that could not be read: they stay as they are.
    pub problems: Vec<String>,
}

/// A file to write: what it is of, and where it goes with what text (`None`: it goes away).
type Change = (Thing, Option<(PathBuf, String)>);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Retired {
    ids: BTreeSet<String>,
}

/// What a save did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// So many files written or removed; whether the plugin changed (the server restarts
    /// for it; otherwise `lua reload quests` is enough).
    Done { files: usize, plugin: bool },
    Clashes(Vec<Clash>),
}

/// Write `path` whole: beside it first, then in its place.
pub fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let say = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(say)?;
    }
    let ext = |e: &str| PathBuf::from(format!("{}.{e}", path.display()));
    let (new, old) = (ext("new"), ext("old"));
    std::fs::write(&new, bytes).map_err(say)?;
    if std::fs::rename(&new, path).is_ok() {
        return Ok(());
    }
    // A running server holds its plugins open, and Windows lets such a file be renamed but
    // not replaced.
    let _ = std::fs::remove_file(&old);
    let r = std::fs::rename(path, &old).and_then(|()| std::fs::rename(&new, path));
    if r.is_err() {
        let _ = std::fs::remove_file(&new);
        if !path.exists() {
            let _ = std::fs::rename(&old, path);
        }
    }
    let _ = std::fs::remove_file(&old);
    r.map_err(say)
}

/// The `.toml` files of `dir` and of the folders in it: the folder's name ("" for none).
/// A name that begins with `_` is not read, as the server does.
fn toml_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let read = |d: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with(['_', '.']))).collect();
        v.sort();
        v
    };
    fn walk(d: &Path, under: String, depth: usize, read: &dyn Fn(&Path) -> Vec<PathBuf>, out: &mut Vec<(String, PathBuf)>) {
        for p in read(d) {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if p.is_dir() {
                if depth > 0 {
                    walk(&p, if under.is_empty() { name } else { format!("{under}/{name}") }, depth - 1, read, out);
                }
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")) {
                out.push((under.clone(), p));
            }
        }
    }
    walk(dir, String::new(), 3, &read, &mut out);
    out
}

impl Folder {
    pub fn read(place: Place) -> Folder {
        let mut f = Folder { package: place.remote.clone().unwrap_or_else(|| Package::read(&place.package)), place, ..Default::default() };
        fn one<T: DeserializeOwned>(path: &Path, problems: &mut Vec<String>) -> Option<(String, T)> {
            let text = match std::fs::read_to_string(path) {
                Ok(t) => t,
                Err(e) => {
                    problems.push(format!("{}: {e}", path.display()));
                    return None;
                }
            };
            match toml::from_str(text.trim_start_matches('\u{feff}')) {
                Ok(v) => Some((text, v)),
                Err(e) => {
                    problems.push(format!("{}: {}", path.display(), e.to_string().trim()));
                    None
                }
            }
        }
        let stem = |p: &Path| p.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        for (_, path) in toml_files(&f.place.package.join("npcs")) {
            let Some((text, mut n)) = one::<Npc>(&path, &mut f.problems) else { continue };
            if n.key.is_empty() {
                n.key = stem(&path);
            }
            f.seen.insert(Thing::Npc(n.key.clone()), Seen { path, text });
            f.kept.npcs.insert(n.key.clone(), n);
        }
        for (_, path) in toml_files(&f.place.package.join(points::FOLDER)) {
            let Some((text, p)) = one::<Point>(&path, &mut f.problems) else { continue };
            let p = Point { id: stem(&path), ..p };
            // As the server's Lua finds it: by its file's name.
            if !good_id(&p.id) || !p.fits() {
                f.problems.push(format!("{}: this is no point", path.display()));
                continue;
            }
            f.seen.insert(Thing::Point(p.id.clone()), Seen { path, text });
            f.kept.points.insert(p.id.clone(), p);
        }
        for (_, path) in toml_files(&f.place.package.join(sites::FOLDER)) {
            let Some((text, s)) = one::<Site>(&path, &mut f.problems) else { continue };
            let s = Site { id: stem(&path), ..s };
            if !good_id(&s.id) {
                f.problems.push(format!("{}: this is no place's name", path.display()));
                continue;
            }
            f.seen.insert(Thing::Site(s.id.clone()), Seen { path, text });
            f.kept.sites.insert(s.id.clone(), s);
        }
        for (_, path) in toml_files(&f.place.package.join(chests::FOLDER)) {
            let Some((text, c)) = one::<Chest>(&path, &mut f.problems) else { continue };
            let c = Chest { id: stem(&path), ..c };
            if !good_id(&c.id) {
                f.problems.push(format!("{}: this is no container's name", path.display()));
                continue;
            }
            f.seen.insert(Thing::Chest(c.id.clone()), Seen { path, text });
            f.kept.chests.insert(c.id.clone(), c);
        }
        for (_, path) in toml_files(&f.place.package.join(items::FOLDER)) {
            let Some((text, i)) = one::<Item>(&path, &mut f.problems) else { continue };
            let i = Item { id: stem(&path), ..i };
            if !good_id(&i.id) {
                f.problems.push(format!("{}: this is no item's name", path.display()));
                continue;
            }
            f.seen.insert(Thing::Item(i.id.clone()), Seen { path, text });
            f.kept.items.insert(i.id.clone(), i);
        }
        for (folder, path) in toml_files(&f.place.package.join("quests")) {
            let Some((text, mut q)) = one::<Quest>(&path, &mut f.problems) else { continue };
            if q.id.is_empty() {
                q.id = stem(&path);
            }
            if let Some(first) = f.seen.get(&Thing::Quest(q.id.clone())) {
                f.problems.push(format!("{}: the quest {} is in {} too", path.display(), q.id, first.path.display()));
                continue;
            }
            f.seen.insert(Thing::Quest(q.id.clone()), Seen { path, text });
            if !folder.is_empty() {
                f.kept.folders.insert(q.id.clone(), folder);
            }
            f.kept.quests.insert(q.id.clone(), q);
        }
        let path = f.place.package.join("retired.toml");
        if path.is_file() {
            if let Some((text, r)) = one::<Retired>(&path, &mut f.problems) {
                f.kept.retired = r.ids.into_iter().filter(|i| !f.kept.quests.contains_key(i)).collect();
                f.seen.insert(Thing::Retired, Seen { path, text });
            }
        }
        if f.place.remote.is_none() {
            f.package.sorts = f.place.files.keys().copied().collect();
        }
        for (sort, path) in f.place.files.clone() {
            // A name in the settings with no file yet: an empty one.
            let text = if path.is_file() { std::fs::read_to_string(&path).map_err(|e| e.to_string()) } else { Ok(String::new()) };
            match text.and_then(|t| Ok((rows::read(sort, &t)?, t))) {
                Ok((all, text)) => {
                    f.kept.rows.extend(all.into_iter().map(|(n, r)| ((sort, n), r)));
                    f.rules.insert(sort, text);
                }
                Err(e) => f.problems.push(format!("{}: {e}", path.display())),
            }
        }
        f
    }

    /// The server's rules that differ in `book`.
    fn changed_rows<'a>(&'a self, book: &'a Book) -> BTreeSet<&'a rows::Id> {
        self.kept.rows.keys().chain(book.rows.keys()).filter(|k| self.kept.rows.get(*k) != book.rows.get(*k)).collect()
    }

    /// Each kind's rules as they are in the files this moment.
    fn rules_now(&self, sort: Sort) -> Result<String, String> {
        let path = self.place.files.get(&sort).ok_or_else(|| format!("server.toml names no {} file", sort.key()))?;
        if !path.is_file() {
            return Ok(String::new());
        }
        std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The texts of the files of rules `book` changes; those in `clashes` are another's now.
    fn rule_texts(&self, book: &Book, clashes: &mut Vec<Clash>) -> Result<BTreeMap<Sort, String>, String> {
        let mut want: BTreeMap<Sort, BTreeMap<String, Option<Row>>> = BTreeMap::new();
        for id in self.changed_rows(book) {
            want.entry(id.0).or_default().insert(id.1.clone(), book.rows.get(id).cloned());
        }
        let mut out = BTreeMap::new();
        for (sort, want) in want {
            let text = self.rules_now(sort)?;
            if self.rules.get(&sort) != Some(&text) {
                let now: BTreeMap<String, Row> = rows::read(sort, &text)?.into_iter().collect();
                let other = want.keys().filter(|n| now.get(*n) != self.kept.rows.get(&(sort, n.to_string())));
                clashes.extend(other.map(|n| Clash { thing: Thing::Row((sort, n.clone())), theirs: now.contains_key(n).then(String::new) }));
            }
            out.insert(sort, rows::write(sort, &text, &want)?);
        }
        Ok(out)
    }

    /// The server's rules as they would be with `book` kept, a text a file it changes: what
    /// the server's own reading is asked about first.
    pub fn rules_of(&self, book: &Book) -> Result<BTreeMap<Sort, String>, String> {
        self.rule_texts(book, &mut Vec::new())
    }

    fn quest_path(&self, book: &Book, id: &str) -> PathBuf {
        let dir = self.place.package.join("quests");
        // Where it is, unless it goes to another folder.
        match self.seen.get(&Thing::Quest(id.into())) {
            Some(s) if self.kept.folders.get(id) == book.folders.get(id) => s.path.clone(),
            _ => book.folders.get(id).filter(|f| !f.is_empty()).map_or(dir.clone(), |f| dir.join(f)).join(format!("{id}.toml")),
        }
    }

    /// The files `book` changes.
    fn changes(&self, book: &Book) -> Result<Vec<Change>, String> {
        let text = |r: Result<String, toml::ser::Error>| r.map_err(|e| e.to_string());
        let mut out = Vec::new();
        for (key, n) in &book.npcs {
            if self.kept.npcs.get(key) != Some(n) {
                let thing = Thing::Npc(key.clone());
                let path = self.seen.get(&thing).map(|s| s.path.clone()).unwrap_or_else(|| self.place.package.join("npcs").join(format!("{key}.toml")));
                out.push((thing, Some((path, text(toml::to_string(n))?))));
            }
        }
        for (id, p) in &book.points {
            if self.kept.points.get(id) != Some(p) {
                let path = self.place.package.join(points::FOLDER).join(format!("{id}.toml"));
                out.push((Thing::Point(id.clone()), Some((path, text(toml::to_string(p))?))));
            }
        }
        for (id, s) in &book.sites {
            if self.kept.sites.get(id) != Some(s) {
                let path = self.place.package.join(sites::FOLDER).join(format!("{id}.toml"));
                out.push((Thing::Site(id.clone()), Some((path, text(toml::to_string(s))?))));
            }
        }
        for (id, c) in &book.chests {
            if self.kept.chests.get(id) != Some(c) {
                let path = self.place.package.join(chests::FOLDER).join(format!("{id}.toml"));
                out.push((Thing::Chest(id.clone()), Some((path, text(toml::to_string(c))?))));
            }
        }
        for (id, i) in &book.items {
            if self.kept.items.get(id) != Some(i) {
                let path = self.place.package.join(items::FOLDER).join(format!("{id}.toml"));
                out.push((Thing::Item(id.clone()), Some((path, text(toml::to_string(i))?))));
            }
        }
        for (id, q) in &book.quests {
            if self.kept.quests.get(id) != Some(q) || self.kept.folders.get(id) != book.folders.get(id) {
                out.push((Thing::Quest(id.clone()), Some((self.quest_path(book, id), text(toml::to_string(q))?))));
            }
        }
        out.extend(self.kept.npcs.keys().filter(|k| !book.npcs.contains_key(*k)).map(|k| (Thing::Npc(k.clone()), None)));
        out.extend(self.kept.quests.keys().filter(|k| !book.quests.contains_key(*k)).map(|k| (Thing::Quest(k.clone()), None)));
        out.extend(self.kept.sites.keys().filter(|k| !book.sites.contains_key(*k)).map(|k| (Thing::Site(k.clone()), None)));
        out.extend(self.kept.chests.keys().filter(|k| !book.chests.contains_key(*k)).map(|k| (Thing::Chest(k.clone()), None)));
        out.extend(self.kept.items.keys().filter(|k| !book.items.contains_key(*k)).map(|k| (Thing::Item(k.clone()), None)));
        out.extend(self.kept.points.keys().filter(|k| !book.points.contains_key(*k)).map(|k| (Thing::Point(k.clone()), None)));
        Ok(out)
    }

    pub fn changed(&self, book: &Book) -> bool {
        self.kept != *book
    }

    /// Whether the file of `thing` is still what was read, and another's in `path` is not
    /// in the way.
    fn clash(&self, thing: &Thing, path: Option<&Path>) -> Option<Clash> {
        let seen = self.seen.get(thing);
        let now = |p: &Path| std::fs::read_to_string(p).ok();
        let other = match seen {
            Some(s) if now(&s.path).as_ref() != Some(&s.text) => Some(s.path.as_path()),
            Some(s) if path.is_some_and(|p| p != s.path && p.exists()) => path,
            None if path.is_some_and(Path::exists) => path,
            _ => None,
        }?;
        let theirs = now(other).map(|t| toml::from_str::<Whose>(&t).map(|w| w.author).unwrap_or_default());
        Some(Clash { thing: thing.clone(), theirs })
    }

    /// Keep `book` in the folder and write the plugin in `lang` (module notes); then read
    /// the folder again. `order`: the load order, for the plugin's masters.
    pub fn save(&mut self, book: &Book, lang: Lang, order: &[String]) -> Result<Saved, String> {
        let changes = self.changes(book)?;
        let mut clashes: Vec<Clash> = changes.iter().filter_map(|(t, to)| self.clash(t, to.as_ref().map(|(p, _)| p.as_path()))).collect();
        let rules = self.rule_texts(book, &mut clashes)?;
        if !clashes.is_empty() {
            return Ok(Saved::Clashes(clashes));
        }
        // The plugin that these quests make must be writable before a file is touched.
        if self.place.remote.is_none() {
            plugin::write(book, lang, order)?;
        }
        let mut files = 0;
        for (sort, text) in &rules {
            put(&self.place.files[sort], text.as_bytes())?;
            files += 1;
        }
        for (thing, to) in &changes {
            let was = self.seen.get(thing).map(|s| s.path.clone());
            if let Some((path, text)) = to {
                put(path, text.as_bytes())?;
                files += 1;
            }
            if let Some(was) = was.filter(|w| to.as_ref().is_none_or(|(p, _)| p != w)) {
                std::fs::remove_file(&was).map_err(|e| format!("{}: {e}", was.display()))?;
                files += 1;
            }
        }
        // Ids another author took out since stay out; those back in here are in.
        let mut there = Folder::read(self.place.clone());
        let mut retired: BTreeSet<String> = there.kept.retired.union(&book.retired).cloned().collect();
        retired.retain(|i| !there.kept.quests.contains_key(i));
        if retired != there.kept.retired {
            let text = format!("# Quests taken out of this server (nvf-editor.exe): what a character still has of one is\n# forgotten as it comes in.\n{}", toml::to_string(&Retired { ids: retired }).map_err(|e| e.to_string())?);
            put(&self.place.package.join("retired.toml"), text.as_bytes())?;
            files += 1;
            there = Folder::read(self.place.clone());
        }
        // Two authors' files put side by side may have the same numbers.
        let mut all = there.kept.clone();
        if !all.settle_forms().is_empty() {
            for (_, to) in there.changes(&all)? {
                if let Some((path, text)) = to {
                    put(&path, text.as_bytes())?;
                    files += 1;
                }
            }
            there = Folder::read(self.place.clone());
        }
        *self = there;
        let plugin = self.write_plugin(lang, order)?;
        Ok(Saved::Done { files, plugin })
    }

    /// Write the plugin of what the folder has; whether it changed. A copy of a server's
    /// has none: that server writes it.
    pub fn write_plugin(&self, lang: Lang, order: &[String]) -> Result<bool, String> {
        if self.place.remote.is_some() {
            return Ok(false);
        }
        let (path, staged) = (self.place.plugin(), self.place.staged());
        let was = self.place.plugin_bytes();
        let bytes = plugin::write(&self.kept, lang, order)?;
        let gone = |p: &Path| if p.exists() { std::fs::remove_file(p).map_err(|e| format!("{}: {e}", p.display())) } else { Ok(()) };
        let there = std::fs::read(&path).ok();
        if there == bytes {
            gone(&staged)?;
        } else if self.place.aside {
            put(&staged, bytes.as_deref().unwrap_or_default())?;
        } else {
            match &bytes {
                Some(b) => put(&path, b)?,
                None => gone(&path)?,
            }
            gone(&staged)?;
        }
        Ok(was != bytes)
    }

    /// Whether the plugin in place is the one these quests make.
    pub fn plugin_is_right(&self, lang: Lang, order: &[String]) -> bool {
        self.place.remote.is_some() || plugin::write(&self.kept, lang, order).is_ok_and(|b| b == self.place.plugin_bytes())
    }

    /// After a clash: `mine` stays (the next save writes over the other's), or the other's
    /// comes into `book`.
    pub fn settle_clash(&mut self, thing: &Thing, mine: bool, book: &mut Book) {
        let there = Folder::read(self.place.clone());
        match there.seen.get(thing) {
            Some(s) => self.seen.insert(thing.clone(), s.clone()),
            None => self.seen.remove(thing),
        };
        match thing {
            Thing::Npc(k) => {
                set(&mut self.kept.npcs, k, there.kept.npcs.get(k));
                if !mine {
                    set(&mut book.npcs, k, there.kept.npcs.get(k));
                }
            }
            Thing::Point(k) => {
                set(&mut self.kept.points, k, there.kept.points.get(k));
                if !mine {
                    set(&mut book.points, k, there.kept.points.get(k));
                }
            }
            Thing::Site(k) => {
                set(&mut self.kept.sites, k, there.kept.sites.get(k));
                if !mine {
                    set(&mut book.sites, k, there.kept.sites.get(k));
                }
            }
            Thing::Chest(k) => {
                set(&mut self.kept.chests, k, there.kept.chests.get(k));
                if !mine {
                    set(&mut book.chests, k, there.kept.chests.get(k));
                }
            }
            Thing::Item(k) => {
                set(&mut self.kept.items, k, there.kept.items.get(k));
                if !mine {
                    set(&mut book.items, k, there.kept.items.get(k));
                }
            }
            Thing::Quest(k) => {
                set(&mut self.kept.quests, k, there.kept.quests.get(k));
                set(&mut self.kept.folders, k, there.kept.folders.get(k));
                if !mine {
                    set(&mut book.quests, k, there.kept.quests.get(k));
                    set(&mut book.folders, k, there.kept.folders.get(k));
                }
            }
            Thing::Row(k) => {
                match there.kept.rows.get(k) {
                    Some(r) => self.kept.rows.insert(k.clone(), r.clone()),
                    None => self.kept.rows.remove(k),
                };
                if !mine {
                    match there.kept.rows.get(k) {
                        Some(r) => book.rows.insert(k.clone(), r.clone()),
                        None => book.rows.remove(k),
                    };
                }
            }
            Thing::Retired => {}
        }
    }
}

fn set<T: Clone>(map: &mut BTreeMap<String, T>, key: &str, value: Option<&T>) {
    match value {
        Some(v) => map.insert(key.into(), v.clone()),
        None => map.remove(key),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Words;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvf-editor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn quest(book: &mut Book, id: &str) {
        let k = book.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::new("Sunny", ""));
        let mut q = Quest::new(id, &k);
        q.off = false;
        q.item = "GeckoHide".into();
        for w in [&mut q.name, &mut q.offer_say, &mut q.offer_answer, &mut q.done_say, &mut q.done_answer] {
            *w = Words::new("Text", "Текст");
        }
        q.form = book.free_form(&format!("quest:{id}"));
        book.quests.insert(id.into(), q);
    }

    #[test]
    fn a_server_s_rules_are_kept_beside_its_owner_s_hand() {
        let dir = std::env::temp_dir().join(format!("nvf-quests-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let server = dir.join("server");
        std::fs::create_dir_all(server.join("economy")).unwrap();
        std::fs::write(server.join("server.toml"), "[world]\nloot = 'economy/loot.toml'\nvendors = ''\nsafe-zones = 'world/zones.txt'\nspawn-points = 'players/points.toml'\n").unwrap();
        let loot = server.join("economy/loot.toml");
        std::fs::write(&loot, "[a]\nitems = ['X']\n\n[b]\nitems = ['Y']\n").unwrap();
        let mut f = Folder::read(Place::of_server(&dir).unwrap());
        assert_eq!(f.package.sorts, [Sort::Loot, Sort::Respawn].into(), "no older text file, no key left empty");
        let mut book = f.kept.clone();
        let id = |n: &str| (Sort::Loot, n.to_string());
        assert_eq!(book.rename_row(&id("a"), "my preset"), "my-preset");
        book.rows.insert((Sort::Respawn, "Camp".into()), Row::with(&[("place", &["GSMark"]), ("name", &["Camp"])]));
        // The owner wrote in another preset meanwhile: both stay.
        std::fs::write(&loot, "[a]\nitems = ['X']\n\n[b]\nitems = ['Y', 'Z'] # by hand\n").unwrap();
        assert!(matches!(f.save(&book, Lang::En, &[]), Ok(Saved::Done { files: 2, .. })));
        let text = std::fs::read_to_string(&loot).unwrap();
        assert!(text.contains("'Z'] # by hand") && text.contains("[my-preset]") && !text.contains("[a]"), "{text}");
        assert_eq!(f.kept.rows[&id("b")].list("items").len(), 2);
        // In the same one: it is asked whose stays.
        let mut book = f.kept.clone();
        book.rows.get_mut(&id("b")).unwrap().set("picks", "1");
        std::fs::write(&loot, text.replace("'Z'", "'W'")).unwrap();
        let Ok(Saved::Clashes(c)) = f.save(&book, Lang::En, &[]) else { panic!("no clash") };
        assert_eq!(c, [Clash { thing: Thing::Row(id("b")), theirs: Some(String::new()) }]);
        f.settle_clash(&c[0].thing, true, &mut book);
        assert!(matches!(f.save(&book, Lang::En, &[]), Ok(Saved::Done { files: 1, .. })));
        assert_eq!(f.kept.rows[&id("b")].text("picks"), "1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_book_is_kept_and_read_again() {
        let dir = temp("keep");
        let mut f = Folder::read(Place::beside(&dir));
        let mut b = Book::default();
        quest(&mut b, "hides");
        quest(&mut b, "eggs");
        b.folders.insert("eggs".into(), "goodsprings".into());
        // An NPC of one's own: the one thing of theirs that is in a plugin.
        let ivan = b.new_npc(crate::model::Record { edid: "GSEasyPete".into(), plugin: "FalloutNV.esm".into(), form: 0x104C7F }, Words::new("Ivan", "Иван"));
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 4, plugin: true }));
        assert_eq!(f.kept, b);
        assert!(f.place.package.join("quests/goodsprings/eggs.toml").is_file() && f.place.plugin().is_file());
        // What a quest pays and says is not in it.
        b.quests.get_mut("eggs").unwrap().offer_answer = Words::new("Other", "Другой");
        b.quests.get_mut("eggs").unwrap().caps = 10;
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 1, plugin: false }));
        // Nor are an NPC's level, health, route and what comes of its things.
        let body = b.npcs.get_mut(&ivan).unwrap().body.as_mut().unwrap();
        (body.level, body.health, body.wait, body.loot) = (12, 400, 20, true);
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 1, plugin: false }));
        assert_eq!(Folder::read(f.place.clone()).kept.npcs, b.npcs);
        // A draft is in no plugin.
        quest(&mut b, "draft");
        b.quests.get_mut("draft").unwrap().off = true;
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 1, plugin: false }));
        b.quests.remove("draft");
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 1, plugin: false }));
        // To another folder, and one taken out.
        b.folders.insert("eggs".into(), "primm".into());
        b.remove("hides");
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 4, plugin: false }));
        assert!(!f.place.package.join("quests/goodsprings/eggs.toml").exists() && f.place.package.join("quests/primm/eggs.toml").is_file());
        assert!(f.kept.retired.contains("hides") && f.plugin_is_right(Lang::Ru, &[]) && !f.plugin_is_right(Lang::En, &[]));
        assert!(!f.changed(&b));
        // What cannot be said touches no file.
        b.quests.get_mut("eggs").unwrap().offer_say = Words::default();
        assert!(f.save(&b, Lang::Ru, &[]).is_err());
        assert_eq!(Folder::read(f.place.clone()).kept.quests["eggs"].offer_say.en, "Text");
        // Without the NPC there is no plugin.
        b = f.kept.clone();
        b.npcs.remove(&ivan);
        assert_eq!(f.save(&b, Lang::Ru, &[]), Ok(Saved::Done { files: 1, plugin: true }));
        assert!(!f.place.plugin().exists() && f.plugin_is_right(Lang::Ru, &[]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn another_s_work_is_not_written_over() {
        let dir = temp("two");
        let mut b = Book::default();
        quest(&mut b, "hides");
        let mut ann = Folder::read(Place::beside(&dir));
        ann.save(&b, Lang::En, &[]).unwrap();
        let mut bob = Folder::read(Place::beside(&dir));
        let (mut anns, mut bobs) = (b.clone(), bob.kept.clone());
        // Each a quest of its own: both are there, and in the plugin.
        quest(&mut anns, "ann");
        quest(&mut bobs, "bob");
        ann.save(&anns, Lang::En, &[]).unwrap();
        assert!(matches!(bob.save(&bobs, Lang::En, &[]), Ok(Saved::Done { .. })));
        assert_eq!(bob.kept.quests.keys().collect::<Vec<_>>(), ["ann", "bob", "hides"]);
        assert!(bob.plugin_is_right(Lang::En, &[]));
        // Both change the same one: the second is told, and nothing of its is written.
        let (mut anns, mut bobs) = (bob.kept.clone(), bob.kept.clone());
        ann = Folder::read(Place::beside(&dir));
        anns.quests.get_mut("hides").unwrap().caps = 1;
        anns.quests.get_mut("hides").unwrap().author = "Ann".into();
        bobs.quests.get_mut("hides").unwrap().caps = 2;
        bobs.quests.get_mut("bob").unwrap().caps = 3;
        ann.save(&anns, Lang::En, &[]).unwrap();
        let clash = Clash { thing: Thing::Quest("hides".into()), theirs: Some("Ann".into()) };
        assert_eq!(bob.save(&bobs, Lang::En, &[]), Ok(Saved::Clashes(vec![clash.clone()])));
        assert_eq!(Folder::read(ann.place.clone()).kept.quests["bob"].caps, 0);
        let (mut keep, mut mine) = (bob.clone(), bobs.clone());
        bob.settle_clash(&clash.thing, false, &mut bobs);
        assert_eq!(bobs.quests["hides"].caps, 1);
        bob.save(&bobs, Lang::En, &[]).unwrap();
        assert_eq!((bob.kept.quests["hides"].caps, bob.kept.quests["bob"].caps), (1, 3));
        mine.quests.get_mut("bob").unwrap().caps = 3;
        keep.settle_clash(&clash.thing, true, &mut mine);
        keep.settle_clash(&Thing::Quest("bob".into()), true, &mut mine);
        keep.save(&mine, Lang::En, &[]).unwrap();
        assert_eq!(keep.kept.quests["hides"].caps, 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_server_s_folder_is_found() {
        let dir = temp("server");
        assert_eq!(Place::of_server(&dir), None);
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server");
        std::fs::create_dir_all(dir.join("server/scripts/quests")).unwrap();
        std::fs::copy(shipped.join("server.toml"), dir.join("server/server.toml")).unwrap();
        for f in ["package.toml", "main.luau"] {
            std::fs::copy(shipped.join("scripts/quests").join(f), dir.join("server/scripts/quests").join(f)).unwrap();
        }
        let p = Place::of_server(&dir).unwrap();
        assert_eq!(p.package, dir.join("server/scripts/quests"));
        assert!(p.data.is_some());
        assert_eq!(p.plugins, None, "the shipped one names none");
        for line in ["plugins = ['FalloutNV.esm', 'My Town.esp']", "plugins = 'FalloutNV.esm \"My Town.esp\"'"] {
            assert_eq!(named_plugins(&format!("[game]\n{line}").parse().unwrap()), Some(vec!["FalloutNV.esm".to_string(), "My Town.esp".into()]));
        }
        let f = Folder::read(p.clone());
        assert_eq!((f.package.there, f.package.on, f.package.lang, f.package.reads_files), (true, false, Some(Lang::En), true));
        Package::set(&p.package, "enabled", "true").unwrap();
        Package::set(&p.package, "lang", "\"ru\"").unwrap();
        let f = Folder::read(p);
        assert_eq!((f.package.on, f.package.lang), (true, Some(Lang::Ru)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The shipped quests are read as they are, and their plugin can be written in both
    /// languages.
    #[test]
    fn the_shipped_quests() {
        let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server/scripts/quests");
        let f = Folder::read(Place { package: at, ..Default::default() });
        assert!(f.problems.is_empty(), "{:?}", f.problems);
        assert_eq!((f.kept.quests.len(), f.kept.npcs.len()), (6, 2));
        assert!(f.kept.clone().settle_forms().is_empty());
        for (id, q) in &f.kept.quests {
            let mut settled = q.clone();
            settled.settle();
            assert_eq!(&settled, q);
            assert_eq!(f.kept.folders[id], "goodsprings");
        }
        for lang in [Lang::En, Lang::Ru] {
            let problems = crate::check::check(&f.kept, &f, lang, None);
            assert!(!problems.iter().any(|p| p.error), "{problems:?}");
            assert!(!crate::talk::Talk::of(&f.kept, lang).unwrap().topics.is_empty());
        }
    }
}
