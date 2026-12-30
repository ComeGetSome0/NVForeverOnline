//! The server's side of an author's work (`wire`, docs/design/online-server.md §26.264): it
//! says what it has, and takes what an author changed. The game's server gives it the
//! connections of its HTTP port and does what [`Then`] asks.
//!
//! - **Who**: a request signed with a key of `quest-authors.toml`. The word it is signed
//!   over is the server's own, good for [`NONCE_LIVES`] and once. A wrong signature waits
//!   [`Host::wrong_wait`] before its refusal.
//! - **What**: quests, NPCs, items and points, as their fields, and the server's rules (loot,
//!   merchants, events, safe zones, respawn points: `rows`) as keys their files may have; the files' names, the plugin and the
//!   author's name in a quest are the server's own doing, so a key gives no way to write
//!   anything else here.
//! - **Rules** are read by the server's own code before they are kept ([`Host::try_rules`]):
//!   what it would not start with is refused with its words.
//! - **Another's work**: each change names what it was made from ([`wire::mark`]); one that
//!   is something else by now is refused whole, and so is one with an error in it.
//! - **At once**: the quests and all that is said change as soon as they are kept (§26.276).
//!   Only the plugin with the NPCs and items of the authors' own waits beside its place for the
//!   server's next start ([`Place::aside`]), where there is another than the one loaded.

use crate::chests::{self, Chest};
use crate::authors::{Author, Authors};
use crate::folder::{Folder, Place, Saved, Thing};
use crate::graph::{Node, ANSWERS_MAX, NODES_MAX, USES_MAX};
use crate::model::{good_folder, good_id, now, Book, Carried, Kind, Lang, Npc, Quest, Record, Words, CARRIED_MAX, HEALTH_MAX, LEVEL_MAX, ROUTE_MAX};
use crate::items::{self, Item};
use crate::points::{self, Point};
use crate::sites::{self, Site};
use crate::rows::{self, Named, Sort};
use crate::wire::{self, Done, Put, Refused, There, VERSION};
use crate::{check, plugin};
use fnv_util::sha256;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long a word for a request is good, in seconds.
const NONCE_LIVES: u64 = 60;
/// The most quests and NPCs a server keeps for its authors, drafts too.
const MOST_THINGS: usize = 1000;
/// The longest text of a quest, in letters.
const MOST_TEXT: usize = 4000;
/// The longest Editor ID or name of a record.
const MOST_NAME: usize = 128;

/// The server's reading of the texts of its files of rules: what is wrong in them.
pub type TryRules = Box<dyn Fn(&BTreeMap<Sort, String>) -> Vec<String> + Send + Sync>;

pub struct Host {
    /// Its quests ([`Place::aside`] set).
    pub place: Place,
    /// `quest-authors.toml`.
    pub authors: PathBuf,
    /// The plugins the server runs, in its load order.
    pub order: Vec<String>,
    /// The SHA-256 of the quests' plugin it runs; `None`: it runs none.
    pub loaded: Option<[u8; 32]>,
    /// The restart's countdown, in seconds.
    pub warn_seconds: u32,
    /// How long a wrong signature waits.
    pub wrong_wait: Duration,
    /// Reads new rules before they are kept; none: whatever has the right keys is.
    pub try_rules: Option<TryRules>,
    secret: [u8; 32],
    /// The words used, and until when each would be good.
    used: Mutex<HashMap<String, u64>>,
    /// One change at a time.
    busy: Mutex<()>,
}

/// What the game's server does after an answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Then {
    /// Lines for its log: whether each is a warning.
    pub log: Vec<(bool, String)>,
    /// The quests' package is read again (`lua reload quests`).
    pub reload: bool,
    /// The files of rules that changed, or whose points moved: the server reads them again.
    pub rules: BTreeSet<Sort>,
    /// The server restarts for the authors' own NPCs and items: asked by this author.
    pub restart: Option<String>,
}

impl Then {
    fn say(warn: bool, text: impl Into<String>) -> Then {
        Then { log: vec![(warn, text.into())], ..Default::default() }
    }
}

/// An answer: its code, its text, and the key it is signed with.
struct Reply {
    code: u16,
    text: String,
    key: Option<(String, String)>,
}

impl Reply {
    fn plain(code: u16, text: impl Into<String>) -> Reply {
        Reply { code, text: text.into(), key: None }
    }
}

fn secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

fn toml_of(v: &impl Serialize) -> Result<String, String> {
    toml::to_string(v).map_err(|e| e.to_string())
}

