//! What the quest editor and the server say to each other over the server's HTTP port
//! (docs/design/online-server.md §26.264).
//!
//! - `GET /quests/nonce`: a word for one request, good for a minute.
//! - `GET /quests/all`: everything the server has ([`There`]).
//! - `POST /quests/put`: what an author changed ([`Put`]); the answer is [`Done`], or
//!   [`Refused`] (409: another changed the same since, or 422: something is wrong in it).
//!
//! The port is plain HTTP, so **a key is never sent**: a request says which key it is of
//! ([`key_id`]) and is signed with it (HMAC-SHA-256, RFC 2104 [documented]) over the word,
//! the method, the path and the body, so nobody on the way can change one or send it again.
//! The answers are signed the same way. The quests' texts can be read on the way.

use crate::chests::Chest;
use crate::folder::{Package, Thing};
use crate::items::Item;
use crate::model::{Book, Npc, Quest, Words};
use crate::points::Point;
use crate::rows::{Named, Sort};
use crate::sites::Site;
use fnv_util::sha256;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Both sides must have the same: a quest's field that one of them does not know would be lost.
/// 2: diagrams and points (§26.266). 3: NPCs of the editor's own (§26.269) and points put in
/// the editor (§26.270). 4: the server's rules (§26.278). 5: the level, health and route of the
/// editor's own NPCs (§26.280). 6: a quest's terms: a party's, a shared cooldown, a faction
/// (§26.288), and perks as a reward (§26.291). 7: closed dungeons and their places (§26.289).
/// 8: the points factions capture (§26.294). 9: containers put into the world (§26.295).
/// 10: a point's lean (§26.299).
/// 11: a capture's one reward, how long it holds and its chest's lock (§26.300).
/// 12: an answer that is a goodbye (§26.301).
/// 13: things to use in a diagram (§26.303).
/// 14: items of the authors' own (§26.310).
pub const VERSION: u32 = 14;
pub const NONCE: &str = "/quests/nonce";
pub const ALL: &str = "/quests/all";
pub const PUT: &str = "/quests/put";
/// The headers of a signed request; an answer has the last one.
pub const KEY_HEADER: &str = "x-nvf-quests-key";
pub const NONCE_HEADER: &str = "x-nvf-quests-nonce";
pub const SIGN_HEADER: &str = "x-nvf-quests-sign";
/// The biggest body either side takes.
pub const MOST: u64 = 8 << 20;

/// The game's port when an address names none; the HTTP port is the next one.
const GAME_PORT: u16 = 47960;

/// `host` or `host:port` (the game's port, as players join) as host and port.
pub fn address(text: &str) -> Result<(String, u16), String> {
    let a = text.trim().trim_start_matches("http://").trim_end_matches('/');
    let (host, port) = match a.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, p.parse::<u16>().map_err(|_| format!("\"{p}\" is not a port"))?),
        _ => (a, GAME_PORT),
    };
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')) {
        return Err(format!("\"{host}\" is not a server's address"));
    }
    Ok((host.to_ascii_lowercase(), port))
}

/// The address of the HTTP port of the server at `text`.
pub fn http_base(text: &str) -> Result<String, String> {
    let (host, port) = address(text)?;
    Ok(format!("http://{host}:{}", port.saturating_add(1)))
}

/// Everything a server has, for an author.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct There {
    pub version: u32,
    /// The author's name, as the server has it, and whether they may have it restart.
    pub author: String,
    pub restart: bool,
    /// NPCs or items of the authors' own on the server are newer than those it runs: they wait for a
    /// restart.
    pub waits: bool,
    /// Its load order; whether server.toml names it (`plugins`).
    pub order: Vec<String>,
    pub named: bool,
    /// Files there that cannot be read.
    pub problems: Vec<String>,
    pub package: Package,
    pub retired: BTreeSet<String>,
    pub folders: BTreeMap<String, String>,
    /// What each thing is like there now ([`mark`]), by its name ([`name_of`]).
    pub marks: BTreeMap<String, String>,
    pub npcs: Vec<Npc>,
    pub quests: Vec<Quest>,
    pub points: Vec<Point>,
    pub sites: Vec<Site>,
    pub chests: Vec<Chest>,
    pub items: Vec<Item>,
    pub rows: Vec<Named>,
}

