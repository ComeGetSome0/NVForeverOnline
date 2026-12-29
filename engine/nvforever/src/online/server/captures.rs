//! The points the players' factions capture (private fork, docs/design/online-server.md
//! §26.293; the owner, 2026-12-28: "faction players can capture certain points: Hoover Dam,
//! the Nellis air base, HELIOS One; it is started at a terminal, lasts 15 real minutes, and
//! the number of players it needs is in the trigger the whole time, else it breaks off and is
//! begun anew; a point held gives its own loot every so often, and the members of the faction
//! that holds it come and take it").
//!
//! The rules are in a file of their own (server.toml's `captures`, `--captures <file>`; the
//! template `tools/online/server/world/captures.toml`), TOML, one `[name]` table a point:
//!
//! - `terminal`: the reference it is started at; `zone`: where the capturers stand, a trigger
//!   box or sphere (its own volume), `cell:<Editor ID>` (a whole cell) or `<reference>
//!   <radius>`; `chest`: the container its loot comes into. Each an Editor ID or a FormID of
//!   the load order. `tools/online/make_captures.py` makes a plugin with all three for each
//!   point; the owner's own plugin may place them instead.
//! - Each of the four places may be a point of the quest editor instead (§26.294; the owner,
//!   2026-12-28: "can this be thought up in our editor somehow?"): `point:<id>`, the zone
//!   `point:<id> <radius>`. The server puts the terminal (`table`: with a table under it) and
//!   the chest there itself ([`stand`]), so such a point needs no plugin and no restart.
//! - `players` (5): how many of one faction it needs; `minutes` (15): how long it lasts.
//! - `loot`: the preset of the loot file (§26.33) rolled into the chest once, as the point is
//!   captured, beside what is there; `hold-minutes` (60): how long the point is then the
//!   faction's, after which it is nobody's (§26.300; the owner, 2026-12-29: "the reward is
//!   given once, and after some time the capture lapses too"). `loot-minutes` and `stack`,
//!   the rounds of loot before that, are still read and do nothing.
//! - `open-seconds` (60): how long the chest stands open once a member opens it.
//! - `title`: the name shown; `map`: where it is on the World Map, a reference (a map marker)
//!   or `x y`.
//!
//! **A capture**: a player of a faction uses the terminal: a window says who holds the point,
//! how many of its faction are in the zone and how many it takes, with a button to start.
//! Started, it is counted twice a second ([`step`]): with fewer of the faction in the zone
//! (living, on the server) than it needs it is over at once and is begun anew; at its end the
//! point is the faction's, whoever held it before. One capture of a point at a time. Everyone
//! in the zone sees it on the screen (`repl::Faction::Capture`: the time, how many are
//! there), and every player hears in the chat that it began, broke off or was done.
//!
//! **A point held** ([`Hold`]) is kept in the database (`nvf_store`, schema 17:
//! `capture_point`, whose `loot_at` is the time it lapses) by the real clock, so it lapses
//! though the server was down. A capture under way is not kept: a restart ends it. A faction
//! that is no more holds nothing.
//!
//! **The chest** is locked for good (§26.300; the owner, 2026-12-29: "the safe is opened at
//! the same capture terminal, say for a minute, but only for the players who control the
//! point"): a lock only a key opens, with no key. A member of the faction that holds the
//! point opens it at the terminal's window; for `open-seconds` that faction's members use it
//! ([`open_to`], asked by `stash`), and their games are told that they pass its lock
//! (`grants`), which stays shut in the world for everyone else. What is in it when the point
//! lapses or changes hands is the next holder's.
//!
//! **What the server puts there itself** ([`Part`], [`MADE`]) is made at run time as a bank's
//! terminal is (§26.59): the players' games have it as any thing the server places. Its
//! numbers are kept in the database's meta ([`META_MADE`]) and its rows by `placed`, so it
//! stands there after a restart. It is found again by the capture's name and its part: one
//! that stands where its point is stays; one whose point was moved is made anew there, the
//! chest with what is in it; those of a capture that is no more go, with what is in them.
//!
//! **What the factions' window shows** (`factions`: its pages) is told
//! it here each round ([`Factions::points`](super::factions::Factions)).
//!
//! The operator's: `captures`, `capture give <point> <faction>`, `capture free|loot <point>`,
//! `capture reload` (the file read again; the points held stay).
//!
//! Log: `captures: ...`.

use super::factions::Factions;
use super::rules::Live;
use crate::online::zones::{stands_at, Shape};
use crate::online::{lang, OnlineState};
use bevy::prelude::*;
use fnv_sim::world::KEY_ONLY_LEVEL;
use fnv_sim::FormId;
use nvf_net::repl::{self, chat_channel, Chat};
use nvf_net::sessions::{Phase, SessionId};
use nvf_store::{FactionOp, PointRow};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

/// The id of a point's window (`repl::Window`), which the scripts' may not use.
pub const WINDOW: &str = "capture";
/// Real seconds between the rounds that count a capture's players.
const EVERY: f64 = 0.5;
/// A player in a zone is told the capture's time again after this many seconds.
const TELL_EVERY: f64 = 10.0;
/// The name the chat shows the server's words under.
const SPEAKER: &str = "Server";

/// A point as the file gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub name: String,
    pub title: String,
    pub terminal: String,
    /// A table is put under a terminal the server makes.
    pub table: bool,
    pub zone: String,
    pub chest: String,
    pub loot: String,
    pub map: String,
    pub players: u8,
    pub minutes: f64,
    pub hold_minutes: f64,
    pub open_seconds: u32,
}

/// The file read; an error names its point and key.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let mut out: Vec<Rule> = Vec::new();
    for s in crate::server_config::read_toml(text)? {
        let name = s.name.trim().to_ascii_lowercase();
        if name.is_empty() {
            return Err("a key before the first [point]".into());
        }
        if name.contains(char::is_whitespace) || out.iter().any(|r| r.name == name) {
            return Err(format!("a point needs a name of its own, one word: [{name}]"));
        }
        let mut r = Rule { title: name.clone(), name: name.clone(), terminal: String::new(), table: false, zone: String::new(), chest: String::new(), loot: String::new(), map: String::new(), players: 5, minutes: 15.0, hold_minutes: 60.0, open_seconds: 60 };
        for (key, val) in &s.keys {
            let key = key.replace('_', "-");
            let at = |e: String| format!("[{name}] {key}: {e}");
            let v = val.one(&key).map_err(at)?.trim();
            let minutes = |v: &str| v.parse::<f64>().ok().filter(|m| (0.1..=60.0 * 24.0 * 30.0).contains(m)).ok_or_else(|| at(format!("not minutes (0.1 or more): {v:?}")));
            match key.as_str() {
                "title" => r.title = v.to_string(),
                "terminal" => r.terminal = v.to_string(),
                "table" => {
                    r.table = match v.to_ascii_lowercase().as_str() {
                        "on" | "yes" | "true" | "1" => true,
                        "off" | "no" | "false" | "0" => false,
                        _ => return Err(at(format!("on or off, not {v:?}"))),
                    }
                }
                "zone" => r.zone = v.to_string(),
                "chest" => r.chest = v.to_string(),
                "loot" => r.loot = v.to_string(),
                "map" => r.map = v.to_string(),
                "players" => r.players = v.parse().ok().filter(|n| (1..=64).contains(n)).ok_or_else(|| at(format!("a whole number from 1 to 64, not {v:?}")))?,
                // The time left goes to a player's screen in seconds, as 16 bits.
                "minutes" => r.minutes = minutes(v)?.min(1000.0),
                "hold-minutes" => r.hold_minutes = minutes(v)?,
                "open-seconds" => r.open_seconds = v.parse().ok().filter(|n| (5..=3600).contains(n)).ok_or_else(|| at(format!("whole seconds from 5 to 3600, not {v:?}")))?,
                // The rounds of loot of §26.293, in files written before §26.300.
                "loot-minutes" | "stack" => {}
                _ => return Err(at("unknown key (title, terminal, table, zone, chest, loot, map, players, minutes, hold-minutes and open-seconds are)".into())),
            }
        }
        for (key, v) in [("terminal", &r.terminal), ("zone", &r.zone), ("chest", &r.chest), ("loot", &r.loot)] {
            if v.is_empty() {
                return Err(format!("[{name}]: no {key}"));
            }
        }
        out.push(r);
    }
    Ok(out)
}