impl Host {
    pub fn new(place: Place, authors: PathBuf, order: Vec<String>, loaded: Option<[u8; 32]>, warn_seconds: u32) -> Result<Host, String> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| format!("no random numbers from the system: {e}"))?;
        Ok(Host { place: Place { aside: true, ..place }, authors, order, loaded, warn_seconds, wrong_wait: Duration::from_secs(2), try_rules: None, secret, used: Mutex::default(), busy: Mutex::default() })
    }

    /// Answer the request `head` (its lines, no body); `r` holds what follows it.
    pub fn answer(&self, head: &str, from: &str, r: &mut impl Read, s: &mut impl Write) -> std::io::Result<Then> {
        let len = header(head, "content-length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        // A refusal is read by its sender only when all it was sending has been taken.
        let mut body = Vec::new();
        r.by_ref().take(len.min(wire::MOST)).read_to_end(&mut body)?;
        let (reply, then) = if len > wire::MOST {
            std::io::copy(&mut r.take(len - wire::MOST), &mut std::io::sink())?;
            (Reply::plain(413, "too big\n"), Then::default())
        } else {
            self.reply(head, from, &body)
        };
        let reason = match reply.code {
            200 => "OK",
            403 => "Forbidden",
            404 => "Not Found",
            409 => "Conflict",
            413 => "Content Too Large",
            422 => "Unprocessable Content",
            _ => "Internal Server Error",
        };
        write!(s, "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n", reply.code, reply.text.len())?;
        if let Some((key, nonce)) = &reply.key {
            write!(s, "{}: {}\r\n", wire::SIGN_HEADER, wire::sign_answer(key, nonce, reply.code, reply.text.as_bytes()))?;
        }
        write!(s, "\r\n{}", reply.text)?;
        s.flush()?;
        Ok(then)
    }

    fn reply(&self, head: &str, from: &str, body: &[u8]) -> (Reply, Then) {
        let mut parts = head.lines().next().unwrap_or("").split_whitespace();
        let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if (method, path) == ("GET", wire::NONCE) {
            return match self.nonce() {
                Ok(n) => (Reply::plain(200, n), Then::default()),
                Err(e) => (Reply::plain(500, "no word for a request\n"), Then::say(true, e)),
            };
        }
        let authors = match Authors::read(&self.authors) {
            Ok(a) => a,
            Err(e) => return (Reply::plain(500, "the server cannot read its authors\n"), Then::say(true, e)),
        };
        if authors.author.is_empty() {
            return (Reply::plain(404, "this server takes no quests: it has no authors\n"), Then::default());
        }
        let nonce = header(head, wire::NONCE_HEADER).unwrap_or("");
        let author = match self.author(&authors, head, nonce, method, path, body) {
            Ok(a) => a,
            Err((code, why)) => {
                std::thread::sleep(self.wrong_wait);
                return (Reply::plain(code, format!("{why}\n")), Then::say(true, format!("a request from {from} is refused: {why}")));
            }
        };
        let (code, text, then) = match (method, path) {
            ("GET", wire::ALL) => match toml_of(&self.there(&Folder::read(self.place.clone()), author)) {
                Ok(t) => (200, t, Then::say(false, format!("{} ({from}) reads the quests", author.name))),
                Err(e) => (500, "the quests cannot be sent\n".into(), Then::say(true, e)),
            },
            ("POST", wire::PUT) => self.put(author, from, body),
            _ => (404, "no such request\n".into(), Then::default()),
        };
        (Reply { code, text, key: Some((author.key.trim().into(), nonce.into())) }, then)
    }

    /// A word for a request: when it was given, chance, and the server's own mark on both,
    /// so nothing is kept for it until it is used.
    fn nonce(&self) -> Result<String, String> {
        let mut chance = [0u8; 12];
        getrandom::fill(&mut chance).map_err(|e| format!("no random numbers from the system: {e}"))?;
        let word = format!("{:x}-{}", secs(), sha256::to_hex(&chance));
        Ok(format!("{word}-{}", self.stamp(&word)))
    }

    fn stamp(&self, word: &str) -> String {
        sha256::to_hex(&wire::hmac(&self.secret, word.as_bytes())[..16])
    }

    /// Whose request it is.
    fn author<'a>(&self, authors: &'a Authors, head: &str, nonce: &str, method: &str, path: &str, body: &[u8]) -> Result<&'a Author, (u16, &'static str)> {
        let author = header(head, wire::KEY_HEADER).and_then(|id| authors.of_key(id)).ok_or((403, "this key is not one of this server's"))?;
        let signed = header(head, wire::SIGN_HEADER).unwrap_or("");
        if !wire::equal(signed, &wire::sign_request(author.key.trim(), nonce, method, path, body)) {
            return Err((403, "the request is not signed with its key"));
        }
        let old = (403, "the request came too late or a second time");
        let (word, mark) = nonce.rsplit_once('-').ok_or(old)?;
        let given = word.split('-').next().and_then(|t| u64::from_str_radix(t, 16).ok()).ok_or(old)?;
        let now = secs();
        if !wire::equal(mark, &self.stamp(word)) || now > given + NONCE_LIVES {
            return Err(old);
        }
        let mut used = self.used.lock().map_err(|_| old)?;
        used.retain(|_, until| *until >= now);
        if used.insert(nonce.to_string(), given + NONCE_LIVES).is_some() {
            return Err(old);
        }
        Ok(author)
    }

    fn lang(folder: &Folder) -> Lang {
        // As the package's Lua has it.
        folder.package.lang.unwrap_or(Lang::En)
    }

    /// Whether an NPC or an item of the authors' own is new or another than the server runs. One taken
    /// out waits for nothing: its record is in the plugin until the next start, and that is
    /// all.
    fn waits(&self) -> bool {
        self.place.plugin_bytes().is_some_and(|b| Some(sha256::digest(&b)) != self.loaded)
    }

    fn there(&self, folder: &Folder, author: &Author) -> There {
        let book = &folder.kept;
        let root = self.place.package.display().to_string();
        There {
            version: VERSION,
            author: author.name.clone(),
            restart: author.restart,
            waits: self.waits(),
            order: self.order.clone(),
            named: self.place.plugins.is_some(),
            // Paths as the package has them, not where the server keeps it.
            problems: folder.problems.iter().map(|p| p.replace(&root, "").trim_start_matches(['/', '\\']).to_string()).collect(),
            package: crate::folder::Package { lang: Some(Self::lang(folder)), ..folder.package.clone() },
            retired: book.retired.clone(),
            folders: book.folders.clone(),
            marks: wire::marks(book),
            npcs: book.npcs.values().cloned().collect(),
            quests: book.quests.values().cloned().collect(),
            points: book.points.values().cloned().collect(),
            sites: book.sites.values().cloned().collect(),
            chests: book.chests.values().cloned().collect(),
            items: book.items.values().cloned().collect(),
            rows: book.rows.iter().map(|(id, r)| Named::of(id, r)).collect(),
        }
    }

    /// Take an author's changes: the answer's code and text.
    fn put(&self, author: &Author, from: &str, body: &[u8]) -> (u16, String, Then) {
        let who = format!("{} ({from})", author.name);
        let refuse = |code: u16, r: Refused, why: String| (code, toml_of(&r).unwrap_or_default(), Then::say(true, format!("{who}: not taken: {why}")));
        let wrong = |why: Vec<Words>| {
            let text = why.iter().map(|w| w.en.as_str()).collect::<Vec<_>>().join("; ");
            refuse(422, Refused { why, ..Default::default() }, text)
        };
        let put: Put = match std::str::from_utf8(body).ok().and_then(|t| toml::from_str(t).ok()) {
            Some(p) => p,
            None => return wrong(vec![Words::new("The server cannot read what the editor sent", "Сервер не может прочитать то, что прислал редактор")]),
        };
        if put.version != VERSION {
            return wrong(vec![Words::new("The editor and the server are of different builds: update the editor", "Редактор и сервер из разных сборок: обнови редактор")]);
        }
        let Ok(_one) = self.busy.lock() else { return (500, "the server is busy\n".into(), Then::say(true, "a change before this one failed: restart the server")) };
        let mut folder = Folder::read(self.place.clone());
        let bad = shape(&put, &folder.kept);
        if !bad.is_empty() {
            return wrong(bad);
        }
        let clashes: Vec<String> = put.things().iter().filter(|t| wire::mark(&folder.kept, t) != put.marks.get(&wire::name_of(t)).cloned()).map(wire::name_of).collect();
        if !clashes.is_empty() {
            let why = format!("another author changed {} since", clashes.join(", "));
            return refuse(409, Refused { clashes, ..Default::default() }, why);
        }
        let book = changed(&folder.kept, &put, &author.name);
        let lang = Self::lang(&folder);
        let mut bad = self.errors(&book, &folder, lang);
        let mut rules: BTreeSet<Sort> = BTreeSet::new();
        match folder.rules_of(&book) {
            Ok(texts) => {
                rules.extend(texts.keys());
                bad.extend(self.try_rules.iter().filter(|_| !texts.is_empty()).flat_map(|t| t(&texts)).map(|e| Words::new(&e, &format!("Сервер не примет такое правило: {e}"))));
            }
            Err(e) => bad.push(Words::new(&e, &e)),
        }
        if !bad.is_empty() {
            return wrong(bad);
        }
        let files = match folder.save(&book, lang, &self.order) {
            Ok(Saved::Done { files, .. }) => files,
            // A file there that could not be read, or one written this moment.
            Ok(Saved::Clashes(c)) => {
                let clashes: Vec<String> = c.iter().map(|c| wire::name_of(&c.thing)).collect();
                let why = format!("files in the way: {}", clashes.join(", "));
                return refuse(409, Refused { clashes, ..Default::default() }, why);
            }
            Err(e) => return (500, "the server could not write the quests: its log says why\n".into(), Then::say(true, format!("{who}: {e}"))),
        };
        let waits = self.waits();
        // A point under a zone, a respawn or a capture may have moved.
        if !put.points.is_empty() {
            rules.extend(book.rows.iter().filter(|(_, r)| r.points().next().is_some()).map(|((s, _), _)| *s));
        }
        let quests = put.things().iter().any(|t| !matches!(t, Thing::Row(_)));
        let then = Then { reload: files > 0 && quests && folder.package.on, rules, restart: (put.restart && author.restart && waits).then(|| author.name.clone()), log: Vec::new() };
        let done = Done { files, now: then.reload || !then.rules.is_empty(), restart_in: then.restart.as_ref().map(|_| self.warn_seconds), there: self.there(&folder, author) };
        let names = |l: Vec<String>| if l.is_empty() { "nothing".to_string() } else { l.join(", ") };
        let line = format!(
            "{who} publishes {}{}; {files} files written; {}",
            names(put.quests.iter().map(|q| q.id.clone()).chain(put.npcs.iter().map(|n| format!("npc {}", n.key))).chain(put.points.iter().map(|p| format!("point {}", p.id))).chain(put.sites.iter().map(|s| format!("place {}", s.id))).chain(put.chests.iter().map(|c| format!("container {}", c.id))).chain(put.items.iter().map(|i| format!("item {}", i.id))).chain(put.rows.iter().map(|r| format!("{} {}", r.sort.word(), r.name))).collect()),
            if put.gone.is_empty() { String::new() } else { format!(", takes out {}", put.gone.join(", ")) },
            match (&then.restart, waits) {
                (Some(_), _) => "the server restarts for the authors' own NPCs and items",
                (None, true) => "at once, but the authors' own NPCs and items wait for the server's next start",
                (None, false) => "no restart needed",
            }
        );
        match toml_of(&done) {
            Ok(t) => (200, t, Then { log: vec![(false, line)], ..then }),
            Err(e) => (500, "the quests are kept, but the answer cannot be sent\n".into(), Then { log: vec![(false, line), (true, e)], ..then }),
        }
    }

    /// What keeps `book` off the server.
    fn errors(&self, book: &Book, folder: &Folder, lang: Lang) -> Vec<Words> {
        let mut out: Vec<Words> = check::check(book, folder, lang, None)
            .into_iter()
            .filter(|p| p.error)
            .map(|p| match p.quest {
                Some(q) => Words { en: format!("{q}: {}", p.text.en), ru: format!("{q}: {}", p.text.ru) },
                None => p.text,
            })
            .collect();
        // A new build of the server leaves the scripts it has as they are: those older than
        // the diagrams (§26.266) would leave such a quest out with a line in the log alone.
        let main = std::fs::read_to_string(self.place.package.join("main.luau"));
        if main.as_ref().is_ok_and(|m| !m.contains("lib/graph")) && book.live().any(|q| q.kind == Kind::Graph) {
            out.push(Words::new(
                "The server's scripts are older than quests of nodes: its owner copies scripts\\quests\\main.luau and lib of the new build and restarts it",
                "Скрипты сервера старее квестов на нодах: владелец сервера копирует scripts\\quests\\main.luau и lib из новой сборки и перезапускает сервер",
            ));
        }
        if main.as_ref().is_ok_and(|m| !m.contains("lib/dungeon")) && book.live().any(|q| q.kind == Kind::Dungeon) {
            out.push(Words::new(
                "The server's scripts are older than closed dungeons: its owner copies scripts\\quests\\main.luau and lib of the new build and restarts it",
                "Скрипты сервера старее закрытых данжей: владелец сервера копирует scripts\\quests\\main.luau и lib из новой сборки и перезапускает сервер",
            ));
        }
        if main.as_ref().is_ok_and(|m| !m.contains("lib/chests")) && !book.chests.is_empty() {
            out.push(Words::new(
                "The server's scripts are older than containers of the editor's: its owner copies scripts\\quests\\main.luau and lib of the new build and restarts it",
                "Скрипты сервера старее контейнеров из редактора: владелец сервера копирует scripts\\quests\\main.luau и lib из новой сборки и перезапускает сервер",
            ));
        }
        if main.as_ref().is_ok_and(|m| !m.contains("row_node.uses")) && book.live().any(|q| q.nodes.iter().any(|n| !n.uses.is_empty())) {
            out.push(Words::new(
                "The server's scripts are older than the goal to use a thing: its owner copies scripts\\quests\\main.luau and lib of the new build and restarts it",
                "Скрипты сервера старее цели «Активировать»: владелец сервера копирует scripts\\quests\\main.luau и lib из новой сборки и перезапускает сервер",
            ));
        }
        if main.as_ref().is_ok_and(|m| !m.contains("files(\"items\")")) && !book.items.is_empty() {
            out.push(Words::new(
                "The server's scripts are older than items of the editor's own: its owner copies scripts\\quests\\main.luau and lib of the new build and restarts it",
                "Скрипты сервера старее своих предметов: владелец сервера копирует scripts\\quests\\main.luau и lib из новой сборки и перезапускает сервер",
            ));
        }
        if main.is_ok_and(|m| !m.contains("lib/people")) && book.npcs.values().any(|n| n.own()) {
            out.push(Words::new(
                "The server's scripts are older than NPCs of the editor's own: its owner copies scripts\\quests\\main.luau and lib of the new build and restarts it",
                "Скрипты сервера старее своих NPC: владелец сервера копирует scripts\\quests\\main.luau и lib из новой сборки и перезапускает сервер",
            ));
        }
        // An NPC of a plugin the server does not load, or one who looks or is dressed as that
        // plugin has it, would leave the quests' plugin, and every quest with it, out at its
        // next start.
        let speaks: BTreeSet<&str> = book.live().flat_map(|q| q.topics().into_iter().map(|t| t.who)).collect();
        for n in book.npcs.values().filter(|n| n.own() || speaks.contains(n.key.as_str())) {
            let lacks: BTreeSet<&str> = n.plugins().into_iter().filter(|p| !p.is_empty() && !self.order.iter().any(|o| o.eq_ignore_ascii_case(p))).collect();
            for p in lacks {
                out.push(Words { en: format!("{}: the server has no plugin {p}", n.key), ru: format!("{}: на сервере нет плагина {p}", n.key) });
            }
        }
        for c in book.chests.values().filter(|c| !self.order.iter().any(|o| o.eq_ignore_ascii_case(&c.like.plugin))) {
            let p = &c.like.plugin;
            out.push(Words { en: format!("{}: the server has no plugin {p}", c.id), ru: format!("{}: на сервере нет плагина {p}", c.id) });
        }
        // An item looks as that plugin's does.
        for i in book.items.values().filter(|i| !i.like.plugin.is_empty() && !self.order.iter().any(|o| o.eq_ignore_ascii_case(&i.like.plugin))) {
            let p = &i.like.plugin;
            out.push(Words { en: format!("{}: the server has no plugin {p}", i.id), ru: format!("{}: на сервере нет плагина {p}", i.id) });
        }
        for q in book.live() {
            let of: BTreeSet<&str> = q.nodes.iter().flat_map(|n| &n.uses).flat_map(|u| [u.thing.plugin.as_str(), u.like.plugin.as_str()]).filter(|p| !p.is_empty()).collect();
            for p in of.into_iter().filter(|p| !self.order.iter().any(|o| o.eq_ignore_ascii_case(p))) {
                out.push(Words { en: format!("{}: the server has no plugin {p}", q.id), ru: format!("{}: на сервере нет плагина {p}", q.id) });
            }
        }
        out
    }
}