impl There {
    pub fn book(&self) -> Book {
        Book {
            npcs: self.npcs.iter().map(|n| (n.key.clone(), n.clone())).collect(),
            quests: self.quests.iter().map(|q| (q.id.clone(), q.clone())).collect(),
            points: self.points.iter().map(|p| (p.id.clone(), p.clone())).collect(),
            sites: self.sites.iter().map(|s| (s.id.clone(), s.clone())).collect(),
            chests: self.chests.iter().map(|c| (c.id.clone(), c.clone())).collect(),
            items: self.items.iter().map(|i| (i.id.clone(), i.clone())).collect(),
            folders: self.folders.clone(),
            retired: self.retired.clone(),
            rows: self.rows.iter().map(|r| (r.id(), r.row())).collect(),
        }
    }
}

/// What an author changed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Put {
    pub version: u32,
    /// Restart the server if the dialogue changed.
    pub restart: bool,
    /// Things taken out, by name.
    pub gone: Vec<String>,
    pub folders: BTreeMap<String, String>,
    /// The server's marks of all that is changed here, as the author last saw them; none for
    /// what was not there.
    pub marks: BTreeMap<String, String>,
    pub npcs: Vec<Npc>,
    pub quests: Vec<Quest>,
    pub points: Vec<Point>,
    pub sites: Vec<Site>,
    pub chests: Vec<Chest>,
    pub items: Vec<Item>,
    pub rows: Vec<Named>,
}

impl Put {
    /// What `book` changes of `there`.
    pub fn of(there: &There, book: &Book) -> Put {
        let mut p = Put { version: VERSION, ..Default::default() };
        for t in crate::merge::differ(&there.book(), book) {
            let name = name_of(&t);
            match &t {
                Thing::Npc(k) => match book.npcs.get(k) {
                    Some(n) => p.npcs.push(n.clone()),
                    None => p.gone.push(name.clone()),
                },
                Thing::Quest(k) => match book.quests.get(k) {
                    Some(q) => {
                        p.quests.push(q.clone());
                        p.folders.extend(book.folders.get(k).map(|f| (k.clone(), f.clone())));
                    }
                    None => p.gone.push(name.clone()),
                },
                Thing::Point(k) => match book.points.get(k) {
                    Some(x) => p.points.push(x.clone()),
                    None => p.gone.push(name.clone()),
                },
                Thing::Site(k) => match book.sites.get(k) {
                    Some(s) => p.sites.push(s.clone()),
                    None => p.gone.push(name.clone()),
                },
                Thing::Chest(k) => match book.chests.get(k) {
                    Some(c) => p.chests.push(c.clone()),
                    None => p.gone.push(name.clone()),
                },
                Thing::Item(k) => match book.items.get(k) {
                    Some(i) => p.items.push(i.clone()),
                    None => p.gone.push(name.clone()),
                },
                Thing::Row(k) => match book.rows.get(k) {
                    Some(r) => p.rows.push(Named::of(k, r)),
                    None => p.gone.push(name.clone()),
                },
                Thing::Retired => continue,
            }
            p.marks.extend(there.marks.get(&name).map(|m| (name, m.clone())));
        }
        p
    }

    pub fn is_empty(&self) -> bool {
        self.gone.is_empty() && self.npcs.is_empty() && self.quests.is_empty() && self.points.is_empty() && self.sites.is_empty() && self.chests.is_empty() && self.items.is_empty() && self.rows.is_empty()
    }

    /// Everything it changes.
    pub fn things(&self) -> Vec<Thing> {
        let named = self.npcs.iter().map(|n| Thing::Npc(n.key.clone())).chain(self.quests.iter().map(|q| Thing::Quest(q.id.clone()))).chain(self.points.iter().map(|p| Thing::Point(p.id.clone())));
        named.chain(self.sites.iter().map(|s| Thing::Site(s.id.clone()))).chain(self.chests.iter().map(|c| Thing::Chest(c.id.clone()))).chain(self.items.iter().map(|i| Thing::Item(i.id.clone()))).chain(self.rows.iter().map(|r| Thing::Row(r.id()))).chain(self.gone.iter().filter_map(|n| thing_of(n))).collect()
    }
}

/// What the server did with a [`Put`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Done {
    /// Files written or removed.
    pub files: usize,
    /// The quests changed for the players at once.
    pub now: bool,
    /// The server restarts for them, in so many seconds.
    pub restart_in: Option<u32>,
    pub there: There,
}

/// Why it did nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Refused {
    /// Another author changed these since they were read (their names).
    pub clashes: Vec<String>,
    pub why: Vec<Words>,
}