static RULES: Live<Rule> = Live::new();
static FILE: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Read the captures file (main, at start; `capture reload`). No file: no points.
pub fn set_file(path: Option<&std::path::Path>) -> Result<usize, String> {
    let rules = match path {
        Some(p) => parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| format!("{}: {e}", p.display()))?,
        None => Vec::new(),
    };
    *FILE.write().unwrap_or_else(|e| e.into_inner()) = path.map(std::path::Path::to_path_buf);
    let n = rules.len();
    RULES.put(rules);
    Ok(n)
}

/// A chest and who may use it: the faction that holds its point (none: nobody), the
/// point's shown name.
type Chests = BTreeMap<u32, (Option<u32>, String)>;

/// A thing the server itself puts at a capture point (module notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    Terminal,
    Table,
    Chest,
}

const PARTS: [(Part, &str); 3] = [(Part::Terminal, "terminal"), (Part::Table, "table"), (Part::Chest, "chest")];

/// What it puts there, by Editor IDs of the game's own: the terminal of the banks, a table a
/// desk terminal's height below it [observed: the master's own terminals on that table stand
/// 55-56 units over its foot] and an empty safe.
const TABLE_BASE: &str = "militarytable01";
const TABLE_TOP: f32 = 55.5;

/// The references made, by the capture's name and the part.
type Made = BTreeMap<(String, Part), u32>;
static MADE: RwLock<Made> = RwLock::new(BTreeMap::new());

/// The database's meta with [`MADE`]: a line each, `<part> <number> <capture>`.
pub(in crate::online) const META_MADE: &str = "captures_made";

/// Whether run-time reference `r` is one of these (`placed` keeps the row of a table too).
pub(in crate::online) fn is_made(r: u32) -> bool {
    MADE.read().unwrap_or_else(|e| e.into_inner()).values().any(|m| *m == r)
}

fn meta_of(made: &Made) -> String {
    let word = |p: Part| PARTS.iter().find(|w| w.0 == p).map_or("", |w| w.1);
    made.iter().map(|((name, part), r)| format!("{} {r:08X} {name}\n", word(*part))).collect()
}

fn parse_meta(v: &str) -> Made {
    let line = |l: &str| {
        let mut w = l.splitn(3, ' ');
        let part = w.next().and_then(|p| PARTS.iter().find(|k| k.1 == p))?.0;
        let r = u32::from_str_radix(w.next()?, 16).ok()?;
        Some(((w.next()?.to_string(), part), r))
    };
    v.lines().filter_map(line).collect()
}

/// [`META_MADE`]'s value now.
pub(in crate::online) fn meta() -> String {
    meta_of(&MADE.read().unwrap_or_else(|e| e.into_inner()))
}

/// The references made as the database kept them (`characters`, as it opens the database,
/// before `placed` brings the world to its rows); how many.
pub(in crate::online) fn load(s: &nvf_store::Store) -> Result<usize, nvf_store::Error> {
    let made = s.meta(META_MADE)?.map(|v| parse_meta(&v)).unwrap_or_default();
    let n = made.len();
    *MADE.write().unwrap_or_else(|e| e.into_inner()) = made;
    Ok(n)
}

/// A reference made stands under a new number (`placed::restore`'s `moved`); whether it was
/// one of these.
pub(in crate::online) fn renumber(old: u32, new: u32) -> bool {
    let mut m = MADE.write().unwrap_or_else(|e| e.into_inner());
    m.values_mut().find(|r| **r == old).map(|r| *r = new).is_some()
}

/// Where a point is: its cell, the feet and the turn (radians).
type Spot = (FormId, [f32; 3], f32);
/// Where a part stands: its cell, its feet and its three turns (radians).
type Stood = (FormId, [f32; 3], [f32; 3]);

/// Where the terminal, its table and the chest stand for a point facing `spot`'s way. A desk
/// terminal's screen looks along its own +x, a quarter clockwise of its turn [observed: the
/// chairs at the master's own], and the table lies across that. Only a chest leans as its
/// point does.
fn parts_at((cell, at, yaw): Spot, [x, y]: [f32; 2], terminal: bool, table: bool) -> Vec<(Part, Stood)> {
    use std::f32::consts::{FRAC_PI_2, PI};
    if !terminal {
        return vec![(Part::Chest, (cell, at, [x, y, yaw]))];
    }
    let up = if table { TABLE_TOP } else { 0.0 };
    let mut out = vec![(Part::Terminal, (cell, [at[0], at[1], at[2] + up], [0.0, 0.0, yaw - FRAC_PI_2]))];
    if table {
        out.push((Part::Table, (cell, at, [0.0, 0.0, yaw - PI])));
    }
    out
}

/// Whether two turns are one.
fn same_turn(a: f32, b: f32) -> bool {
    let d = (a - b).rem_euclid(std::f32::consts::TAU);
    d.min(std::f32::consts::TAU - d) < 0.01
}