/// `kept` with an author's changes in it, in `name`'s name.
fn changed(kept: &Book, put: &Put, name: &str) -> Book {
    let mut book = kept.clone();
    for n in &put.npcs {
        let form = kept.npcs.get(&n.key).map_or(n.form, |old| old.form);
        let mut n = Npc { form, ..n.clone() };
        n.trim();
        n.settle();
        book.npcs.insert(n.key.clone(), n);
    }
    let when = now();
    for p in &put.points {
        book.points.insert(p.id.clone(), Point { author: name.into(), made: when.clone(), ..p.clone() });
    }
    for s in &put.sites {
        book.sites.insert(s.id.clone(), Site { author: name.into(), made: when.clone(), ..s.clone() });
    }
    for c in &put.chests {
        book.chests.insert(c.id.clone(), Chest { author: name.into(), made: when.clone(), ..c.clone() });
    }
    for i in &put.items {
        let mut i = i.clone();
        i.trim();
        if let Some(old) = kept.items.get(&i.id) {
            i.form = old.form;
        }
        book.items.insert(i.id.clone(), Item { author: name.into(), made: when.clone(), ..i });
    }
    for r in &put.rows {
        book.rows.insert(r.id(), r.row());
    }
    for q in &put.quests {
        let mut q = q.clone();
        q.trim();
        q.settle();
        match put.folders.get(&q.id) {
            Some(f) if !f.is_empty() => book.folders.insert(q.id.clone(), f.clone()),
            _ => book.folders.remove(&q.id),
        };
        if let Some(old) = kept.quests.get(&q.id) {
            q.form = old.form;
        }
        q.author = name.into();
        q.edited.clone_from(&when);
        book.retired.remove(&q.id);
        book.quests.insert(q.id.clone(), q);
    }
    let mut gone: Vec<Thing> = put.gone.iter().filter_map(|n| wire::thing_of(n)).collect();
    gone.sort_by_key(crate::merge::last);
    for t in &gone {
        crate::merge::take(&mut book, &Book::default(), t);
    }
    // The numbers are the server's to give: two of one number get their own here.
    book.settle_forms();
    book
}