/// A thing's name in a message: `quest:<id>`, `npc:<key>`, `point:<id>`, `place:<id>`, `chest:<id>`,
/// `item:<id>`, and `loot:`, `vendor:`, `event:`, `zone:`, `respawn:` with a rule's name.
pub fn name_of(t: &Thing) -> String {
    match t {
        Thing::Npc(k) => format!("npc:{k}"),
        Thing::Quest(k) => format!("quest:{k}"),
        Thing::Point(k) => format!("point:{k}"),
        Thing::Site(k) => format!("place:{k}"),
        Thing::Chest(k) => format!("chest:{k}"),
        Thing::Item(k) => format!("item:{k}"),
        Thing::Row((s, k)) => format!("{}:{k}", s.word()),
        Thing::Retired => "retired".into(),
    }
}

pub fn thing_of(name: &str) -> Option<Thing> {
    match name.split_once(':')? {
        ("npc", k) => Some(Thing::Npc(k.into())),
        ("quest", k) => Some(Thing::Quest(k.into())),
        ("point", k) => Some(Thing::Point(k.into())),
        ("place", k) => Some(Thing::Site(k.into())),
        ("chest", k) => Some(Thing::Chest(k.into())),
        ("item", k) => Some(Thing::Item(k.into())),
        (w, k) => Sort::of_word(w).map(|s| Thing::Row((s, k.into()))),
    }
}

/// What `thing` is like in `book`, in a few letters; `None`: it is not there.
pub fn mark(book: &Book, thing: &Thing) -> Option<String> {
    let text = match thing {
        Thing::Npc(k) => toml::to_string(book.npcs.get(k)?).ok()?,
        Thing::Quest(k) => format!("{}\n{}", book.folders.get(k).map_or("", String::as_str), toml::to_string(book.quests.get(k)?).ok()?),
        Thing::Point(k) => toml::to_string(book.points.get(k)?).ok()?,
        Thing::Site(k) => toml::to_string(book.sites.get(k)?).ok()?,
        Thing::Chest(k) => toml::to_string(book.chests.get(k)?).ok()?,
        Thing::Item(k) => toml::to_string(book.items.get(k)?).ok()?,
        Thing::Row(k) => toml::to_string(book.rows.get(k)?).ok()?,
        Thing::Retired => return None,
    };
    Some(sha256::hex(text.as_bytes())[..32].to_string())
}

/// The marks of everything in `book`.
pub fn marks(book: &Book) -> BTreeMap<String, String> {
    let all = book.npcs.keys().cloned().map(Thing::Npc).chain(book.quests.keys().cloned().map(Thing::Quest)).chain(book.points.keys().cloned().map(Thing::Point)).chain(book.sites.keys().cloned().map(Thing::Site)).chain(book.chests.keys().cloned().map(Thing::Chest)).chain(book.items.keys().cloned().map(Thing::Item)).chain(book.rows.keys().cloned().map(Thing::Row));
    all.filter_map(|t| Some((name_of(&t), mark(book, &t)?))).collect()
}

/// Which key a request is signed with, without saying the key.
pub fn key_id(key: &str) -> String {
    sha256::hex(format!("nvf quests key {}", key.trim()).as_bytes())[..16].to_string()
}

/// HMAC-SHA-256 [documented: RFC 2104].
pub fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8, data: &[u8]| {
        let mut h = sha256::Stream::new();
        h.update(&k.map(|b| b ^ x));
        h.update(data);
        h.finish()
    };
    pad(0x5C, &pad(0x36, data))
}

fn sign(key: &str, what: &str, nonce: &str, body: &[u8]) -> String {
    sha256::to_hex(&hmac(key.trim().as_bytes(), format!("{what}\n{nonce}\n{}", sha256::hex(body)).as_bytes()))
}

/// The signature of a request.
pub fn sign_request(key: &str, nonce: &str, method: &str, path: &str, body: &[u8]) -> String {
    sign(key, &format!("{method} {path}"), nonce, body)
}

/// The signature of the answer to the request with `nonce`.
pub fn sign_answer(key: &str, nonce: &str, code: u16, body: &[u8]) -> String {
    sign(key, &format!("answer {code}"), nonce, body)
}

/// The same, in a time that does not say how much of them is.
pub fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_is_the_standard_one() {
        // RFC 4231, test cases 2 and 6.
        assert_eq!(sha256::to_hex(&hmac(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(sha256::to_hex(&hmac(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn an_address_is_the_games() {
        assert_eq!(http_base("62.0.0.1").unwrap(), "http://62.0.0.1:47961");
        assert_eq!(http_base(" http://My.Host:5000/ ").unwrap(), "http://my.host:5001");
        assert!(http_base("").is_err() && http_base("a:b").is_err() && http_base("a/../b").is_err() && http_base("a@b").is_err());
    }
}
