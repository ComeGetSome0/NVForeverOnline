//! Quests put on the server from the quest editor (docs/design/online-server.md §26.264):
//! each author with a key of their own sends what they changed over the server's HTTP port,
//! and the server writes it into its `quests` package. What is asked, how it is signed and
//! what is refused is the `nvf-quests` crate's (`host`, `wire`); here it is joined to the
//! server:
//!
//! - **On** when the server runs scripts and has a `quests` package; nobody may put
//!   anything until `quest-authors.toml`, beside the scripts' folder, names an author. The
//!   file is never handed out or published (`content_http::build_keeps_out`).
//! - **What is said** (§26.276): the topics and lines are in no plugin. They are read from the
//!   quests' files as the server starts and each time the package is read again
//!   ([`read_talk`]), and the scripts' system puts them on the server's game
//!   ([`new_talk`], `fnv_game::served_talk`), which sends each player the words of its talk.
//! - **At once**: a change has the package read again (`lua reload quests`). Only an NPC of
//!   the authors' own that is new or changed is a new plugin, which waits beside its place: it
//!   is put there as the server starts, before the plugins are read ([`put_staged`]), since a
//!   running one hands the plugins it read to joining players.
//! - **Restart**: an author whose row says `restart = true` may have the server restart for
//!   such an NPC, with the countdown a new build has (`admin`, `update-warn-seconds`).
//! - **Points** (§26.266): the places an admin marks in the game ([`point`]) are files of the
//!   package too, written here alone; the editor reads them with the quests.
//! - **Console**: [`console`]. A key is never printed: the log keeps what the console says.
//!
//! Log: `quests: ...`.

use bevy::log::{info, warn};
use fnv_game::served_talk::{self, ServedTalk};
use fnv_sim::FormId;
use nvf_quests::authors::{self, Authors};
use nvf_quests::folder::{Folder, Place};
use nvf_quests::host::Host;
use nvf_quests::points::{self, Point};
use nvf_quests::rows::{self, Sort};
use nvf_quests::talk::{Line, Talk};
use std::collections::HashMap;
use std::io::BufReader;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The package's folder in the scripts' one.
const PACKAGE: &str = "quests";
/// The package's folders whose files are the authors' (and the admins'), as a build lists them.
const AUTHORS_OWN: [&str; 3] = ["server/scripts/quests/quests", "server/scripts/quests/npcs", "server/scripts/quests/points"];

static HOST: OnceLock<Host> = OnceLock::new();
/// The author a restart was asked by, until the countdown takes it.
static RESTART: Mutex<Option<String>> = Mutex::new(None);
/// The package whose quests' talk is said.
static SAID_OF: OnceLock<PathBuf> = OnceLock::new();
/// The talk read since the scripts' system last took it.
static TALK: Mutex<Option<Talk>> = Mutex::new(None);
/// The number in this run of each of the talk's own: a line keeps it as the talk changes, so
/// a conversation under way goes on.
static NUMBERS: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);
/// The base forms of who says a served line, for the players' games (`terminals`).
static TALKERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn place(scripts: &Path, mods: &Path) -> Place {
    Place { package: scripts.join(PACKAGE), mods: mods.to_path_buf(), server: true, scripts: true, ..Default::default() }
}

/// Put the plugin that waits for the server's start in its place (main, before the plugins
/// are looked for). The answer is the line for the log.
pub fn put_staged(scripts: Option<&Path>, mods: Option<&PathBuf>) -> Option<String> {
    let place = place(scripts?, mods?);
    match place.put_staged() {
        Ok(false) => None,
        Ok(true) => Some(format!("quests: the authors' own NPCs and items published since the last start are in {}", place.plugin().display())),
        Err(e) => Some(format!("quests: the authors' own NPCs and items published since the last start are not in their place, the old ones are loaded: {e}")),
    }
}