/// Its topics' Editor IDs, those that are not used too.
fn topics(q: &Quest) -> Vec<&String> {
    [&q.offer, &q.to, &q.done].into_iter().chain(q.nodes.iter().flat_map(|n| std::iter::once(&n.topic).chain(n.answers.iter().map(|a| &a.topic)))).collect()
}

/// Whether the nodes of `q` can be nodes: their names, how many of each thing, the numbers.
fn nodes_fit(q: &Quest) -> bool {
    let short = |s: &String| s.chars().count() <= MOST_NAME && !s.chars().any(char::is_control);
    let number = |n: i64| (0..=1_000_000_000).contains(&n);
    let things = |l: &[(String, i64)]| l.len() <= 64 && l.iter().all(|(s, n)| short(s) && number(*n));
    let list = |l: &[String]| l.len() <= 64 && l.iter().all(short);
    let record = |r: &Record| short(&r.edid) && short(&r.plugin) && r.form <= 0xFF_FFFF;
    let mut ids = BTreeSet::new();
    q.nodes.len() <= NODES_MAX
        && q.nodes.iter().all(|n| {
            good_id(&n.id)
                && ids.insert(&n.id)
                && [&n.npc, &n.item, &n.next, &n.point, &n.skill, &n.after].into_iter().all(short)
                && [&n.target, &n.part, &n.names, &n.perks].into_iter().all(|l| list(l))
                && [&n.spawn, &n.items, &n.has, &n.take, &n.give].into_iter().all(|l| things(l))
                && [n.count, n.radius, n.caps, n.xp, n.level, n.skill_min].into_iter().all(number)
                && n.uses.len() <= USES_MAX
                && n.uses.iter().all(|u| short(&u.point) && record(&u.thing) && record(&u.like))
                && n.answers.len() <= ANSWERS_MAX
                && n.answers.iter().all(|a| [&a.next, &a.skill, &a.after].into_iter().all(short) && [&a.has, &a.take, &a.give].into_iter().all(|l| things(l)) && [a.level, a.skill_min, a.caps, a.xp].into_iter().all(number))
        })
}