/// The part `key` stands at `spot` (module notes): the one made before when it does, else a
/// new one, with what the old one held.
fn stand(world: &mut fnv_sim::World<'_>, made: &mut Made, key: (String, Part), base: FormId, (cell, pos, rot): Stood) -> Option<FormId> {
    let old = made.get(&key).map(|r| FormId(*r)).filter(|r| world.peek(*r).is_some_and(|s| !s.deleted() && s.base == base));
    let stands = |s: &fnv_sim::world::RefState| s.cell == Some(cell) && (0..3).all(|i| (s.pos[i] - pos[i]).abs() < 0.5) && (0..3).all(|i| same_turn(s.rot[i], rot[i]));
    if let Some(r) = old.filter(|r| world.peek(*r).is_some_and(stands)) {
        return Some(r);
    }
    let new = world.place(base, Some(cell), pos, rot.map(|r| r.rem_euclid(std::f32::consts::TAU)), 1).map_err(|e| warn!("captures: [{}]: {base} cannot be put there: {e:?}", key.0)).ok()?;
    if key.1 == Part::Chest {
        // The base's own things are not the point's.
        let held = old.and_then(|r| world.inventory_mut(r).ok().cloned()).unwrap_or_default();
        if let Ok(inv) = world.inventory_mut(new) {
            *inv = held;
        }
    }
    if let Some(r) = old {
        let _ = world.set_deleted(r, true);
    }
    info!("captures: [{}]: its {:?} is put at ({:.0}, {:.0}, {:.0}) as {new}{}", key.0, key.1, pos[0], pos[1], pos[2], old.map_or(String::new(), |r| format!(", in place of {r}")));
    made.insert(key, new.0);
    Some(new)
}

/// The parts of captures that want none any more go.
fn clear(world: &mut fnv_sim::World<'_>, made: &mut Made, wanted: &BTreeSet<(String, Part)>) {
    made.retain(|key, r| {
        if wanted.contains(key) {
            return true;
        }
        let held = if key.1 == Part::Chest { world.inventory_mut(FormId(*r)).map_or(0, |i| i.iter().count()) } else { 0 };
        let _ = world.set_deleted(FormId(*r), true);
        info!("captures: [{}] has no {:?} of its own any more: {r:08X} is taken away{}", key.0, key.1, if held > 0 { format!(" with {held} kinds of things in it") } else { String::new() });
        false
    });
}

static TERMINALS: RwLock<Vec<u32>> = RwLock::new(Vec::new());
static CHESTS: RwLock<Chests> = RwLock::new(BTreeMap::new());
/// The chests open now, each to whom (module notes).
static OPEN: RwLock<BTreeMap<u32, BTreeSet<SessionId>>> = RwLock::new(BTreeMap::new());
/// The operator's `capture ...` lines, taken by the next frame.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Each point in words, for `captures`.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The points' terminals, whose uses the players' games send here (`terminals`).
pub(super) fn terminals() -> Vec<u32> {
    TERMINALS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whose point's chest container `c` is, if it is one (module notes).
pub(super) fn chest(c: u32) -> Option<(Option<u32>, String)> {
    CHESTS.read().unwrap_or_else(|e| e.into_inner()).get(&c).cloned()
}

/// Whether container `c` is a point's chest that is open to player `s` now.
pub(super) fn open_to(c: u32, s: SessionId) -> bool {
    OPEN.read().unwrap_or_else(|e| e.into_inner()).get(&c).is_some_and(|who| who.contains(&s))
}

/// The chests open to player `s` now (`grants`).
pub(super) fn opened(s: SessionId) -> Vec<u32> {
    OPEN.read().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, who)| who.contains(&s)).map(|(c, _)| *c).collect()
}

/// Lock chest `c` for good (module notes), if it is not; whether it was not.
fn lock_up(world: &mut fnv_sim::World<'_>, c: FormId) -> bool {
    if world.lock_of(c).is_some_and(|l| l.locked && l.level == KEY_ONLY_LEVEL && l.key.is_none()) {
        return false;
    }
    // `seal` takes the lock's key away; the level is the one a player reads as such.
    world.seal(c).and_then(|()| world.lock(c, Some(KEY_ONLY_LEVEL))).is_ok()
}

/// The operator's usage.
pub(in crate::online) const USAGE: &str = "captures | capture give <point> <faction> | capture free <point> | capture loot <point> | capture reload";

/// The operator's `capture <words>`: run by the next round, answered then.
pub(in crate::online) fn ask(words: &str) -> Result<(), String> {
    ASKED.lock().map_err(|_| "busy")?.push(words.to_string());
    Ok(())
}

/// `captures` (admin).
pub(in crate::online) fn shown() -> Vec<String> {
    let s = SHOWN.lock().map(|s| s.clone()).unwrap_or_default();
    if s.is_empty() {
        return vec![if RULES.get().is_empty() { "no points (server.toml's captures names no file)".into() } else { "no point of the captures file is in the world (see the log)".into() }];
    }
    s
}

/// A point found in the load order.
#[derive(Debug)]
struct Point {
    rule: &'static Rule,
    terminal: u32,
    chest: FormId,
    zone: Shape,
    /// Its worldspace and place on the World Map, when they are known.
    map: Option<(u32, [i32; 2])>,
}

/// A point a faction holds, by the real clock (seconds since 1970).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub faction: u32,
    pub since: i64,
    /// When it lapses.
    pub until: i64,
}

/// A capture under way: whose, and the real seconds of this run it began and ends at.
#[derive(Clone, Debug, PartialEq)]
struct Run {
    faction: u32,
    by: String,
    ends: f64,
    here: u8,
}

/// What a round makes of a capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Goes,
    Broken,
    Done,
}

/// A capture that ends at `ends`, at `now` with `here` of its faction in the zone and
/// `need` needed. Too few at its last moment is broken off, not done.
fn step(ends: f64, now: f64, here: usize, need: u8) -> Step {
    if here < usize::from(need) {
        Step::Broken
    } else if now >= ends {
        Step::Done
    } else {
        Step::Goes
    }
}

/// What a point is from `wall` on, when `faction` gets it for `minutes`.
fn held_from(faction: u32, wall: i64, minutes: f64) -> Hold {
    Hold { faction, since: wall, until: wall + ((minutes * 60.0) as i64).max(1) }
}

/// Why a player of `faction` cannot open the chest, if it cannot (its text's key).
fn shut_for(faction: Option<u32>, holder: Option<u32>) -> Option<&'static str> {
    match (faction, holder) {
        (_, None) => Some("capture.chest-nobodys"),
        (f, h) if f != h => Some("capture.chest-theirs"),
        _ => None,
    }
}

/// Why a player of `faction` cannot start a capture, if it cannot (its text's key).
fn refusal(faction: Option<u32>, holder: Option<u32>, running: bool, here: usize, need: u8) -> Option<&'static str> {
    match faction {
        None => Some("capture.no-faction"),
        Some(f) if holder == Some(f) => Some("capture.yours"),
        _ if running => Some("capture.under-way"),
        _ if here < usize::from(need) => Some("capture.too-few"),
        _ => None,
    }
}

/// Real minutes, rounded up, as words' numbers.
fn minutes_left(seconds: f64) -> i64 {
    (seconds / 60.0).ceil().max(1.0) as i64
}