/// The server's quests may be put from outside (main, once its plugins are open): `order`
/// is its load order, `named` whether its settings name it. The answer is the line for the log.
pub fn set(scripts: Option<&Path>, mods: Option<&PathBuf>, order: &[String], named: bool, warn_seconds: u32) -> Option<String> {
    let scripts = scripts?;
    if !scripts.join(PACKAGE).is_dir() {
        return None;
    }
    let _ = SAID_OF.set(scripts.join(PACKAGE));
    read_talk();
    let mut place = place(scripts, mods?);
    place.plugins = named.then(|| order.to_vec());
    place.files = super::rules::files();
    let runs = order.iter().any(|p| p.eq_ignore_ascii_case(nvf_quests::plugin::NAME));
    let loaded = runs.then(|| std::fs::read(place.plugin()).ok()).flatten().map(|b| fnv_util::sha256::digest(&b));
    let file = scripts.parent().unwrap_or(Path::new("")).join(authors::FILE);
    let names = Authors::read(&file).map(|a| a.author.len());
    let mut host = match Host::new(place, file, order.to_vec(), loaded, warn_seconds) {
        Ok(h) => h,
        Err(e) => return Some(format!("quests: none may be put on this server: {e}")),
    };
    host.try_rules = Some(Box::new(super::rules::wrong));
    let _ = HOST.set(host);
    Some(match names {
        Ok(0) => "quests: nobody may put quests on this server from the editor (quests add <name> gives an author a key)".into(),
        Ok(n) => format!("quests: {n} author(s) may put quests on this server from the editor, over its HTTP port"),
        Err(e) => format!("quests: {e}"),
    })
}

/// Read what the quests' people say, for [`new_talk`]: as the server starts, and as the
/// package is read again. What cannot be said leaves the talk as it was, with a line in the log.
pub fn read_talk() {
    let Some(package) = SAID_OF.get() else { return };
    let f = Folder::read(Place { package: package.clone(), ..Default::default() });
    let talk = if f.package.on { Talk::of(&f.kept, f.package.lang.unwrap_or(nvf_quests::model::Lang::En)) } else { Ok(Talk::default()) };
    match (talk, TALK.lock()) {
        (Ok(t), Ok(mut to)) => *to = Some(t),
        (Err(e), _) => warn!("quests: what the quests' people say stays as it was: {e}"),
        _ => {}
    }
}

/// The package is off: its people say nothing of it.
pub fn no_talk() {
    if let (Some(_), Ok(mut t)) = (SAID_OF.get(), TALK.lock()) {
        *t = Some(Talk::default());
    }
}

/// The talk read since the last call, put on the server's game; whether there was one.
pub fn new_talk(game: &mut fnv_game::Game<'_>) -> bool {
    let Some(talk) = TALK.lock().ok().and_then(|mut t| t.take()) else { return false };
    let data = game.data;
    let base = |(plugin, form): &(String, u32)| {
        let at = data.load_order.iter().position(|p| p.eq_ignore_ascii_case(plugin))?;
        Some(FormId((at as u32) << 24 | form & 0x00FF_FFFF)).filter(|b| data.sig(*b).is_some())
    };
    let people: Vec<Option<FormId>> = talk.people.iter().map(base).collect();
    let absent: Vec<String> = talk.people.iter().zip(&people).filter(|(_, b)| b.is_none()).map(|((p, f), _)| format!("{f:06X} of {p}")).collect();
    let Ok(mut numbers) = NUMBERS.lock() else { return false };
    let numbers = numbers.get_or_insert_default();
    let mut number = |form: u32| {
        let next = numbers.len() as u32 % served_talk::MOST;
        FormId(served_talk::FIRST + *numbers.entry(form).or_insert(next))
    };
    // A line of an NPC that is not in the world yet is nobody's.
    let mut line = |l: &Line| served_talk::Line { id: number(l.form), speaker: people[l.who].unwrap_or(FormId(u32::MAX)), says: l.says.clone(), offers: l.offers.iter().map(|t| number(*t)).collect(), leaves: l.leaves, acts: l.acts };
    let greetings: Vec<_> = talk.greetings.iter().map(&mut line).collect();
    let lines: Vec<_> = talk.topics.iter().map(|t| line(&t.line)).collect();
    let topics: Vec<_> = talk.topics.iter().zip(lines).map(|(t, line)| served_talk::Topic { id: number(t.form), edid: t.edid.clone(), say: t.say.clone(), line }).collect();
    let ended = game.set_served_talk(ServedTalk::new(data, &greetings, &topics, nvf_quests::plugin::NAME));
    if let Ok(mut t) = TALKERS.lock() {
        *t = people.iter().flatten().map(|b| b.0).collect();
        t.sort_unstable();
        t.dedup();
        if t.len() > nvf_net::repl::TERM_TALKERS {
            warn!("quests: {} NPCs have lines of the quests, the players' games are told of the first {}", t.len(), nvf_net::repl::TERM_TALKERS);
            t.truncate(nvf_net::repl::TERM_TALKERS);
        }
    }
    info!("quests: {} topics of {} NPCs are said from the quests' files{}", topics.len(), people.len(), if ended > 0 { format!("; {ended} conversations ended, whose lines are no more") } else { String::new() });
    if !absent.is_empty() {
        info!("quests: not in the world, so their lines wait: {} (an NPC of the authors' own comes with the server's next start)", absent.join(", "));
    }
    true
}