/// What cannot be a quest's or an NPC's whatever its author wants: names that are no file's,
/// Editor IDs that are none, texts too long.
fn shape(put: &Put, kept: &Book) -> Vec<Words> {
    let mut out = Vec::new();
    let mut bad = |what: &str, en: &str, ru: &str| {
        let what: String = what.chars().take(40).collect();
        out.push(Words { en: format!("{what:?}: {en}"), ru: format!("{what:?}: {ru}") });
    };
    let edid = |s: &str| s.len() <= MOST_NAME && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let short = |s: &str| s.chars().count() <= MOST_NAME && !s.chars().any(char::is_control);
    let text = |w: &Words| [&w.en, &w.ru].iter().all(|t| t.chars().count() <= MOST_TEXT);
    let ids = put.npcs.iter().map(|n| &n.key).chain(put.quests.iter().map(|q| &q.id)).chain(put.points.iter().map(|p| &p.id)).chain(put.sites.iter().map(|s| &s.id)).chain(put.chests.iter().map(|c| &c.id)).chain(put.items.iter().map(|i| &i.id)).cloned();
    let mut seen = BTreeSet::new();
    for (id, name) in ids.map(|i| (i.clone(), i)).chain(put.gone.iter().filter(|n| !matches!(wire::thing_of(n), Some(Thing::Row(_)))).map(|n| (n.split_once(':').map_or("", |x| x.1).to_string(), n.clone()))) {
        if !good_id(&id) {
            bad(&name, "not a name for a file", "не подходит для имени файла");
        }
    }
    for t in put.things() {
        if !seen.insert(wire::name_of(&t)) {
            bad(&wire::name_of(&t), "it comes twice", "прислано дважды");
        }
    }
    for r in &put.rows {
        if !rows::good_name(r.sort, &r.name) || !r.row().fits(r.sort) {
            bad(&r.name, "this rule is not as it should be", "неверное правило сервера");
        }
    }
    if rows::SORTS.iter().any(|s| kept.rows.keys().filter(|(k, _)| k == s).count() + put.rows.iter().filter(|r| r.sort == *s).count() > rows::MOST) {
        bad("rules", "too many for one server", "слишком много для одного сервера");
    }
    for (id, f) in &put.folders {
        if !good_folder(f) {
            bad(id, "its folder's name is no folder's", "имя папки не подходит");
        }
    }
    // A plugin of the load order, and not the editor's: its records are told in full.
    let plugin = |p: &str| {
        let low = p.to_ascii_lowercase();
        short(p) && !p.contains(['/', '\\', ':']) && (low.ends_with(".esm") || low.ends_with(".esp")) && low != plugin::NAME.to_ascii_lowercase()
    };
    for n in &put.npcs {
        if let Some(b) = &n.body {
            let number = |n: i64| (0..=10_000_000).contains(&n);
            // One of the authors' own is of this very plugin, and known by its name.
            let item = |i: &Carried| short(&i.edid) && (plugin(&i.plugin) || items::own(&i.edid).is_some_and(good_id)) && number(i.count);
            if !short(&b.point) || !number(b.wander) || !number(b.respawn) || !short(&b.like.edid) || !plugin(&b.like.plugin) || b.items.len() > CARRIED_MAX || !b.items.iter().all(item) || b.route.len() > ROUTE_MAX || !b.route.iter().all(|p| good_id(p)) || !(0..=LEVEL_MAX).contains(&b.level) || !(0..=HEALTH_MAX).contains(&b.health) || !(0..=86_400).contains(&b.wait) {
                bad(&n.key, "what this NPC is like is not as it should be", "неверное описание своего NPC");
            }
        }
        if !short(&n.npc) || !edid(&n.status) || !(n.own() || plugin(&n.plugin)) {
            bad(&n.key, "its record's names are not as they should be", "неверные имена записи NPC");
        }
        if ![&n.name, &n.greeting, &n.status_say, &n.status_answer].into_iter().all(text) {
            bad(&n.key, "a text is too long", "слишком длинный текст");
        }
    }
    for p in &put.points {
        if !p.fits() || p.cell.is_empty() || p.name.is_empty() || ![&p.name, &p.cell, &p.place].into_iter().all(|s| short(s)) {
            bad(&p.id, "this point is no place of the world", "эта точка не место в мире");
        }
    }
    if kept.points.keys().chain(put.points.iter().map(|p| &p.id)).collect::<BTreeSet<_>>().len() > points::MOST {
        bad("points", "too many for one server", "слишком много для одного сервера");
    }
    for s in &put.sites {
        if !s.fits(&short, &edid) {
            bad(&s.id, "this place is not as it should be", "неверное описание места");
        }
    }
    if kept.sites.keys().chain(put.sites.iter().map(|s| &s.id)).collect::<BTreeSet<_>>().len() > sites::MOST {
        bad("places", "too many for one server", "слишком много для одного сервера");
    }
    for c in &put.chests {
        if !c.fits(&short, &plugin) {
            bad(&c.id, "this container is not as it should be", "неверное описание контейнера");
        }
    }
    if kept.chests.keys().chain(put.chests.iter().map(|c| &c.id)).collect::<BTreeSet<_>>().len() > chests::MOST {
        bad("containers", "too many for one server", "слишком много для одного сервера");
    }
    for i in &put.items {
        if !i.fits(&short, &plugin) {
            bad(&i.id, "this item is not as it should be", "неверное описание предмета");
        }
    }
    if kept.items.keys().chain(put.items.iter().map(|i| &i.id)).collect::<BTreeSet<_>>().len() > items::MOST {
        bad("items", "too many for one server", "слишком много для одного сервера");
    }
    for q in &put.quests {
        if q.dungeon.as_ref().is_some_and(|d| !d.fits(&short) || !d.tiers.iter().all(|t| text(&t.name))) {
            bad(&q.id, "its dungeon is not as it should be", "неверное описание данжа");
        }
        let ids = topics(q);
        let things = |l: &'_ [(String, i64)]| l.iter().map(|i| i.0.clone()).collect::<Vec<_>>();
        let names = [&q.giver, &q.receiver, &q.item, &q.terms.after, &q.terms.faction].into_iter().chain(&q.target).chain(&q.part).chain(&q.names).chain(&q.perks).cloned().chain(things(&q.items));
        let lists = [q.target.len(), q.part.len(), q.names.len(), q.items.len(), q.perks.len()];
        if !nodes_fit(q) {
            bad(&q.id, "its diagram is not as it should be", "неверная схема квеста");
        }
        if !ids.iter().copied().all(|s| edid(s)) || !names.into_iter().all(|s| short(&s)) || lists.iter().any(|n| *n > 64) {
            bad(&q.id, "a name in it is not as it should be", "неверное имя внутри квеста");
        }
        if ![&q.name, &q.item_name, &q.target_name, &q.offer_say, &q.offer_answer, &q.to_say, &q.to_answer, &q.done_say, &q.done_answer].into_iter().chain(q.nodes.iter().flat_map(Node::texts)).all(text) {
            bad(&q.id, "a text is too long", "слишком длинный текст");
        }
        // Another quest's topic would do both at once.
        for topic in ids.into_iter().filter(|t| !t.is_empty()) {
            let theirs = |o: &crate::model::Quest| o.id != q.id && topics(o).into_iter().any(|t| t.eq_ignore_ascii_case(topic));
            if kept.quests.values().filter(|o| !put.quests.iter().any(|p| p.id == o.id)).chain(&put.quests).any(theirs) {
                bad(&q.id, "its topic is another quest's", "его тема диалога занята другим квестом");
            }
        }
        if !q.terms.fits() || [q.count, q.caps, q.xp].into_iter().chain(q.items.iter().map(|i| i.1)).any(|n| !(0..=1_000_000_000).contains(&n)) {
            bad(&q.id, "a number is below 0 or too big", "число меньше нуля или слишком большое");
        }
    }
    if kept.quests.len() + put.quests.len() > MOST_THINGS || kept.npcs.len() + put.npcs.len() > MOST_THINGS {
        bad("quests", "too many for one server", "слишком много для одного сервера");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Quest, Words};

    const PACKAGE: &str = "enabled = true\n[config]\nlang = \"ru\"\n";

    fn host(test: &str) -> Host {
        let dir = std::env::temp_dir().join(format!("nvf-quests-host-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let place = Place { package: dir.join("quests"), mods: dir.join("mods"), server: true, scripts: true, ..Default::default() };
        std::fs::create_dir_all(&place.package).unwrap();
        std::fs::write(place.package.join("package.toml"), PACKAGE).unwrap();
        std::fs::write(place.package.join("main.luau"), "nvf.files").unwrap();
        let authors = dir.join("quest-authors.toml");
        let mut a = Authors::default();
        a.add("Anna").unwrap();
        a.add("Bob").unwrap();
        a.set_restart("Bob", true);
        a.write(&authors).unwrap();
        let mut h = Host::new(place, authors, vec!["FalloutNV.esm".into()], None, 300).unwrap();
        h.wrong_wait = Duration::ZERO;
        h
    }

    fn key(h: &Host, name: &str) -> String {
        Authors::read(&h.authors).unwrap().named(name).unwrap().key.clone()
    }

    fn send(h: &Host, head: &str, body: &[u8]) -> (u16, String, String, Then) {
        let mut out = Vec::new();
        let then = h.answer(&format!("{head}Content-Length: {}\r\n", body.len()), "test", &mut &body[..], &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (head.split(' ').nth(1).unwrap().parse().unwrap(), body.into(), header(head, wire::SIGN_HEADER).unwrap_or("").into(), then)
    }

    fn head(key: &str, nonce: &str, method: &str, path: &str, body: &[u8]) -> String {
        format!("{method} {path} HTTP/1.1\r\n{}: {}\r\n{}: {nonce}\r\n{}: {}\r\n", wire::KEY_HEADER, wire::key_id(key), wire::NONCE_HEADER, wire::SIGN_HEADER, wire::sign_request(key, nonce, method, path, body))
    }

    /// A request as the editor makes it.
    fn ask(h: &Host, key: &str, method: &str, path: &str, body: &str) -> (u16, String, Then) {
        let nonce = send(h, "GET /quests/nonce HTTP/1.1\r\n", b"").1;
        let (code, text, sign, then) = send(h, &head(key, &nonce, method, path, body.as_bytes()), body.as_bytes());
        if code != 403 {
            assert_eq!(sign, wire::sign_answer(key, &nonce, code, text.as_bytes()));
        }
        (code, text, then)
    }

    fn all(h: &Host, key: &str) -> There {
        let (code, text, _) = ask(h, key, "GET", wire::ALL, "");
        assert_eq!(code, 200, "{text}");
        toml::from_str(&text).unwrap()
    }

    fn put(h: &Host, key: &str, p: &Put) -> (u16, String, Then) {
        ask(h, key, "POST", wire::PUT, &toml::to_string(p).unwrap())
    }

    fn with_quest(there: &There, id: &str) -> Book {
        let mut b = there.book();
        let k = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::new("Sunny", "Санни"));
        let mut q = Quest::new(id, &k);
        q.off = false;
        q.item = "GeckoHide".into();
        q.author = "somebody else".into();
        for w in [&mut q.name, &mut q.offer_say, &mut q.offer_answer, &mut q.done_say, &mut q.done_answer] {
            *w = Words::new("Text", "Текст");
        }
        q.form = b.free_form(&format!("quest:{id}"));
        b.quests.insert(id.into(), q);
        b
    }

    #[test]
    fn rules_are_changed_in_their_files_and_read_by_the_server_first() {
        use crate::rows::Row;
        let mut h = host("rules");
        let (anna, bob) = (key(&h, "Anna"), key(&h, "Bob"));
        let at = |n: &str| h.place.package.join("..").join(n);
        let (loot, zones) = (at("loot.toml"), at("zones.toml"));
        std::fs::write(&loot, "# ours\n[box]\nitems = ['Caps001 5'] # few\n\n# for Chet\n[guns]\nitems = ['A']\n").unwrap();
        // With no file of merchants in its settings it takes none; zones have no file yet.
        h.place.files = [(Sort::Loot, loot.clone()), (Sort::Zone, zones.clone())].into();
        h.try_rules = Some(Box::new(|t| t.get(&Sort::Loot).filter(|t| t.contains("Bad")).map(|_| "loot: Bad is bad".to_string()).into_iter().collect()));
        let there = all(&h, &anna);
        assert_eq!((there.rows.len(), there.package.sorts.len()), (2, 2));
        let id = |s: Sort, n: &str| (s, n.to_string());
        let mut mine = there.book();
        mine.rows.get_mut(&id(Sort::Loot, "box")).unwrap().set_list("items", vec!["Bad".into()]);
        let (code, text, then) = put(&h, &anna, &Put::of(&there, &mine));
        assert!(code == 422 && text.contains("Bad is bad") && then.rules.is_empty(), "{text}");
        mine.rows.get_mut(&id(Sort::Loot, "box")).unwrap().set_list("items", vec!["Caps001 9".into()]);
        mine.rows.insert(id(Sort::Zone, "Camp"), Row::with(&[("cell", &["GSSaloon"]), ("name", &["Camp"])]));
        let (code, text, then) = put(&h, &anna, &Put::of(&there, &mine));
        assert_eq!((code, then.reload, then.rules), (200, false, [Sort::Loot, Sort::Zone].into()), "{text}");
        assert_eq!(std::fs::read_to_string(&loot).unwrap(), "# ours\n[box]\nitems = [\n  'Caps001 9',\n] # few\n\n# for Chet\n[guns]\nitems = ['A']\n");
        assert_eq!(std::fs::read_to_string(&zones).unwrap(), "zones = [\n  { cell = \"GSSaloon\", name = \"Camp\" },\n]\n");
        // The same preset changed by another who had not seen it; another preset is free.
        let mut other = there.book();
        other.rows.get_mut(&id(Sort::Loot, "box")).unwrap().set_list("items", vec!["Caps001 1".into()]);
        assert_eq!(put(&h, &bob, &Put::of(&there, &other)).0, 409);
        let mut other = there.book();
        other.rows.remove(&id(Sort::Loot, "guns"));
        assert_eq!(put(&h, &bob, &Put::of(&there, &other)).0, 200);
        assert_eq!(all(&h, &anna).rows.len(), 2);
        let mut other = all(&h, &bob).book();
        other.rows.insert(id(Sort::Vendor, "chet"), Row::with(&[("merchant", &["GSChet"])]));
        assert_eq!(put(&h, &bob, &Put::of(&all(&h, &bob), &other)).0, 422, "no file for merchants");
        // A key that is none of the file's, and a name that would be.
        for (name, row) in [("x", Row::with(&[("run", &["1"])])), ("two words", Row::with(&[("items", &["A"])]))] {
            let p = Put { version: VERSION, rows: vec![Named::of(&id(Sort::Loot, name), &row)], ..Default::default() };
            assert_eq!(put(&h, &bob, &p).0, 422);
        }
    }

    #[test]
    fn a_dungeon_is_put_with_its_place() {
        let h = host("places");
        let anna = key(&h, "Anna");
        let there = all(&h, &anna);
        let mut b = with_quest(&there, "cellar");
        let q = b.quests.get_mut("cellar").unwrap();
        (q.kind, q.item) = (Kind::Dungeon, String::new());
        q.settle();
        let d = q.dungeon.as_mut().unwrap();
        (d.places, d.tiers[0].packs) = (vec!["hole".into()], vec![vec!["FakeGanger".into()]]);
        for id in ["in", "foe"] {
            b.points.insert(id.into(), Point { id: id.into(), name: id.into(), cell: "FakeCellar".into(), ..Default::default() });
        }
        b.sites.insert("hole".into(), Site { id: "hole".into(), name: "Hole".into(), cell: "FakeCellar".into(), enter: "in".into(), spawns: vec!["foe".into()], ..Default::default() });
        // Scripts that know no dungeons would leave it out without a word.
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/graph lib/people").unwrap();
        let (code, text, _) = put(&h, &anna, &Put::of(&there, &b));
        assert!(code == 422 && text.contains("older than closed dungeons"), "{text}");
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/graph lib/people lib/dungeon").unwrap();
        let (code, text, then) = put(&h, &anna, &Put::of(&there, &b));
        assert!(code == 200 && then.reload, "{text}");
        let one = toml::from_str::<Done>(&text).unwrap().there;
        assert_eq!((one.sites[0].author.as_str(), one.sites[0].enter.as_str()), ("Anna", "in"));
        assert!(h.place.package.join("places/hole.toml").is_file());
        // A place that is none is not taken; with its dungeon gone it goes too.
        let mut bad = one.book();
        bad.sites.get_mut("hole").unwrap().enter = "ref:a b".into();
        assert_eq!(put(&h, &anna, &Put::of(&one, &bad)).0, 422);
        let mut b = one.book();
        b.remove("cellar");
        b.sites.clear();
        b.points.clear();
        assert_eq!(put(&h, &anna, &Put::of(&one, &b)).0, 200);
        assert!(!h.place.package.join("places/hole.toml").exists() && all(&h, &anna).points.is_empty());
    }

    #[test]
    fn a_container_is_put_filled_by_a_preset_and_taken_away() {
        use crate::model::Record;
        let h = host("chests");
        let (anna, bob) = (key(&h, "Anna"), key(&h, "Bob"));
        let there = all(&h, &anna);
        let mut b = there.book();
        b.points.insert("yard".into(), Point { id: "yard".into(), name: "Yard".into(), cell: "WastelandNV".into(), ..Default::default() });
        let like = Record { edid: "FakeCrate".into(), plugin: "FalloutNV.esm".into(), form: 0x99 };
        b.chests.insert("crate".into(), Chest { id: "crate".into(), name: "Crate".into(), like, point: "yard".into(), author: "somebody else".into(), ..Default::default() });
        assert!(matches!(b.by_point("yard").next(), Some(crate::model::By::Chest(_))));
        // Scripts that know no containers would leave it out without a word.
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/people").unwrap();
        let (code, text, _) = put(&h, &anna, &Put::of(&there, &b));
        assert!(code == 422 && text.contains("older than containers"), "{text}");
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/people lib/chests").unwrap();
        // One of a plugin the server has not, and one that is no container's description.
        let mut bad = b.clone();
        bad.chests.get_mut("crate").unwrap().like.plugin = "Other.esp".into();
        let (code, text, _) = put(&h, &anna, &Put::of(&there, &bad));
        assert!(code == 422 && text.contains("no plugin Other.esp"), "{text}");
        bad.chests.get_mut("crate").unwrap().refill = -5;
        assert_eq!(put(&h, &anna, &Put::of(&there, &bad)).0, 422);
        let (code, text, then) = put(&h, &anna, &Put::of(&there, &b));
        assert!(code == 200 && then.reload, "{text}");
        let one = toml::from_str::<Done>(&text).unwrap().there;
        assert_eq!((one.chests[0].author.as_str(), one.chests[0].refill), ("Anna", crate::chests::REFILL));
        assert!(h.place.package.join("chests/crate.toml").is_file());
        // Two authors change the same one: the second is told, and what each did stays whole.
        let (mut hers, mut his) = (one.book(), one.book());
        hers.chests.get_mut("crate").unwrap().refill = 5;
        his.chests.get_mut("crate").unwrap().refill = 9;
        assert_eq!(put(&h, &anna, &Put::of(&one, &hers)).0, 200);
        assert_eq!(put(&h, &bob, &Put::of(&one, &his)).0, 409);
        let now = all(&h, &bob);
        let (_, clashes) = crate::merge::merge(&one.book(), &his, &now.book());
        assert_eq!((clashes[0].thing.clone(), clashes[0].theirs.as_deref()), (Thing::Chest("crate".into()), Some("Anna")));
        // It goes with its point.
        let mut b = now.book();
        b.chests.clear();
        b.points.clear();
        assert_eq!(put(&h, &anna, &Put::of(&now, &b)).0, 200);
        let last = all(&h, &anna);
        assert!(last.points.is_empty() && last.chests.is_empty() && !h.place.package.join("chests/crate.toml").exists());
    }

    #[test]
    fn an_item_is_put_with_its_quest_and_waits_for_a_restart() {
        use crate::model::Record;
        let mut h = host("items");
        let (anna, bob) = (key(&h, "Anna"), key(&h, "Bob"));
        let there = all(&h, &anna);
        let mut b = with_quest(&there, "post");
        let id = b.new_item(Words::new(" Letter ", ""));
        let i = b.items.get_mut(&id).unwrap();
        (i.like, i.mesh, i.author) = (Record { edid: "FakeNote".into(), plugin: "FalloutNV.esm".into(), form: 9 }, "fake\\note.nif".into(), "somebody else".into());
        b.quests.get_mut("post").unwrap().item = b.items[&id].edid();
        // Scripts that know no such items would offer the quest before they are there.
        let (code, text, _) = put(&h, &anna, &Put::of(&there, &b));
        assert!(code == 422 && text.contains("older than items"), "{text}");
        std::fs::write(h.place.package.join("main.luau"), "nvf.files files(\"items\")").unwrap();
        let refused = |f: &dyn Fn(&mut Item)| {
            let mut bad = b.clone();
            f(bad.items.get_mut(&id).unwrap());
            let (code, text, _) = put(&h, &anna, &Put::of(&there, &bad));
            assert_eq!(code, 422, "{text}");
            text
        };
        assert!(refused(&|i| i.like.plugin = "Other.esp".into()).contains("no plugin Other.esp"));
        assert!(refused(&|i| i.mesh = "..\\..\\a.nif".into()).contains("not as it should be"));
        assert!(refused(&|i| i.value = -1).contains("not as it should be"));
        let (code, text, then) = put(&h, &bob, &Put { restart: true, ..Put::of(&there, &b) });
        assert_eq!((code, then.reload, then.restart.as_deref()), (200, true, Some("Bob")), "{text}");
        let one = toml::from_str::<Done>(&text).unwrap().there;
        assert!(one.waits && h.place.package.join("items/letter.toml").is_file());
        assert_eq!((one.items[0].author.as_str(), one.items[0].name.en.as_str()), ("Bob", "Letter"));
        // The server started again with it: nothing waits. While a quest asks for it, it stays.
        h.place.put_staged().unwrap();
        h.loaded = h.place.plugin_bytes().map(|b| sha256::digest(&b));
        let one = all(&h, &anna);
        assert!(!one.waits);
        let mut b = one.book();
        b.items.clear();
        assert_eq!(put(&h, &anna, &Put::of(&one, &b)).0, 200);
        assert_eq!(all(&h, &anna).items.len(), 1);
        b.remove("post");
        assert_eq!(put(&h, &anna, &Put::of(&all(&h, &anna), &b)).0, 200);
        assert!(all(&h, &anna).items.is_empty() && !h.place.package.join("items/letter.toml").exists());
    }

    #[test]
    fn points_are_put_moved_and_taken_away() {
        use crate::graph::Step;
        let h = host("points");
        let (anna, bob) = (key(&h, "Anna"), key(&h, "Bob"));
        let there = all(&h, &anna);
        // A quest that goes to a point put in the editor: both come together.
        let mut b = with_quest(&there, "walk");
        let id = b.free_point("Лагерь у реки");
        assert_eq!(id, "lager_u_reki");
        b.points.insert(id.clone(), Point { id: id.clone(), name: "Лагерь у реки".into(), cell: "WastelandNV".into(), x: 10.5, author: "somebody else".into(), ..Default::default() });
        let q = b.quests.get_mut("walk").unwrap();
        (q.kind, q.item) = (Kind::Graph, String::new());
        let k = b.npcs.keys().next().unwrap().clone();
        for s in [Step::Talk, Step::Go, Step::End] {
            q.add_node(s, 0, 0);
        }
        let n = &mut q.nodes;
        (n[0].npc, n[0].ask, n[0].line) = (k, Words::new("Work?", "Работа?"), Words::new("Go.", "Иди."));
        n[0].answers = vec![crate::graph::Answer { say: Words::new("Yes.", "Да."), next: "n2".into(), ..Default::default() }];
        (n[1].point, n[1].next, n[2].xp) = (id.clone(), "n3".into(), 5);
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/graph lib/people").unwrap();
        let (code, text, _) = put(&h, &anna, &Put::of(&there, &b));
        assert_eq!(code, 200, "{text}");
        let one = toml::from_str::<Done>(&text).unwrap().there;
        assert_eq!((one.points[0].author.as_str(), one.points[0].x), ("Anna", 10.5));
        assert_eq!(points::read(&h.place.package)[&id].cell, "WastelandNV");
        let mut b = one.book();
        b.points.get_mut(&id).unwrap().x = 20.0;
        let p = Put::of(&one, &b);
        assert_eq!((p.points.len(), p.quests.len(), p.marks.len()), (1, 0, 1));
        let (code, text, then) = put(&h, &bob, &p);
        assert!(code == 200 && then.reload, "{text}");
        // Anna saw it where it was.
        b.points.get_mut(&id).unwrap().x = 30.0;
        let (code, text, _) = put(&h, &anna, &Put::of(&one, &b));
        assert_eq!((code, toml::from_str::<Refused>(&text).unwrap().clashes), (409, vec![format!("point:{id}")]));
        // While a quest goes by it, it stays; a place that is none is not taken.
        let two = all(&h, &anna);
        b = two.book();
        b.points.clear();
        assert_eq!(put(&h, &anna, &Put::of(&two, &b)).0, 200);
        assert!(points::read(&h.place.package).contains_key(&id));
        for wrong in [Point { id: "nowhere".into(), name: "n".into(), ..Default::default() }, Point { id: "far".into(), name: "f".into(), cell: "c".into(), z: 1e9, ..Default::default() }] {
            b = two.book();
            b.points.insert(wrong.id.clone(), wrong);
            assert_eq!(put(&h, &anna, &Put::of(&two, &b)).0, 422);
        }
        // Gone with its quest.
        b = two.book();
        b.remove("walk");
        b.points.clear();
        assert_eq!(put(&h, &anna, &Put::of(&two, &b)).0, 200);
        assert!(points::read(&h.place.package).is_empty());
        std::fs::remove_dir_all(h.place.package.parent().unwrap()).unwrap();
    }

    #[test]
    fn quests_come_from_two_authors() {
        let mut h = host("two");
        let (anna, bob) = (key(&h, "Anna"), key(&h, "Bob"));
        let there = all(&h, &anna);
        assert_eq!((there.author.as_str(), there.restart, there.waits, there.package.lang), ("Anna", false, false, Some(Lang::Ru)));
        let mut p = Put::of(&there, &with_quest(&there, "hides"));
        p.restart = true;
        let (code, text, then) = put(&h, &anna, &p);
        assert_eq!(code, 200, "{text}");
        let done: Done = toml::from_str(&text).unwrap();
        // Its author is who sent it, and it is there at once with all that is said.
        assert_eq!(done.there.quests[0].author, "Anna");
        assert!(!done.there.waits && done.now && then.reload && then.restart.is_none());
        assert!(h.place.package.join("quests/hides.toml").is_file() && !h.place.staged().is_file() && !h.place.plugin().exists());
        // Bob has an NPC of his own too: it waits, his quest does not, and he may have the
        // server restart for it.
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/graph lib/people").unwrap();
        let mut b = with_quest(&done.there, "meat");
        let ivan = b.new_npc(crate::model::Record { edid: "GSEasyPete".into(), plugin: "FalloutNV.esm".into(), form: 0x104C7F }, Words::new("Ivan", "Иван"));
        b.points.insert("gate".into(), Point { id: "gate".into(), name: "gate".into(), cell: "WastelandNV".into(), ..Default::default() });
        b.npcs.get_mut(&ivan).unwrap().body.as_mut().unwrap().point = "gate".into();
        let mut p = Put::of(&done.there, &b);
        assert_eq!((p.quests.len(), p.npcs.len()), (1, 1));
        p.restart = true;
        let (_, text, then) = put(&h, &bob, &p);
        assert_eq!((then.restart.as_deref(), then.reload), (Some("Bob"), true), "{text}");
        assert_eq!(toml::from_str::<Done>(&text).unwrap().restart_in, Some(300));
        // The server starts with it: nothing waits.
        assert!(h.place.put_staged().unwrap() && !h.place.staged().exists());
        h.loaded = std::fs::read(h.place.plugin()).ok().map(|b| sha256::digest(&b));
        let there = all(&h, &anna);
        assert!(!there.waits);
        let mut book = there.book();
        book.quests.get_mut("meat").unwrap().caps = 50;
        let p = Put::of(&there, &book);
        let (_, text, then) = put(&h, &anna, &p);
        let done: Done = toml::from_str(&text).unwrap();
        assert!(done.now && then.reload && !done.there.waits);
        assert_eq!(done.there.book().quests["meat"].author, "Anna");
        // The same once more was made from what is no longer there.
        let (code, text, _) = put(&h, &bob, &p);
        assert_eq!((code, toml::from_str::<Refused>(&text).unwrap().clashes), (409, vec!["quest:meat".to_string()]));
        // Taken out: its id is not given again; the NPC's record goes with the next start.
        let mut book = done.there.book();
        book.npcs.remove(&ivan);
        book.remove("meat");
        book.remove("hides");
        let (_, text, _) = put(&h, &bob, &Put::of(&done.there, &book));
        let done: Done = toml::from_str(&text).unwrap();
        assert!(done.there.quests.is_empty() && done.there.retired.len() == 2 && !done.there.waits, "{text}");
        assert!(h.place.put_staged().unwrap() && !h.place.plugin().exists());
    }

    #[test]
    fn only_a_signed_request_is_answered_and_once() {
        let h = host("signed");
        let anna = key(&h, "Anna");
        let nonce = send(&h, "GET /quests/nonce HTTP/1.1\r\n", b"").1;
        let good = head(&anna, &nonce, "GET", wire::ALL, b"");
        // Another path, another body, no signature, a key that is nobody's: refused.
        assert_eq!(send(&h, &good.replace("/all", "/put"), b"").0, 403);
        assert_eq!(send(&h, &good, b"x").0, 403);
        assert_eq!(send(&h, "GET /quests/all HTTP/1.1\r\n", b"").0, 403);
        assert_eq!(send(&h, &head("nvq-0123456789012345678901234567", &nonce, "GET", wire::ALL, b""), b"").0, 403);
        assert_eq!(send(&h, &good, b"").0, 200);
        assert_eq!(send(&h, &good, b"").0, 403);
        // A word that is not the server's, or an old one of its own.
        for word in [format!("{:x}-00", secs()), format!("{:x}-00", secs() - 100)] {
            assert_eq!(send(&h, &head(&anna, &format!("{word}-{}", "0".repeat(32)), "GET", wire::ALL, b""), b"").0, 403);
        }
        let old = format!("{:x}-00", secs() - 100);
        assert_eq!(send(&h, &head(&anna, &format!("{old}-{}", h.stamp(&old)), "GET", wire::ALL, b""), b"").0, 403);
        // The key taken back: refused from then on, the others' stay.
        let mut a = Authors::read(&h.authors).unwrap();
        a.remove("Anna");
        a.write(&h.authors).unwrap();
        assert_eq!(ask(&h, &anna, "GET", wire::ALL, "").0, 403);
        assert_eq!(ask(&h, &key(&h, "Bob"), "GET", wire::ALL, "").0, 200);
        std::fs::remove_file(&h.authors).unwrap();
        assert_eq!(send(&h, &good, b"").0, 404);
    }

    #[test]
    fn what_is_wrong_is_not_taken() {
        let h = host("wrong");
        let anna = key(&h, "Anna");
        let there = all(&h, &anna);
        let good = Put::of(&there, &with_quest(&there, "hides"));
        let refused = |change: &dyn Fn(&mut Put)| {
            let mut p = good.clone();
            change(&mut p);
            let (code, text, then) = put(&h, &anna, &p);
            assert_eq!((code, &then.reload, &then.restart), (422, &false, &None), "{text}");
            assert!(then.log[0].0);
            toml::from_str::<Refused>(&text).unwrap().why.iter().map(|w| w.en.clone()).collect::<Vec<_>>().join("; ")
        };
        for id in ["../../evil", "", "nul", "A", "a/b"] {
            assert!(refused(&|p| p.quests[0].id = id.into()).contains("not a name for a file"));
        }
        refused(&|p| p.npcs[0].key = "..".into());
        refused(&|p| p.gone.push("quest:../x".into()));
        refused(&|p| p.folders = [("hides".to_string(), "../x".to_string())].into());
        refused(&|p| p.quests[0].offer = "a b".into());
        refused(&|p| p.quests[0].caps = -5);
        refused(&|p| p.quests[0].offer_answer.ru = "я".repeat(5000));
        refused(&|p| p.version = 99);
        assert!(refused(&|p| p.npcs[0].plugin = "Other.esm".into()).contains("no plugin Other.esm"));
        assert!(refused(&|p| p.quests[0].item.clear()).contains("hides: No item"));
        assert!(refused(&|p| {
            let twin = Quest { id: "twin".into(), ..p.quests[0].clone() };
            p.quests.push(twin);
        })
        .contains("another quest's"));
        // Scripts older than the diagrams.
        assert!(refused(&|p| p.quests[0].to_graph()).contains("scripts are older"));
        assert!(all(&h, &anna).quests.is_empty() && !h.place.staged().exists());
        std::fs::write(h.place.package.join("main.luau"), "nvf.files require(\"lib/graph\")").unwrap();
        let mut drawn = good.clone();
        drawn.quests[0].to_graph();
        assert_eq!(put(&h, &anna, &drawn).0, 200);
    }

    #[test]
    fn an_npc_of_the_editors_own_is_taken_with_no_quest() {
        let h = host("own-npc");
        let anna = key(&h, "Anna");
        let there = all(&h, &anna);
        let mut book = there.book();
        let like = crate::model::Record { edid: "GSEasyPete".into(), plugin: "FalloutNV.esm".into(), form: 0x104C7F };
        let k = book.new_npc(like, Words::new(" Ivan ", ""));
        let good = Put::of(&there, &book);
        let refused = |p: &Put| {
            let (code, text, _) = put(&h, &anna, p);
            assert_eq!(code, 422, "{text}");
            toml::from_str::<Refused>(&text).unwrap().why.iter().map(|w| w.en.clone()).collect::<Vec<_>>().join("; ")
        };
        assert!(refused(&good).contains("scripts are older than NPCs"));
        std::fs::write(h.place.package.join("main.luau"), "nvf.files lib/graph lib/people").unwrap();
        let change = |f: &dyn Fn(&mut crate::model::Body)| {
            let mut p = good.clone();
            f(p.npcs[0].body.as_mut().unwrap());
            refused(&p)
        };
        assert!(change(&|b| b.like.plugin = "Other.esm".into()).contains("no plugin Other.esm"));
        assert!(change(&|b| b.like.plugin = "OnlineQuests.esp".into()).contains("not as it should be"));
        assert!(change(&|b| b.point = "nowhere".into()).contains("no point nowhere"));
        assert!(change(&|b| b.respawn = -1).contains("not as it should be"));
        assert!(change(&|b| b.level = 101).contains("not as it should be"));
        assert!(change(&|b| b.health = -5).contains("not as it should be"));
        assert!(change(&|b| b.route = vec!["../gate".into()]).contains("not as it should be"));
        assert!(change(&|b| b.route = vec!["nowhere".into()]).contains("no point nowhere"));
        assert_eq!(put(&h, &anna, &good).0, 200);
        let now = all(&h, &anna);
        assert_eq!((now.npcs[0].key.as_str(), now.npcs[0].name.en.as_str(), h.place.staged().exists()), (k.as_str(), "Ivan", true));
        // Taken out again, its file goes.
        let gone = Put::of(&now, &Book::default());
        assert_eq!((gone.gone.len(), put(&h, &anna, &gone).0, all(&h, &anna).npcs.len()), (1, 200, 0));
    }
}