/// The state of it (each frame on a server).
#[derive(Resource, Default)]
pub struct Captures {
    points: Option<Vec<Point>>,
    /// Which reading of the file `points` is of.
    turn: u32,
    holds: BTreeMap<String, Hold>,
    /// Whether the database's rows were taken.
    kept: bool,
    runs: BTreeMap<String, Run>,
    /// The points whose chest is open, and the real second of this run it shuts at.
    opened: BTreeMap<String, f64>,
    /// The point whose window each player has up.
    views: BTreeMap<SessionId, String>,
    /// What each player's screen shows of a capture, and when it was told.
    told: BTreeMap<SessionId, (repl::Faction, f64)>,
    last: f64,
    rng: Option<super::loot::Rng>,
}

impl Captures {
    /// A stream started again (`server::retell`): its screen is told again.
    pub(super) fn tell_again(&mut self, s: SessionId) {
        if let Some(t) = self.told.get_mut(&s) {
            t.0 = repl::Faction::Open;
        }
    }
}

/// The points of the file the load order has (module notes); one that is not whole is left
/// out, with a line for the log.
fn find(rt: &nvf_play::script::Runtime, play: Option<&nvf_play::PlayData>, sim: &mut nvf_play::sim::SimState, made: &mut Made) -> Vec<Point> {
    let placed = sim.world.placed;
    // Where a value names a point of the quest editor's; `None`: it names none.
    let at_point = |rule: &Rule, what: &str| {
        let id = super::rules::point_named(what.split_whitespace().next()?)?;
        Some(super::rules::spot(&rt.game, id).map_err(|e| warn!("captures: [{}]: {e}", rule.name)))
    };
    let named = |what: &str| super::terminals::reference_named(&rt.game, what).map(FormId).filter(|r| placed.get(*r).is_some());
    let mut out = Vec::new();
    let mut wanted: BTreeSet<(String, Part)> = BTreeSet::new();
    for rule in RULES.get() {
        // What the server puts there itself; where its point is not found now, what stands
        // there from before stays.
        let mut own: BTreeMap<Part, FormId> = BTreeMap::new();
        for (what, is_terminal) in [(&rule.terminal, true), (&rule.chest, false)] {
            let Some(spot) = at_point(rule, what) else { continue };
            let lean = super::rules::lean(what);
            for (part, at) in parts_at(spot.unwrap_or((FormId(0), [0.0; 3], 0.0)), lean, is_terminal, rule.table) {
                let key = (rule.name.clone(), part);
                wanted.insert(key.clone());
                let base = match part {
                    Part::Terminal => super::bank::TERMINAL_BASE,
                    Part::Table => TABLE_BASE,
                    Part::Chest => super::bank::VAULT_BASE,
                };
                let Some(base) = rt.game.data.by_edid(base) else {
                    warn!("captures: [{}]: the game's data has no {base}", rule.name);
                    continue;
                };
                if spot.is_ok() {
                    own.extend(stand(&mut sim.world, made, key, base, at).map(|r| (part, r)));
                }
            }
        }
        let zone = match super::zones::parse(&rule.zone) {
            (true, form, ..) => sim.refs.cell_by_edid(form).map(Shape::Cell),
            (false, form, radius, _) => match at_point(rule, form) {
                Some(at) => at.ok().map(|(cell, at, _)| Shape::Sphere { cell, at, radius: radius.unwrap_or(super::zones::DEFAULT_RADIUS) }),
                None => named(form).and_then(|r| super::zones::ref_zone(rt, play, r, radius)),
            },
        };
        let is_chest = |c: &FormId| sim.forms.sig(placed.get(*c).map_or(*c, |p| p.base)) == Some(*b"CONT");
        let terminal = own.get(&Part::Terminal).copied().or_else(|| named(&rule.terminal));
        let chest = own.get(&Part::Chest).copied().or_else(|| named(&rule.chest).filter(is_chest));
        let (Some(zone), Some(terminal), Some(chest)) = (zone.clone(), terminal, chest) else {
            for (key, what, there) in [("zone", &rule.zone, zone.is_some()), ("terminal", &rule.terminal, terminal.is_some()), ("chest", &rule.chest, chest.is_some())] {
                if !there {
                    warn!("captures: [{}]: its {key} {what:?} is not in this world (is its plugin loaded, its point of the editor there?): the point is left out", rule.name);
                }
            }
            continue;
        };
        if super::loot::preset(&rule.loot).is_none() {
            warn!("captures: [{}]: no preset [{}] in the loot file: it gives nothing until there is one", rule.name, rule.loot);
        }
        // Its place on the World Map: what `map` names, else the terminal's, outdoors.
        let on_map = |cell: FormId, pos: [f32; 3]| Some((placed.world_of(cell)?.0, [pos[0] as i32, pos[1] as i32]));
        let outdoors = |r: FormId| placed.get(r).and_then(|p| on_map(p.cell?, p.pos));
        let at = |what: &str| at_point(rule, what).map_or_else(|| named(what).and_then(outdoors), |p| p.ok().and_then(|(cell, pos, _)| on_map(cell, pos)));
        let xy: Vec<i32> = rule.map.split_whitespace().filter_map(|w| w.parse::<f32>().ok()).map(|v| v as i32).collect();
        let map = match xy[..] {
            [x, y] => named("VHDMapMarkerREF").and_then(outdoors).map(|(w, _)| (w, [x, y])),
            _ => Some(rule.map.as_str()).filter(|m| !m.is_empty()).and_then(at).or_else(|| at(&rule.terminal)),
        };
        if map.is_none() {
            warn!("captures: [{}]: its place on the map is not known (map = {:?}): it is listed without a mark", rule.name, rule.map);
        }
        info!("captures: [{}] {:?}: terminal {terminal}, chest {chest}, {} of one faction for {} min, [{}] once, held for {} min; zone {zone:?}", rule.name, rule.title, rule.players, rule.minutes, rule.loot, rule.hold_minutes);
        out.push(Point { rule, terminal: terminal.0, chest, zone, map });
    }
    clear(&mut sim.world, made, &wanted);
    out
}

/// A player in the world, as a round sees it.
struct Seen {
    s: SessionId,
    name: String,
    lang: String,
    /// Its faction, if it is of one.
    faction: Option<u32>,
    alive: bool,
    at: Option<(FormId, [f32; 3])>,
}

/// Words to every player in the world, in the chat and as a notice, each in its language.
fn announce(link: &nvf_net::net::Link, players: &[Seen], key: &str, with: &[(&str, &dyn std::fmt::Display)]) {
    for p in players {
        let text = lang::text(&p.lang, key, with);
        link.send_to(p.s, repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: SPEAKER.into(), text: text.clone() }));
        link.send_to(p.s, repl::pack_notice(&text));
    }
}