/// The base forms of the NPCs with lines of the quests ([`new_talk`]).
pub fn talkers() -> Vec<u32> {
    TALKERS.lock().map(|t| t.clone()).unwrap_or_default()
}

/// Answer a request under `/quests/` (`content_http`); `r` holds what follows its head.
pub fn answer(head: &str, r: &mut BufReader<TcpStream>, s: &mut TcpStream) -> std::io::Result<()> {
    use std::io::Write;
    let Some(host) = HOST.get() else {
        return write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let from = s.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
    let then = host.answer(head, &from, r, s)?;
    for (bad, line) in then.log {
        if bad {
            warn!("quests: {line}");
        } else {
            info!("quests: {line}");
        }
    }
    if !then.rules.is_empty() {
        // What was wrong is in the log.
        let _ = super::rules::reload(&then.rules);
    }
    if then.reload && super::scripting::on() {
        super::scripting::console(&format!("lua reload {PACKAGE}"));
    }
    if let (Some(who), Ok(mut r)) = (then.restart, RESTART.lock()) {
        *r = Some(who);
    }
    Ok(())
}

/// The author who asked for a restart since the last call.
pub fn take_restart() -> Option<String> {
    RESTART.lock().ok().and_then(|mut r| r.take())
}

/// Whether a file of a new build (its path there) is of quests the server has authors'
/// folders for: those are the server's own, and one taken out does not come back with a build.
pub fn keeps(root: &Path, path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    AUTHORS_OWN.iter().any(|d| lower.strip_prefix(d).is_some_and(|rest| rest.starts_with('/')) && root.join(d).is_dir())
}

/// `quests`, `quests add <name>`, `quests remove <name>`, `quests restarts <name> on|off`.
pub fn console(rest: &str) -> Result<String, String> {
    let host = HOST.get().ok_or("this server has no quests package, or runs no scripts (server.toml's scripts)")?;
    let mut list = Authors::read(&host.authors)?;
    let (word, name) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(w, n)| (w, n.trim()));
    let nobody = |n: &str| format!("no author {n:?} (quests lists them)");
    let file = host.authors.display();
    match (word.to_ascii_lowercase().as_str(), name) {
        ("", _) => {
            let mut out = match list.author.len() {
                0 => "nobody may put quests on this server: quests add <name> gives an author a key".to_string(),
                n => format!("{n} author(s) may put quests on this server (their keys: {file})"),
            };
            for a in &list.author {
                out.push_str(&format!("\n  {}{}", a.name, if a.restart { ", may have the server restart" } else { "" }));
            }
            Ok(out)
        }
        ("add", n) if !n.is_empty() => {
            list.add(n)?;
            list.write(&host.authors)?;
            Ok(format!("{n} may put quests on this server: the key is in {file}. Give it to {n} alone, for the editor's settings"))
        }
        ("remove", n) if !n.is_empty() => {
            if !list.remove(n) {
                return Err(nobody(n));
            }
            list.write(&host.authors)?;
            Ok(format!("{n}'s key is taken back: it opens nothing any more; the quests stay"))
        }
        ("restarts", n) => {
            let usage = "quests restarts <name> on|off";
            let (n, on) = n.rsplit_once(char::is_whitespace).ok_or(usage)?;
            let on = match on.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(usage.into()),
            };
            if !list.set_restart(n, on) {
                return Err(nobody(n));
            }
            list.write(&host.authors)?;
            Ok(format!("{n} {} have the server restart for NPCs of their own", if on { "may" } else { "may not" }))
        }
        _ => Err("quests | quests add <name> | quests remove <name> | quests restarts <name> on|off".into()),
    }
}

fn package() -> Result<&'static Path, String> {
    HOST.get().map(|h| h.place.package.as_path()).ok_or_else(|| "this server has no quests package, or runs no scripts (server.toml's scripts)".into())
}

/// Who goes by the point `id`: a quest (with its drafts, or without), an NPC of the
/// editor's own or a container it put into the world.
fn by_point(package: &Path, id: &str, drafts: bool) -> Option<String> {
    let book = Folder::read(Place { package: package.to_path_buf(), ..Default::default() }).kept;
    let quest = book.quests.values().find(|q| (drafts || !q.off) && q.nodes.iter().any(|n| n.point == id)).map(|q| format!("the quest {}", q.id));
    let quest = quest.or_else(|| book.npcs.values().find(|n| n.body.as_ref().is_some_and(|b| b.points().any(|p| p == id))).map(|n| format!("the NPC {}", n.key)));
    let quest = quest.or_else(|| book.chests.values().find(|c| c.point == id).map(|c| format!("the container {}", c.id)));
    quest.or_else(|| rules_by_point(id).first().map(|(_, what)| what.clone()))
}

/// The rules of the server's files that stand on the point `id`: each with its kind.
fn rules_by_point(id: &str) -> Vec<(Sort, String)> {
    let mut out = Vec::new();
    for (sort, what) in [(Sort::Zone, "the safe zone"), (Sort::Respawn, "the respawn point"), (Sort::Capture, "the capture point")] {
        let rows = super::rules::files().get(&sort).and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| rows::read(sort, &t).ok()).unwrap_or_default();
        out.extend(rows.into_iter().filter(|(_, r)| r.points().any(|p| p == id)).map(|(n, _)| (sort, format!("{what} {n}"))));
    }
    out
}

/// The quest editor's point `id`.
pub(super) fn point_of(id: &str) -> Option<Point> {
    points::read(SAID_OF.get()?).remove(id)
}

/// The package is read again when something of it goes by the point `id`; the words that say so.
fn moved(package: &Path, id: &str) -> &'static str {
    let rules: std::collections::BTreeSet<Sort> = rules_by_point(id).into_iter().map(|(s, _)| s).collect();
    if !rules.is_empty() {
        let _ = super::rules::reload(&rules);
    }
    let used = by_point(package, id, false).is_some();
    if used && super::scripting::on() {
        super::scripting::console(&format!("lua reload {PACKAGE}"));
    }
    if used {
        "; whatever goes by it knows"
    } else {
        ""
    }
}

/// Mark a place under `name` for the quest editor (`point`), or move the mark there: `cell`
/// is an interior's or a worldspace's Editor ID, `yaw` in degrees, `by` the admin's name.
pub fn point(name: &str, cell: String, place: String, at: [f32; 3], yaw: f32, by: String) -> Result<String, String> {
    let dir = package()?;
    let where_ = format!("{} ({:.0}, {:.0}, {:.0})", if place.is_empty() { &cell } else { &place }, at[0], at[1], at[2]);
    let p = Point { name: name.to_string(), cell, place, x: at[0], y: at[1], z: at[2], yaw, author: by, made: nvf_quests::model::now(), ..Default::default() };
    let (id, new) = points::keep(dir, p)?;
    Ok(if new { format!("point {name} is marked: {where_}. The quest editor has it at its next refresh") } else { format!("point {name} is moved: {where_}{}", moved(dir, &id)) })
}

/// Take a mark away (`point remove`).
pub fn point_remove(name: &str) -> Result<String, String> {
    let dir = package()?;
    let id = nvf_quests::model::id_of(name);
    if let Some(who) = by_point(dir, &id, true) {
        return Err(format!("{who} goes by the point {name}: take it out there first"));
    }
    points::remove(dir, name)?;
    Ok(format!("point {name} is taken away"))
}

/// The marks there are (`points`).
pub fn points() -> Result<String, String> {
    let all = points::read(package()?);
    let mut out = match all.len() {
        0 => "no points: stand somewhere and type /point <name>".to_string(),
        n => format!("{n} point(s)"),
    };
    for p in all.values() {
        out.push_str(&format!("\n  {}: {} ({:.0}, {:.0}, {:.0})", p.name, if p.place.is_empty() { &p.cell } else { &p.place }, p.x, p.y, p.z));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_brings_no_quest_back() {
        let root = std::env::temp_dir().join(format!("nvf-quests-keeps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(!keeps(&root, "server/scripts/quests/quests/goodsprings/a.toml"));
        std::fs::create_dir_all(root.join(AUTHORS_OWN[0])).unwrap();
        assert!(keeps(&root, "server/scripts/quests/quests/goodsprings/a.toml"));
        assert!(!keeps(&root, "server/scripts/quests/npcs/a.toml") && !keeps(&root, "server/scripts/quests/lib/quest.luau"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