/// The window of a point (module notes) for a player with language `l`, `status` at its top.
/// `holder`: who holds it and the real minutes left; `safe`: to a member of that faction, the
/// seconds its chest stays open (0: it is shut).
#[allow(clippy::too_many_arguments)]
fn window(l: &str, rule: &Rule, holder: Option<(&str, i64)>, safe: Option<i64>, run: Option<(&Run, f64)>, faction: Option<&str>, here: usize, may: bool, status: &str) -> repl::WindowView {
    let t = |key: &str, with: &[(&str, &dyn std::fmt::Display)]| lang::text(l, key, with);
    let mut text = String::new();
    if !status.is_empty() {
        text += &format!("{status}\n\n");
    }
    text += &match holder {
        Some((h, left)) => t("capture.held-by", &[("faction", &h), ("minutes", &left)]),
        None => t("capture.held-nobody", &[]),
    };
    text += "\n";
    if let Some(left) = safe {
        text += &format!("{}\n", if left > 0 { t("capture.safe-open", &[("seconds", &left)]) } else { t("capture.safe-shut", &[]) });
    }
    if let Some((r, now)) = run {
        text += &format!("{}\n", t("capture.running", &[("faction", &r.by), ("minutes", &minutes_left(r.ends - now))]));
    }
    text += &format!("\n{}\n", t("capture.how", &[("need", &rule.players), ("minutes", &rule.minutes), ("hold", &rule.hold_minutes)]));
    if faction.is_some() {
        text += &format!("{}\n", t("capture.here", &[("here", &here), ("need", &rule.players)]));
    }
    let mut buttons = Vec::new();
    if safe.is_some() {
        buttons.push(("open".to_string(), t("capture.open", &[("seconds", &rule.open_seconds)])));
    }
    if may {
        buttons.push(("start".to_string(), t("capture.start", &[])));
    }
    buttons.push(("close".to_string(), t("capture.close", &[])));
    repl::WindowView { id: WINDOW.into(), title: rule.title.clone(), text, buttons, ..Default::default() }
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn captures_server(
    time: Res<Time<Real>>,
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut st: ResMut<Captures>,
    mut factions: ResMut<Factions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    play: Option<Res<nvf_play::PlayWorld>>,
    mut scripts: Option<NonSendMut<super::scripting::Scripts>>,
) {
    let online_state = &mut *online_state;
    let used = std::mem::take(&mut online_state.terminals.captures);
    let mut presses: Vec<(SessionId, String)> = Vec::new();
    online_state.repl.window_in.retain(|(s, m)| match m {
        repl::Window::Press { id, button, .. } if id == WINDOW => {
            presses.push((*s, button.clone()));
            false
        }
        _ => true,
    });
    if RULES.get().is_empty() && RULES.turn() == st.turn && ASKED.lock().is_ok_and(|a| a.is_empty()) {
        return;
    }
    if online_state.link.as_ref().is_none_or(|l| !l.is_host()) || !factions.ready() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let st = &mut *st;
    let now = time.elapsed_secs_f64();
    let wall = super::factions::now_secs();
    // The points held as the database kept them, once.
    if !st.kept {
        st.kept = true;
        for r in factions.kept_points() {
            st.holds.insert(r.point.to_ascii_lowercase(), Hold { faction: r.faction, since: r.since, until: r.loot_at });
        }
    }
    // Not before what the database keeps is on the world: it has what was made here before,
    // and its containers' rows would undo the loot put in.
    if !online_state.stash.kept_put() {
        return;
    }
    if st.points.is_none() || st.turn != RULES.turn() {
        st.turn = RULES.turn();
        // Made aside: `placed` asks for them (`is_made`) in its own systems, after this one.
        let mut made = MADE.read().unwrap_or_else(|e| e.into_inner()).clone();
        let before = made.clone();
        let points = find(rt, play.as_deref().map(|p| &p.0), sim, &mut made);
        if made != before {
            *MADE.write().unwrap_or_else(|e| e.into_inner()) = made;
            if let Some(s) = chars.characters.store() {
                s.set_meta(META_MADE, meta());
            }
        }
        *TERMINALS.write().unwrap_or_else(|e| e.into_inner()) = points.iter().map(|p| p.terminal).collect();
        info!("captures: {} of the file's {} points are in the world, {} held", points.len(), RULES.get().len(), st.holds.len());
        st.runs.retain(|n, _| points.iter().any(|p| p.rule.name == *n));
        st.opened.retain(|n, _| points.iter().any(|p| p.rule.name == *n));
        // One of the game's that is no point's chest any more is anyone's.
        for p in st.points.iter().flatten().filter(|p| !points.iter().any(|q| q.chest == p.chest)) {
            if sim.world.peek(p.chest).is_some_and(|s| !s.deleted()) {
                let _ = sim.world.unlock(p.chest);
                info!("captures: {} is no point's chest any more: unlocked", p.chest);
            }
        }
        st.points = Some(points);
        // What the chests' rule is follows this very round.
        st.last = f64::NEG_INFINITY;
    }
    let Captures { points, holds, runs, opened, views, told, last, rng, .. } = st;
    let points = points.as_deref().unwrap_or_default();
    let asked = std::mem::take(&mut *ASKED.lock().unwrap_or_else(|e| e.into_inner()));
    if now - *last < EVERY && used.is_empty() && presses.is_empty() && asked.is_empty() {
        return;
    }
    *last = now;
    for p in points {
        if lock_up(&mut sim.world, p.chest) {
            info!("captures: {}'s chest {} is locked", p.rule.name, p.chest);
        }
    }
    let players: Vec<Seen> = sessions
        .iter()
        .filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing))
        .filter_map(|e| {
            let peer = online_state.peers.of(e.id)?;
            Some(Seen {
                s: e.id,
                name: peer.name.clone(),
                lang: online_state.langs.get(&e.id).cloned().unwrap_or_else(|| lang::ENGLISH.to_string()),
                faction: chars.characters.public_of(e.id).and_then(|c| factions.member_of(c)).map(|f| f.0),
                alive: !chars.life.holds_dead(e.id),
                at: online_state.peers.stand_in(e.id).and_then(|a| stands_at(&sim.world, a)),
            })
        })
        .collect();
    let placed = sim.world.placed;
    let within = |p: &Point, who: &Seen| who.alive && who.at.is_some_and(|(cell, pos)| p.zone.holds(placed, cell, pos));
    let count = |p: &Point, faction: u32| players.iter().filter(|w| w.faction == Some(faction) && within(p, w)).count();
    let mut store: Vec<FactionOp> = Vec::new();
    // The points whose reward is put in now.
    let mut give: Vec<usize> = Vec::new();
    let row = |point: &str, h: &Hold| FactionOp::Point(PointRow { point: point.to_string(), faction: h.faction, since: h.since, loot_at: h.until, waiting: 0 });
    let link = online_state.link.as_ref().expect("hosting");

    // The operator's.
    for words in asked {
        let mut w = words.trim().splitn(3, char::is_whitespace);
        let (verb, name, rest) = (w.next().unwrap_or("").to_ascii_lowercase(), w.next().unwrap_or("").trim().to_ascii_lowercase(), w.next().unwrap_or("").trim());
        if verb == "reload" {
            let file = FILE.read().unwrap_or_else(|e| e.into_inner()).clone();
            super::admin::reply(match file {
                Some(f) => set_file(Some(&f)).map_or_else(|e| format!("the points stay as they were: {e}"), |n| format!("{n} points read again")),
                None => "server.toml's captures names no file".into(),
            });
            continue;
        }
        let Some(i) = points.iter().position(|p| p.rule.name == name) else {
            super::admin::reply(format!("no point {name:?} (captures lists them); {USAGE}"));
            continue;
        };
        let p = &points[i];
        match verb.as_str() {
            "give" => match factions.id_named(rest) {
                Some(f) => {
                    let h = held_from(f, wall, p.rule.hold_minutes);
                    store.push(row(&name, &h));
                    holds.insert(name.clone(), h);
                    runs.remove(&name);
                    opened.remove(&name);
                    info!("captures: the operator gives {name} to faction #{f}");
                    super::admin::reply(format!("{name} is {rest}'s for {} min (its reward: capture loot {name})", p.rule.hold_minutes));
                }
                None => super::admin::reply(format!("no faction {rest:?} (factions lists them)")),
            },
            "free" => {
                holds.remove(&name);
                runs.remove(&name);
                store.push(FactionOp::PointFree { point: name.clone() });
                info!("captures: the operator frees {name}");
                super::admin::reply(format!("{name} is nobody's"));
            }
            "loot" => {
                give.push(i);
                super::admin::reply(format!("{name}: a reward is put into its chest"));
            }
            _ => super::admin::reply(USAGE),
        }
    }

    // A terminal used: its window, within reach of it.
    let name_of = |factions: &Factions, id: u32| factions.name_by_id(id).unwrap_or("?").to_string();
    let show = |factions: &Factions, views: &mut BTreeMap<SessionId, String>, holds: &BTreeMap<String, Hold>, (runs, opened): (&BTreeMap<String, Run>, &BTreeMap<String, f64>), p: &Point, who: &Seen, status: &str| {
        let (hold, run) = (holds.get(&p.rule.name), runs.get(&p.rule.name));
        let holder = hold.map(|h| h.faction);
        let here = who.faction.map_or(0, |f| count(p, f));
        // With too few there it may still be pressed: it says so then, and counts again.
        let may = refusal(who.faction, holder, run.is_some(), usize::MAX, 0).is_none();
        let own = who.faction.map(|f| name_of(factions, f));
        let safe = shut_for(who.faction, holder).is_none().then(|| opened.get(&p.rule.name).map_or(0, |t| (t - now).ceil().max(0.0) as i64));
        let holder = hold.map(|h| (name_of(factions, h.faction), minutes_left((h.until - wall) as f64)));
        let view = window(&who.lang, p.rule, holder.as_ref().map(|(n, left)| (n.as_str(), *left)), safe, run.map(|r| (r, now)), own.as_deref(), here, may, status);
        views.insert(who.s, p.rule.name.clone());
        super::scripting::send_window(link, who.s, &repl::Window::Show(view));
    };
    let far = |p: &Point, s: SessionId| online_state.peers.stand_in(s).is_none_or(|a| super::terminals::out_of_reach(&sim.world, a, p.terminal).is_some());
    for (s, reference) in used {
        let (Some(p), Some(who)) = (points.iter().find(|p| p.terminal == reference), players.iter().find(|w| w.s == s)) else { continue };
        if !who.alive || far(p, s) {
            link.send_to(s, repl::pack_notice(&lang::text(&who.lang, "capture.too-far", &[])));
            continue;
        }
        info!("captures: {} uses {}'s terminal", who.name, p.rule.name);
        show(&factions, views, holds, (runs, opened), p, who, "");
    }
    for (s, button) in presses {
        let view = views.remove(&s);
        let (Some(p), Some(who), "start" | "open") = (view.and_then(|v| points.iter().find(|p| p.rule.name == v)), players.iter().find(|w| w.s == s), button.as_str()) else { continue };
        if !who.alive || far(p, s) {
            link.send_to(s, repl::pack_notice(&lang::text(&who.lang, "capture.too-far", &[])));
            continue;
        }
        let holder = holds.get(&p.rule.name).map(|h| h.faction);
        if button == "open" {
            if let Some(why) = shut_for(who.faction, holder) {
                info!("captures: {} cannot open {}'s chest: {why}", who.name, p.rule.name);
                show(&factions, views, holds, (runs, opened), p, who, &lang::text(&who.lang, why, &[("name", &p.rule.title)]));
                continue;
            }
            info!("captures: {} opens {}'s chest for {} s", who.name, p.rule.name, p.rule.open_seconds);
            opened.insert(p.rule.name.clone(), now + f64::from(p.rule.open_seconds));
            for w in players.iter().filter(|w| w.s == s || (w.faction == holder && within(p, w))) {
                link.send_to(w.s, repl::pack_notice(&lang::text(&w.lang, "capture.opened", &[("name", &p.rule.title), ("seconds", &p.rule.open_seconds)])));
            }
            continue;
        }
        let here = who.faction.map_or(0, |f| count(p, f));
        let why = refusal(who.faction, holder, runs.contains_key(&p.rule.name), here, p.rule.players);
        let (None, Some(f)) = (why, who.faction) else {
            let why = why.unwrap_or("capture.no-faction");
            info!("captures: {} cannot start {}: {why} ({here} of {} there)", who.name, p.rule.name, p.rule.players);
            show(&factions, views, holds, (runs, opened), p, who, &lang::text(&who.lang, why, &[("here", &here), ("need", &p.rule.players)]));
            continue;
        };
        let by = name_of(&factions, f);
        // The scripts may refuse it, in words of their own (`can_capture`).
        let asks = scripts.as_deref_mut().filter(|sc| sc.hooks("can_capture"));
        let said = asks.and_then(|sc| sc.hook(&nvf_lua::Hook::CanCapture { who: super::scripting::who(online_state, &sessions, s), point: p.rule.name.clone(), faction: by.clone() }));
        if let Some(nvf_lua::Answer::Allow(Err(why))) = said {
            info!("captures: a script refuses {}'s start of {}: {why}", who.name, p.rule.name);
            show(&factions, views, holds, (runs, opened), p, who, &why);
            continue;
        }
        super::scripting::emit(nvf_lua::Event::CaptureStart { who: super::scripting::who(online_state, &sessions, s), point: p.rule.name.clone(), faction: by.clone() });
        info!("captures: {by} begins to capture {} ({} started it, {here} there)", p.rule.name, who.name);
        announce(link, &players, "capture.began", &[("faction", &by), ("name", &p.rule.title), ("minutes", &p.rule.minutes)]);
        runs.insert(p.rule.name.clone(), Run { faction: f, by, ends: now + p.rule.minutes * 60.0, here: here.min(255) as u8 });
    }

    // The captures under way, then the points held.
    for (i, p) in points.iter().enumerate() {
        let name = &p.rule.name;
        if let Some(r) = runs.get_mut(name) {
            let here = count(p, r.faction);
            r.here = here.min(255) as u8;
            match step(r.ends, now, here, p.rule.players) {
                Step::Goes => {}
                Step::Broken => {
                    info!("captures: {}'s capture of {name} breaks off: {here} of {} in the zone, {:.0} s before its end", r.by, p.rule.players, r.ends - now);
                    announce(link, &players, "capture.broken", &[("faction", &r.by), ("name", &p.rule.title)]);
                    super::scripting::emit(nvf_lua::Event::CaptureBroken { point: name.clone(), faction: r.by.clone() });
                    runs.remove(name);
                }
                Step::Done => {
                    info!("captures: {} captured {name} ({here} there)", r.by);
                    announce(link, &players, "capture.done", &[("faction", &r.by), ("name", &p.rule.title)]);
                    let from = holds.get(name).and_then(|h| factions.name_by_id(h.faction)).map(str::to_string);
                    super::scripting::emit(nvf_lua::Event::CaptureDone { point: name.clone(), faction: r.by.clone(), from });
                    let h = held_from(r.faction, wall, p.rule.hold_minutes);
                    give.push(i);
                    // Whoever had it open has it no more.
                    opened.remove(name);
                    store.push(row(name, &h));
                    store.push(FactionOp::Log { faction: r.faction, character: 0, action: "capture".into(), detail: name.clone() });
                    factions.captured(r.faction);
                    holds.insert(name.clone(), h);
                    runs.remove(name);
                }
            }
        }
        let Some(h) = holds.get(name) else { continue };
        // Its faction is no more (its rows went with it).
        if factions.name_by_id(h.faction).is_none() {
            info!("captures: {name} is nobody's: its faction is no more");
            holds.remove(name);
            continue;
        }
        if wall >= h.until {
            let by = name_of(&factions, h.faction);
            info!("captures: {name} is nobody's: {by} held it for {} min", (h.until - h.since) / 60);
            announce(link, &players, "capture.lapsed", &[("faction", &by), ("name", &p.rule.title)]);
            holds.remove(name);
            store.push(FactionOp::PointFree { point: name.clone() });
        }
    }
    // The chests open to the members of who holds them, until their time is up.
    let mut open: BTreeMap<u32, BTreeSet<SessionId>> = BTreeMap::new();
    for p in points {
        let holder = holds.get(&p.rule.name).map(|h| h.faction);
        let members = || players.iter().filter(|w| holder.is_some() && w.faction == holder);
        let Some(shuts) = opened.get(&p.rule.name) else { continue };
        if holder.is_some() && now < *shuts {
            open.insert(p.chest.0, members().map(|w| w.s).collect());
            continue;
        }
        opened.remove(&p.rule.name);
        info!("captures: {}'s chest is shut", p.rule.name);
        for w in members().filter(|w| within(p, w)) {
            link.send_to(w.s, repl::pack_notice(&lang::text(&w.lang, "capture.shut", &[("name", &p.rule.title)])));
        }
    }
    *OPEN.write().unwrap_or_else(|e| e.into_inner()) = open;
    *CHESTS.write().unwrap_or_else(|e| e.into_inner()) = points.iter().map(|p| (p.chest.0, (holds.get(&p.rule.name).map(|h| h.faction), p.rule.title.clone()))).collect();
    if let Some(s) = chars.characters.store() {
        for op in store {
            s.faction(op);
        }
    }

    // What each player's screen shows of the capture it stands in.
    told.retain(|s, _| players.iter().any(|p| p.s == *s));
    views.retain(|s, _| players.iter().any(|p| p.s == *s));
    let none = repl::Faction::Capture { title: String::new(), by: String::new(), left: 0, whole: 0, here: 0, need: 0 };
    for who in &players {
        let m = points.iter().find_map(|p| {
            let r = runs.get(&p.rule.name).filter(|_| within(p, who))?;
            Some(repl::Faction::Capture { title: lang::text(&who.lang, "capture.screen", &[("name", &p.rule.title)]), by: r.by.clone(), left: (r.ends - now).ceil().clamp(0.0, 65_535.0) as u16, whole: (p.rule.minutes * 60.0).min(65_535.0) as u16, here: r.here, need: p.rule.players })
        });
        let m = m.unwrap_or_else(|| none.clone());
        let was = told.get(&who.s);
        let tell = match (was, &m) {
            (None, m) => *m != none,
            // The same but for the seconds, which the player's game counts itself.
            (Some((repl::Faction::Capture { title: t, by: b, here: h, need: n, .. }, at)), repl::Faction::Capture { title, by, here, need, .. }) => (t, b, h, n) != (title, by, here, need) || (!title.is_empty() && now - at >= TELL_EVERY),
            _ => true,
        };
        if tell {
            link.send_to(who.s, repl::pack_faction(&m));
            told.insert(who.s, (m, now));
        }
    }

    // What the factions' window and `captures` show.
    factions.points = points
        .iter()
        .map(|p| {
            let h = holds.get(&p.rule.name);
            super::factions::PointSeen {
                id: p.rule.name.clone(),
                title: p.rule.title.clone(),
                map: p.map,
                owner: h.map(|h| (h.faction, h.since)),
                left: h.map(|h| minutes_left((h.until - wall) as f64)),
                run: runs.get(&p.rule.name).map(|r| (r.faction, minutes_left(r.ends - now))),
            }
        })
        .collect();
    let lines = points
        .iter()
        .map(|p| {
            let mut l = format!("{} ({}): ", p.rule.name, p.rule.title);
            l += &match holds.get(&p.rule.name) {
                Some(h) => format!("held by {} for {} min, {} min left", name_of(&factions, h.faction), (wall - h.since) / 60, minutes_left((h.until - wall) as f64)),
                None => "nobody's".to_string(),
            };
            if let Some(shuts) = opened.get(&p.rule.name) {
                l += &format!("; its chest is open for {:.0} s", shuts - now);
            }
            if let Some(r) = runs.get(&p.rule.name) {
                l += &format!("; {} captures it: {} of {} there, {:.0} s left", r.by, r.here, p.rule.players, r.ends - now);
            }
            l
        })
        .collect();
    if let Ok(mut s) = SHOWN.lock() {
        *s = lines;
    }

    // The rewards.
    let give: Vec<(FormId, &'static Rule)> = give.into_iter().map(|i| (points[i].chest, points[i].rule)).collect();
    if give.is_empty() {
        return;
    }
    let rng = rng.get_or_insert_with(super::loot::Rng::new);
    for (chest, rule) in give {
        let Some(preset) = super::loot::preset(&rule.loot) else { continue };
        super::world_loot::add_to(online_state, &mut chars, &mut persist, sim, rt, chest, preset, rng, "captures");
        let Some(h) = holds.get(&rule.name) else { continue };
        let Some(link) = online_state.link.as_ref() else { return };
        for who in players.iter().filter(|w| w.faction == Some(h.faction)) {
            link.send_to(who.s, repl::pack_notice(&lang::text(&who.lang, "capture.loot", &[("name", &rule.title)])));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAM: &str = "[hoover-dam]\ntitle = 'Hoover Dam'\nterminal = 'T'\nzone = 'Z'\nchest = 'C'\nloot = 'capture-dam'\n";

    #[test]
    fn a_file_reads_its_points_with_the_owners_defaults() {
        let r = parse(DAM).unwrap();
        assert_eq!((r[0].name.as_str(), r[0].title.as_str(), r[0].players, r[0].minutes), ("hoover-dam", "Hoover Dam", 5, 15.0));
        assert_eq!((r[0].hold_minutes, r[0].open_seconds), (60.0, 60));
        let r = parse(&format!("{DAM}players = 3\nhold_minutes = 30\nopen-seconds = 90\n")).unwrap();
        assert_eq!((r[0].players, r[0].hold_minutes, r[0].open_seconds), (3, 30.0, 90));
        assert!(parse(&format!("{DAM}loot-minutes = 60\nstack = 3\n")).is_ok(), "a file of before 26.300");
        assert!(parse(&format!("{DAM}open-seconds = 1\n")).is_err());
        assert!(parse("[a]\nterminal = 'T'\nzone = 'Z'\nchest = 'C'\n").unwrap_err().contains("no loot"));
        assert!(parse(&format!("{DAM}players = 0\n")).is_err());
        assert!(parse(&format!("{DAM}minutes = 0\n")).is_err());
        assert!(parse(&format!("{DAM}guards = 3\n")).is_err());
        assert!(parse(&format!("{DAM}{DAM}")).is_err(), "a name twice");
    }

    #[test]
    fn the_template_reads_and_its_presets_are_in_the_loot_template() {
        let points = parse(include_str!("../../../../../tools/online/server/world/captures.toml")).unwrap();
        let loot = super::super::loot::parse(include_str!("../../../../../tools/online/server/economy/loot.toml")).unwrap();
        assert_eq!(points.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["hoover-dam", "nellis", "helios-one"]);
        for p in &points {
            assert!(loot.iter().any(|l| l.name == p.loot), "[{}] names no preset of the template: {}", p.name, p.loot);
            assert_eq!((p.players, p.minutes), (5, 15.0), "the owner's numbers for the test");
        }
    }

    /// §26.294: a capture at points of the quest editor's.
    #[test]
    fn what_is_put_there_faces_as_its_point_does_and_is_kept() {
        use std::f32::consts::{FRAC_PI_2, TAU};
        let rule = &parse("[Gate]\nterminal = 'point:gate'\ntable = true\nchest = 'point:box'\nzone = 'point:gate 900'\nloot = 'a'\n").unwrap()[0];
        assert!(rule.table && rule.name == "gate");
        assert_eq!(super::super::zones::parse(&rule.zone), (false, "point:gate", Some(900.0), None));
        let spot = (FormId(7), [1.0, 2.0, 3.0], FRAC_PI_2);
        // The screen looks a quarter clockwise of the terminal's turn: the point's way.
        assert_eq!(parts_at(spot, [0.2, 0.0], true, true), [(Part::Terminal, (FormId(7), [1.0, 2.0, 58.5], [0.0; 3])), (Part::Table, (FormId(7), [1.0, 2.0, 3.0], [0.0, 0.0, -FRAC_PI_2]))]);
        assert_eq!(parts_at(spot, [0.0; 2], true, false).len(), 1);
        assert_eq!(parts_at(spot, [0.2, 0.1], false, true), [(Part::Chest, (spot.0, spot.1, [0.2, 0.1, FRAC_PI_2]))]);
        assert!(same_turn(0.001, TAU - 0.001) && same_turn(-FRAC_PI_2, 3.0 * FRAC_PI_2) && !same_turn(0.0, 0.1));
        let made: Made = [(("gate".to_string(), Part::Terminal), 0xFF00_0010), (("gate".to_string(), Part::Chest), 0xFF00_0011)].into();
        assert_eq!(parse_meta(&meta_of(&made)), made);
        assert!(parse_meta("").is_empty() && parse_meta("door FF000001 gate\nchest zz gate\n").is_empty());
    }

    #[test]
    fn a_capture_needs_its_number_the_whole_time() {
        assert_eq!(step(900.0, 10.0, 5, 5), Step::Goes);
        assert_eq!(step(900.0, 10.0, 6, 5), Step::Goes);
        assert_eq!(step(900.0, 899.9, 4, 5), Step::Broken, "one went out before the end");
        assert_eq!(step(900.0, 900.0, 5, 5), Step::Done);
        assert_eq!(step(900.0, 900.0, 4, 5), Step::Broken, "too few at the last moment");
    }

    #[test]
    fn who_may_start_one() {
        assert_eq!(refusal(None, None, false, 9, 5), Some("capture.no-faction"));
        assert_eq!(refusal(Some(1), Some(1), false, 9, 5), Some("capture.yours"));
        assert_eq!(refusal(Some(1), Some(2), true, 9, 5), Some("capture.under-way"));
        assert_eq!(refusal(Some(1), Some(2), false, 4, 5), Some("capture.too-few"));
        assert_eq!(refusal(Some(1), Some(2), false, 5, 5), None, "another's may be taken");
        assert_eq!(refusal(Some(1), None, false, 5, 5), None);
    }

    #[test]
    fn a_point_is_held_for_its_time_and_its_chest_is_its_holders() {
        assert_eq!(held_from(1, 1000, 60.0), Hold { faction: 1, since: 1000, until: 4600 });
        assert_eq!(shut_for(Some(1), Some(1)), None);
        assert_eq!(shut_for(Some(2), Some(1)), Some("capture.chest-theirs"));
        assert_eq!(shut_for(None, Some(1)), Some("capture.chest-theirs"));
        assert_eq!(shut_for(None, None), Some("capture.chest-nobodys"));
        assert_eq!(shut_for(Some(1), None), Some("capture.chest-nobodys"));
    }

    #[test]
    fn the_window_offers_the_start_to_one_who_may() {
        let rule = &parse(DAM).unwrap()[0];
        let ids = |w: &repl::WindowView| w.buttons.iter().map(|b| b.0.clone()).collect::<Vec<_>>().join(" ");
        let w = window("en", rule, Some(("Khans", 42)), None, None, Some("Rangers"), 2, true, "Too few.");
        assert_eq!((w.id.as_str(), w.title.as_str(), ids(&w).as_str()), (WINDOW, "Hoover Dam", "start close"));
        assert!(w.text.starts_with("Too few.\n\n") && w.text.contains("Khans") && w.text.contains("42 min") && w.text.contains("2 of 5"), "{}", w.text);
        // A member of the holder's opens the chest there.
        let w = window("en", rule, Some(("Khans", 42)), Some(0), None, Some("Khans"), 2, false, "");
        assert_eq!(ids(&w), "open close");
        assert!(window("en", rule, Some(("Khans", 42)), Some(17), None, Some("Khans"), 2, false, "").text.contains("17 s"));
        let run = Run { faction: 2, by: "Khans".into(), ends: 100.0, here: 5 };
        let w = window("en", rule, None, None, Some((&run, 0.0)), None, 0, false, "");
        assert_eq!(ids(&w), "close");
        assert!(w.text.contains("2 min"), "{}", w.text);
    }
}
