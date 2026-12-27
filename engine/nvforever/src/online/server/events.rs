//! Server events (private fork, docs/design/online-server.md §26.32): rules the server runs
//! on its own clock. The first kind is a **dungeon door** that opens on a schedule: the
//! owner asked (2026-12-06) for a dungeon whose door opens every so often, with warnings in
//! every player's chat before it opens and closes, its guards and loot made anew at each
//! opening.
//!
//! The rules are in a file of their own (server.toml's `events`, `--events <file>`; the
//! template `tools/online/server/world/events.toml`), TOML, one `[name]` table an event:
//!
//! - `door`: the door outside (an Editor ID, a load-order FormID, or `plugin.esp:<its
//!   FormID in the plugin>` for a door without an Editor ID); it must lead somewhere (a
//!   teleport door). `cell`: the dungeon (an interior cell; empty: where the door leads).
//! - `every` (real minutes from one opening to the next), `first` (real minutes from the
//!   server's start to the first opening), `open` (real minutes it stays open, less than
//!   `every`).
//! - `warn`, `close-warn`: the minutes before the opening and the closing at which every
//!   player's chat is told (a list).
//! - `on-close`: `out` (the default) moves every player still inside out by the door when
//!   it closes; `stay` leaves them inside: the door out still opens from inside, the door
//!   in is shut. Either way the players inside at the next opening are moved out before
//!   the dungeon is made anew, so nobody sees its guards stand up round them.
//! - `reset`: `on` (the default) makes the dungeon anew at each opening
//!   (`fnv_game::Game::reset_dungeon`: dead guards back alive as authored, containers back
//!   to their contents, taken loot back, locks locked again, dropped items gone).
//! - `name` (empty: the cell's name) and the words said (`say-warn`, `say-open`,
//!   `say-close-warn`, `say-close`, `say-moved`; `{name}` and `{minutes}` are filled in;
//!   words left empty are not said).
//!
//! **Shut** is the server's seal on the door outside (`fnv_sim::World::seal`, a lock level
//! of its own, 254), in the server's world and so on every player's (the lock is
//! replicated with its level). No key opens it, no lockpick, and no `unlock` rule, neither
//! in the server's checks (`checks`, §26.20) nor in a player's game
//! (`fnv_sim::World::activate`), which shows such a door as inaccessible (§26.244). The
//! door inside gets a lock of its own, open, so it never shares the outside one: the way out is never shut. **Open** is that lock opened; the door's
//! respawn clock (an authored lock) does not run while the event holds it.
//!
//! **The manager** (§26.133; the idea is FOnline's game events, none of its code): every
//! event has a status, [`Status`]: `never` (it has not run), `running` (open now),
//! `passed` (it ran to its end and will run again) or `finished` (it ran `times` times
//! and runs no more). An event may wait for others:
//!
//! - `needs`: a list of `<event>: <status>` (`never`, `running`, `passed`, `finished`, or
//!   `ended` for passed or finished). An event with needs has no schedule of its own: each
//!   time all its needs come to hold it opens `first` minutes later (if they still hold
//!   then), runs for `open` minutes, and then waits until they stop holding and hold
//!   again. `every` is not read for it.
//! - `times`: how many times it runs (0, the default: no limit); after the last its
//!   status is `finished`.
//! - `door` may be left out: such an event only says its words and tells the scripts
//!   (`event_open`, `event_close`), which do the rest: an announcement, a fight's start.
//!
//! So a chain is `[announce]` on a schedule, `[fight] needs = ['announce: passed']`,
//! `[prize] needs = ['fight: passed']`. The state is kept in the database (the meta row
//! [`META_STATE`]: each event's count, its phase and the real time its phase ends,
//! written when it changes): a server started again goes on from the same step, the time
//! it was down counted (an opening that fell due meanwhile happens at the start; an event
//! found open is open again, not made anew). An event new to the file starts as before:
//! shut until `first`.
//!
//! Commands: `events` (each event, its status, its state and when it next changes),
//! `event open|close <name>` (now, for a check, whatever its needs say), `event reset
//! <name>` (as if it never ran). The scripts read `nvf.events.status(name)` and
//! `count(name)`.
//!
//! **Read again** (`rules`, §26.278): each event goes on from where it is, as after a restart:
//! an open one stays open until its time, one that is shut opens when it was to, at most its
//! new `every` (or `first`) from now, and a new one starts as one new to the file. The door of an
//! event taken out is left unlocked.
//!
//! Log: `event: ...`.

use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net::Place;
use nvf_net::repl::{self, chat_channel, Chat};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// Seconds between the events' rounds.
const EVERY: f32 = 1.0;
/// A warning is due this many seconds early, so two warnings due within a round are said
/// once (a first opening 5 minutes away with a 5-minute warning was said twice).
const SLACK: f32 = 1.5;
/// The name the chat shows the server's words under.
const SPEAKER: &str = "Server";

/// What becomes of the players inside when the door closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnClose {
    /// Moved out by the door.
    Out,
    /// Left inside: the way out stays open.
    Stay,
}

/// Where an event is in its life (module notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Never,
    Running,
    Passed,
    Finished,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Never => "never",
            Status::Running => "running",
            Status::Passed => "passed",
            Status::Finished => "finished",
        }
    }
}

/// What an event needs of another's status (`needs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Is(Status),
    /// Passed or finished.
    Ended,
}

impl Need {
    fn holds(self, s: Status) -> bool {
        match self {
            Need::Is(want) => s == want,
            Need::Ended => matches!(s, Status::Passed | Status::Finished),
        }
    }

    fn word(self) -> &'static str {
        match self {
            Need::Is(s) => s.word(),
            Need::Ended => "ended",
        }
    }
}

/// One `needs` line: `<event>: <status>`.
fn need(value: &str) -> Result<(String, Need), String> {
    let (name, word) = value.rsplit_once(':').filter(|(n, w)| !n.trim().is_empty() && !w.trim().is_empty()).ok_or_else(|| format!("needs is <event>: <status>, not {value:?}"))?;
    let need = match word.trim().to_ascii_lowercase().as_str() {
        "never" => Need::Is(Status::Never),
        "running" => Need::Is(Status::Running),
        "passed" => Need::Is(Status::Passed),
        "finished" => Need::Is(Status::Finished),
        "ended" => Need::Ended,
        w => return Err(format!("a status is never, running, passed, finished or ended, not {w:?}")),
    };
    Ok((name.trim().to_string(), need))
}

/// One event as the file gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub name: String,
    /// The door outside; empty: an event without one (module notes).
    pub door: String,
    /// The other events' statuses it waits for, and how many times it runs (0: no limit).
    pub needs: Vec<(String, Need)>,
    pub times: u32,
    pub cell: Option<String>,
    pub every: f32,
    pub first: f32,
    pub open: f32,
    pub warn: Vec<f32>,
    pub close_warn: Vec<f32>,
    pub on_close: OnClose,
    pub reset: bool,
    pub title: Option<String>,
    pub say_warn: String,
    pub say_open: String,
    pub say_close_warn: String,
    pub say_close: String,
    pub say_moved: String,
    /// Loot presets (`loot`, §26.33): a container (a base: every one of it in the cell;
    /// or a placed one) and the preset rolled into it at each opening.
    pub loot: Vec<(String, String)>,
}

impl Rule {
    fn new(name: &str) -> Rule {
        Rule {
            name: name.to_string(),
            door: String::new(),
            needs: Vec::new(),
            times: 0,
            cell: None,
            every: 120.0,
            first: 5.0,
            open: 30.0,
            warn: vec![10.0, 5.0, 1.0],
            close_warn: vec![5.0, 1.0],
            on_close: OnClose::Out,
            reset: true,
            title: None,
            say_warn: "{name} opens in {minutes} min.".into(),
            say_open: "{name} is open for {minutes} min: its guards and loot are back.".into(),
            say_close_warn: "{name} closes in {minutes} min.".into(),
            say_close: "{name} is closed.".into(),
            say_moved: "{name} closed: you were taken outside.".into(),
            loot: Vec::new(),
        }
    }
}

/// A list of minutes (`10 5 1`, `10, 5, 1`), largest first.
fn minutes_list(v: &str) -> Result<Vec<f32>, String> {
    let mut out = Vec::new();
    for w in v.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        out.push(w.parse::<f32>().ok().filter(|m| m.is_finite() && *m > 0.0).ok_or_else(|| format!("not minutes: {w:?}"))?);
    }
    out.sort_by(|a, b| b.total_cmp(a));
    out.dedup();
    Ok(out)
}

fn minutes(v: &str, least: f32) -> Result<f32, String> {
    v.parse::<f32>().ok().filter(|m| m.is_finite() && *m >= least && *m <= 60.0 * 24.0 * 30.0).ok_or_else(|| format!("not minutes (at least {least}): {v:?}"))
}

/// The events file read (module notes, TOML: `crate::server_config::read_toml`); an error
/// names its event and key.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    use crate::server_config::Val;
    let mut rules: Vec<Rule> = Vec::new();
    for s in crate::server_config::read_toml(text)? {
        let name = s.name.trim();
        if name.is_empty() {
            return Err("a key before the first [event]".into());
        }
        if rules.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
            return Err(format!("an event needs a name of its own: [{name}]"));
        }
        let mut r = Rule::new(name);
        for (key, val) in &s.keys {
            let at = |e: String| format!("[{name}] {key}: {e}");
            if key == "loot" {
                let items = match val {
                    Val::One(v) => vec![v.clone()],
                    Val::Many(v) => v.clone(),
                };
                for value in items {
                    let (c, p) = value.rsplit_once(':').filter(|(c, p)| !c.trim().is_empty() && !p.trim().is_empty()).ok_or_else(|| at(format!("loot is <container>: <preset>, not {value:?}")))?;
                    r.loot.push((c.trim().to_string(), p.trim().to_string()));
                }
                continue;
            }
            if key == "needs" {
                let items = match val {
                    Val::One(v) => vec![v.clone()],
                    Val::Many(v) => v.clone(),
                };
                for value in items.iter().filter(|v| !v.trim().is_empty()) {
                    r.needs.push(need(value).map_err(at)?);
                }
                continue;
            }
            // `warn` and `close-warn` may be arrays of minutes.
            let value = match (key.as_str(), val) {
                ("warn" | "close-warn", Val::Many(v)) => v.join(" "),
                _ => val.one(key).map_err(at)?.trim().to_string(),
            };
            let value = value.as_str();
            match key.as_str() {
                "door" => r.door = value.to_string(),
                "times" => r.times = value.parse::<u32>().map_err(|_| at(format!("times is a whole number (0: no limit), not {value:?}")))?,
                "cell" => r.cell = (!value.is_empty()).then(|| value.to_string()),
                "every" => r.every = minutes(value, 1.0).map_err(at)?,
                "first" => r.first = minutes(value, 0.0).map_err(at)?,
                "open" => r.open = minutes(value, 0.5).map_err(at)?,
                "warn" => r.warn = minutes_list(value).map_err(at)?,
                "close-warn" => r.close_warn = minutes_list(value).map_err(at)?,
                "on-close" => {
                    r.on_close = match value.to_ascii_lowercase().as_str() {
                        "out" => OnClose::Out,
                        "stay" => OnClose::Stay,
                        _ => return Err(at(format!("on-close is out or stay, not {value:?}"))),
                    }
                }
                "reset" => {
                    r.reset = match value.to_ascii_lowercase().as_str() {
                        "on" | "true" | "yes" | "1" => true,
                        "off" | "false" | "no" | "0" => false,
                        _ => return Err(at(format!("reset is on or off, not {value:?}"))),
                    }
                }
                "name" => r.title = (!value.is_empty()).then(|| value.to_string()),
                "say-warn" => r.say_warn = value.to_string(),
                "say-open" => r.say_open = value.to_string(),
                "say-close-warn" => r.say_close_warn = value.to_string(),
                "say-close" => r.say_close = value.to_string(),
                "say-moved" => r.say_moved = value.to_string(),
                _ => return Err(format!("[{name}]: unknown key {key:?}")),
            }
        }
        rules.push(r);
    }
    for r in &rules {
        // An event without a door has nothing of a dungeon's.
        if r.door.is_empty() && (r.cell.is_some() || !r.loot.is_empty()) {
            return Err(format!("event [{}]: no door (a cell or loot needs one)", r.name));
        }
        if r.needs.is_empty() && r.open >= r.every {
            return Err(format!("event [{}]: open ({} min) must be less than every ({} min)", r.name, r.open, r.every));
        }
        for (other, _) in &r.needs {
            if other.eq_ignore_ascii_case(&r.name) {
                return Err(format!("event [{}]: it cannot need itself", r.name));
            }
            if !rules.iter().any(|o| o.name.eq_ignore_ascii_case(other)) {
                return Err(format!("event [{}]: needs names {other:?}, which is no event of this file", r.name));
            }
        }
    }
    Ok(rules)
}

static RULES: super::rules::Live<Rule> = super::rules::Live::new();

/// Read the events file (main, at start). No file: no events.
pub fn set_file(path: Option<&std::path::Path>) -> Result<usize, String> {
    let rules = match path {
        Some(p) => {
            // A file of the builds before online stage 9 is converted first (§26.58).
            let p = &crate::config_migration::data_file(p, crate::config_migration::Kind::Events)?;
            parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| format!("{}: {e}", p.display()))?
        }
        None => Vec::new(),
    };
    let n = rules.len();
    RULES.put(rules);
    Ok(n)
}

/// The meta row the events' state is kept in (module notes).
pub(in crate::online) const META_STATE: &str = "events-state";

/// What the operator or a script asks of an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Open,
    Close,
    /// As if it never ran: its count gone, its schedule from the start.
    Reset,
}

/// One event's state for the scripts and the commands.
#[derive(Clone, Debug, PartialEq)]
pub struct EventState {
    pub name: String,
    pub status: Status,
    pub count: u32,
}

/// What the operator asked for (`event open|close|reset <name>`), taken by the next round.
static ASKED: Mutex<Vec<(String, Ask)>> = Mutex::new(Vec::new());
/// Each event's state in words, for `events`.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Each event's state, for the scripts (§26.63, §26.133).
static STATES: Mutex<Vec<EventState>> = Mutex::new(Vec::new());

/// Each event's name, status and count (the scripts' `nvf.events`).
pub(in crate::online) fn states() -> Vec<EventState> {
    STATES.lock().map(|s| s.clone()).unwrap_or_default()
}

/// `event open|close|reset <name>` (admin, the scripts): `Err` when no event has that name.
pub(in crate::online) fn ask(name: &str, what: Ask) -> Result<String, String> {
    let rule = RULES.get().iter().find(|r| r.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no event {name:?} (events lists them)"))?;
    ASKED.lock().map_err(|_| "busy")?.push((rule.name.clone(), what));
    Ok(format!(
        "event {}: {} at the next round",
        rule.name,
        match what {
            Ask::Open => "opens",
            Ask::Close => "closes",
            Ask::Reset => "is as if it never ran",
        }
    ))
}

/// `events` (admin).
pub(in crate::online) fn shown() -> Vec<String> {
    let s = SHOWN.lock().map(|s| s.clone()).unwrap_or_default();
    if s.is_empty() {
        let n = RULES.get().len();
        return vec![if n == 0 { "no events (server.toml's events names none)".into() } else { format!("{n} events, not started yet (the world loads)") }];
    }
    s
}

/// An event's door and dungeon found in the load order.
#[derive(Clone, Debug)]
struct Found {
    /// The door outside, and the one inside (where it leads).
    door: FormId,
    inner: FormId,
    cell: FormId,
    title: String,
    /// Where a player moved out stands: the worldspace (or 0 and an interior), feet, yaw.
    out: (u32, u32, [f32; 3], f32),
    /// The containers loot presets fill: (a base or a placed reference, the preset).
    loot: Vec<(FormId, &'static super::loot::Preset)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Shut, opening at this time.
    Shut { opens: f32 },
    /// Open, shutting at this time; the next opening after (an event with a schedule).
    Open { shuts: f32, next: f32 },
    /// Shut, until its needs come to hold.
    Waiting,
    /// It ran its `times`: shut for good.
    Done,
}

struct Running {
    rule: Rule,
    /// Its door and dungeon; none for an event without a door, or one not found (`broken`).
    found: Option<Found>,
    broken: bool,
    phase: Phase,
    /// The warnings already said for this phase (their minutes).
    said: Vec<f32>,
    /// How many times it ran to its end.
    count: u32,
    /// Whether its needs held at the last round (it opens when they come to hold).
    met: bool,
    /// Opened by a command: its needs are not asked.
    forced: bool,
}

impl Running {
    fn status(&self) -> Status {
        status_of(self.phase, self.count)
    }

    /// Where a new event starts: on its schedule, or waiting for its needs.
    fn first_phase(rule: &Rule, now: f32) -> Phase {
        if rule.needs.is_empty() { Phase::Shut { opens: now + rule.first * 60.0 } } else { Phase::Waiting }
    }
}

fn status_of(phase: Phase, count: u32) -> Status {
    match phase {
        Phase::Open { .. } => Status::Running,
        Phase::Done => Status::Finished,
        _ if count == 0 => Status::Never,
        _ => Status::Passed,
    }
}

/// Whether every need of `rule` holds by the statuses `of`.
fn needs_met(rule: &Rule, of: &BTreeMap<String, Status>) -> bool {
    rule.needs.iter().all(|(n, need)| of.get(&n.to_ascii_lowercase()).is_some_and(|s| need.holds(*s)))
}

/// One event's state as the database keeps it: its count, whether its needs held, its
/// phase and the real times (seconds since 1970) its phase ends.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    count: u32,
    met: bool,
    phase: KeptPhase,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum KeptPhase {
    Shut(i64),
    Open(i64, i64),
    Waiting,
    Done,
}

/// The events' state as the meta row has it: a line an event, tab between its fields.
fn encode_state(all: &[(String, Kept)]) -> String {
    all.iter()
        .map(|(name, k)| {
            let (word, a, b) = match k.phase {
                KeptPhase::Shut(a) => ("shut", a, 0),
                KeptPhase::Open(a, b) => ("open", a, b),
                KeptPhase::Waiting => ("waiting", 0, 0),
                KeptPhase::Done => ("done", 0, 0),
            };
            format!("{name}\t{}\t{}\t{word}\t{a}\t{b}", k.count, u8::from(k.met))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// [`encode_state`] read back; a line that does not read is left out.
fn decode_state(text: &str) -> BTreeMap<String, Kept> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let [name, count, met, word, a, b] = f[..] else { continue };
        let (Ok(count), Ok(a), Ok(b)) = (count.parse::<u32>(), a.parse::<i64>(), b.parse::<i64>()) else { continue };
        let phase = match word {
            "shut" => KeptPhase::Shut(a),
            "open" => KeptPhase::Open(a, b),
            "waiting" => KeptPhase::Waiting,
            "done" => KeptPhase::Done,
            _ => continue,
        };
        out.insert(name.to_ascii_lowercase(), Kept { count, met: met == "1", phase });
    }
    out
}

/// Real time now, seconds since 1970.
fn wall_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The events' state (each frame on a server).
#[derive(Resource, Default)]
pub struct Events {
    running: Option<Vec<Running>>,
    last: f32,
    /// What the database has of it (`META_STATE`), to write only what changed.
    kept: String,
    /// Which reading of the file `running` is of.
    turn: u32,
    /// The events' state as the file was read again, with the warnings said: they go on from it.
    again: Option<(String, BTreeMap<String, Vec<f32>>)>,
}

/// `{name}` and `{minutes}` filled in.
fn words(template: &str, name: &str, minutes: f32) -> String {
    let m = if (minutes - minutes.round()).abs() < 0.05 { format!("{}", minutes.round() as i64) } else { format!("{minutes:.1}") };
    template.replace("{name}", name).replace("{minutes}", &m)
}

/// A form named in the events file: `plugin.esp:<hex>` (its FormID in the plugin, the
/// plugin's load-order index put on), else an Editor ID or a load-order FormID.
pub(in crate::online) fn form(game: &fnv_game::Game<'_>, s: &str) -> Result<FormId, String> {
    if let Some((plugin, hex)) = s.rsplit_once(':').filter(|(p, _)| p.contains('.')) {
        let i = game.data.load_order.iter().position(|p| p.eq_ignore_ascii_case(plugin.trim())).ok_or_else(|| format!("{plugin} is not in the load order"))?;
        let local = u32::from_str_radix(hex.trim().trim_start_matches("0x"), 16).map_err(|_| format!("not a FormID: {hex:?}"))?;
        return Ok(FormId(((i as u32) << 24) | (local & 0x00FF_FFFF)));
    }
    fnv_game::functions::console::form(game, s)
}

/// The rule's door and dungeon found (module notes).
fn find(game: &fnv_game::Game<'_>, rule: &Rule) -> Result<Found, String> {
    let placed = game.world.placed;
    let door = form(game, &rule.door)?;
    let p = placed.get(door).ok_or_else(|| format!("door {door} is no placed reference"))?;
    let tp = p.teleport.ok_or_else(|| format!("door {door} leads nowhere (no teleport)"))?;
    let inner = tp.door;
    let ip = placed.get(inner).ok_or_else(|| format!("the door {door} leads to ({inner}) is not placed"))?;
    let cell = match &rule.cell {
        Some(c) => form(game, c)?,
        None => ip.cell.ok_or_else(|| format!("the door {inner} has no cell"))?,
    };
    if placed.world_of(cell).is_some() {
        return Err(format!("{} is not an interior cell", game.data.name(cell)));
    }
    // Out by the door inside: where its own teleport puts a player (by the door outside).
    let (pos, yaw) = ip.teleport.map_or((p.pos, p.rot[2]), |t| (t.pos, t.rot[2]));
    let out = match p.cell.and_then(|c| placed.world_of(c)) {
        Some(w) => (w.0, 0, pos, yaw),
        None => (0, p.cell.map_or(0, |c| c.0), pos, yaw),
    };
    let title = rule.title.clone().unwrap_or_else(|| {
        let n = game.data.name(cell);
        if n == cell.to_string() { rule.name.clone() } else { n.to_string() }
    });
    let mut loot = Vec::new();
    for (c, name) in &rule.loot {
        let Some(p) = super::loot::preset(name) else {
            error!("event: {}: loot preset {name:?} is not in the loot file: that line is left out", rule.name);
            continue;
        };
        match form(game, c) {
            Ok(id) => loot.push((id, p)),
            Err(e) => error!("event: {}: loot container {c:?}: {e}; that line is left out", rule.name),
        }
    }
    Ok(Found { door, inner, cell, title, out, loot })
}

/// The door outside shut (sealed) or open; the door inside always a
/// lock of its own, open (module notes).
fn set_door(world: &mut fnv_sim::World<'_>, f: &Found, open: bool) {
    if world.peek(f.inner).and_then(|s| s.lock).is_none_or(|l| l.locked) {
        // A lock of its own (so `lock_source` no longer reads the outside one), then open.
        let _ = world.lock(f.inner, Some(0));
        let _ = world.unlock(f.inner);
    }
    if open {
        let _ = world.unlock(f.door);
    } else {
        let _ = world.seal(f.door);
    }
    // Not the respawn's to lock again while the event holds it.
    world.stop_respawn_clock(f.door, fnv_sim::respawn_clocks::ClockKind::Unlocked);
}

/// The players in `cell`.
fn inside(online_state: &OnlineState, cell: FormId) -> Vec<u8> {
    online_state.peers.slots().filter(|(_, p)| !p.lost && p.samples.back().is_some_and(|(_, s)| s.place == Place::Interior(cell.0))).map(|(id, _)| id).collect()
}

/// Words to every player: a chat line on Everyone and a notice.
fn announce(online_state: &OnlineState, text: &str) {
    // Words left empty in the file are not said.
    if text.trim().is_empty() {
        return;
    }
    let Some(link) = online_state.link.as_ref() else { return };
    let line = repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: SPEAKER.into(), text: text.into() });
    for (id, _) in online_state.peers.slots() {
        link.send_reliable(Some(id), line.clone());
        link.send_reliable(Some(id), repl::pack_notice(text));
    }
    info!("event: said to {} players: {text}", online_state.peers.len());
}

/// The players inside moved out by the door, each told `text`.
fn move_out(online_state: &mut OnlineState, vet: &mut crate::online::ServerChecks, sessions: &crate::online::Sessions, f: &Found, text: &str, now: f32) -> usize {
    let ids = inside(online_state, f.cell);
    let (world, interior, pos, yaw) = f.out;
    let place = if interior != 0 { Place::Interior(interior) } else { Place::Exterior(world) };
    for &id in &ids {
        let Some(link) = online_state.link.as_ref() else { break };
        if let Some(s) = sessions.session(id) {
            vet.authority.expect(s, place, pos, now);
        }
        link.send_reliable(Some(id), repl::pack_life(&repl::Life::SpawnAt { world, interior, pos, yaw, kit: Vec::new() }));
        link.send_reliable(Some(id), repl::pack_notice(text));
        info!("event: player {} ({}) moved out of {} to ({:.0}, {:.0}, {:.0})", id + 1, online_state.peers.slot(id).map_or("?", |p| p.name.as_str()), f.title, pos[0], pos[1], pos[2]);
    }
    ids.len()
}

/// Minutes from now to `at`, for the words.
fn left(at: f32, now: f32) -> f32 {
    ((at - now) / 60.0).max(0.0)
}

/// Each frame on a server (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn events_server(time: Res<Time>, mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>, mut ev: ResMut<Events>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let vet = &mut *vet;
    let chars = &mut *chars;
    let ev = &mut *ev;
    let now = time.elapsed_secs();
    if now - ev.last < EVERY {
        return;
    }
    ev.last = now;
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let online_state = &mut *online_state;
    // Not before the database was read: the events' state is in it.
    if ev.running.is_none() && !chars.characters.store_opened() {
        return;
    }
    let wall = wall_now();
    let turn = RULES.turn();
    let rules = RULES.get();
    if ev.turn != turn {
        ev.turn = turn;
        if let Some(was) = ev.running.take() {
            // The doors of events that are no more, or have another now, are nobody's.
            for r in was.iter().filter(|r| !rules.iter().any(|n| n.name.eq_ignore_ascii_case(&r.rule.name) && n.door == r.rule.door)) {
                if let Some(f) = &r.found {
                    let _ = sim.world.unlock(f.door);
                    info!("event: {} is no more at {}: the door is left unlocked", r.rule.name, f.door);
                }
            }
            let said = was.iter().map(|r| (r.rule.name.to_ascii_lowercase(), r.said.clone())).collect();
            ev.again = Some((encode_state(&kept_of(&was, now, wall)), said));
            if let (true, Ok(mut shown), Ok(mut states)) = (rules.is_empty(), SHOWN.lock(), STATES.lock()) {
                shown.clear();
                states.clear();
            }
        }
    }
    if rules.is_empty() {
        return;
    }
    // Started once the world is there: each door found, and each event where the database
    // kept it (module notes), else at its start.
    if ev.running.is_none() {
        // From the database once; after that from where the events were.
        let first = chars.characters.take_events_state().unwrap_or_default();
        let again = ev.again.take();
        let reread = again.is_some();
        let (kept_text, said) = again.unwrap_or((first, BTreeMap::new()));
        let kept = decode_state(&kept_text);
        if !reread {
            ev.kept = kept_text;
        }
        let at = |w: i64| now + (w - wall) as f32;
        let mut list = Vec::new();
        for rule in rules {
            let was = kept.get(&rule.name.to_ascii_lowercase()).copied();
            let (phase, count, met) = match was {
                Some(k) => (
                    match k.phase {
                        // One that waited for others and has a schedule now, or the other way.
                        KeptPhase::Waiting if rule.needs.is_empty() => Running::first_phase(rule, now),
                        KeptPhase::Shut(a) if reread => Phase::Shut { opens: at(a).min(now + 60.0 * if rule.needs.is_empty() { rule.every.max(rule.first) } else { rule.first }) },
                        KeptPhase::Shut(a) => Phase::Shut { opens: at(a) },
                        // More runs are allowed now.
                        KeptPhase::Done if reread && (rule.times == 0 || k.count < rule.times) => Running::first_phase(rule, now),
                        KeptPhase::Open(a, b) => Phase::Open { shuts: at(a), next: at(b) },
                        KeptPhase::Waiting => Phase::Waiting,
                        KeptPhase::Done => Phase::Done,
                    },
                    k.count,
                    k.met,
                ),
                None => (Running::first_phase(rule, now), 0, false),
            };
            let open = matches!(phase, Phase::Open { .. });
            let (found, broken) = if rule.door.is_empty() {
                (None, false)
            } else {
                match nvf_play::script::with_world(rt, sim, |rt| find(&rt.game, rule)) {
                    Ok(f) => {
                        set_door(&mut sim.world, &f, open);
                        info!(
                            "event: {} ({}): door {} into {} ({}), open {} min every {} min, the first in {} min, players inside on closing: {}, made anew at each opening: {}",
                            rule.name,
                            f.title,
                            f.door,
                            rt.game.data.name(f.cell),
                            f.cell,
                            rule.open,
                            rule.every,
                            rule.first,
                            if rule.on_close == OnClose::Out { "moved out" } else { "stay" },
                            if rule.reset { "yes" } else { "no" }
                        );
                        (Some(f), false)
                    }
                    Err(e) => {
                        error!("event: {}: {e}; the event does not run", rule.name);
                        (None, true)
                    }
                }
            };
            if rule.door.is_empty() {
                info!("event: {}: no door (its words and the scripts' events only), open {} min", rule.name, rule.open);
            }
            if !rule.needs.is_empty() || rule.times > 0 {
                info!("event: {}: needs {}; runs {}", rule.name, if rule.needs.is_empty() { "nothing".to_string() } else { needs_words(rule) }, if rule.times == 0 { "without limit".to_string() } else { format!("{} times", rule.times) });
            }
            if was.is_some() {
                info!("event: {}: goes on as {}: {}, run {count} times, {}", rule.name, if reread { "it was" } else { "the database kept it" }, status_of(phase, count).word(), phase_words(phase, now));
            }
            let said = said.get(&rule.name.to_ascii_lowercase()).cloned().unwrap_or_default();
            list.push(Running { rule: rule.clone(), found, broken, phase, said, count, met, forced: false });
        }
        ev.running = Some(list);
    }
    let asked: Vec<(String, Ask)> = ASKED.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    let Some(running) = ev.running.as_mut() else { return };
    // Each event's status as this round found it: what the others' needs are asked of.
    let before: BTreeMap<String, Status> = running.iter().map(|r| (r.rule.name.to_ascii_lowercase(), r.status())).collect();
    let mut shown = Vec::new();
    let mut states = Vec::new();
    for run in running.iter_mut() {
        if run.broken {
            shown.push(format!("{}: not running (its door or cell was not found; see the log)", run.rule.name));
            continue;
        }
        let f = run.found.clone();
        let rule = &run.rule;
        let title = f.as_ref().map_or_else(|| rule.title.clone().unwrap_or_else(|| rule.name.clone()), |f| f.title.clone());
        let met = needs_met(rule, &before);
        for (name, what) in asked.iter().filter(|(n, _)| *n == rule.name) {
            run.phase = match (run.phase, *what) {
                (Phase::Shut { .. } | Phase::Waiting | Phase::Done, Ask::Open) => {
                    run.forced = true;
                    Phase::Shut { opens: now }
                }
                (Phase::Open { next, .. }, Ask::Close) => Phase::Open { shuts: now, next },
                (p, Ask::Reset) => {
                    if let (Phase::Open { .. }, Some(f)) = (p, f.as_ref()) {
                        set_door(&mut sim.world, f, false);
                    }
                    run.count = 0;
                    run.met = false;
                    run.forced = false;
                    run.said.clear();
                    info!("event: {name}: as if it never ran (asked)");
                    Running::first_phase(rule, now)
                }
                (p, what) => {
                    info!("event: {name}: already {}", if what == Ask::Open { "open" } else { "shut" });
                    p
                }
            };
        }
        match run.phase {
            // Its needs came to hold: it opens `first` minutes on.
            Phase::Waiting => {
                if met && !run.met {
                    run.phase = Phase::Shut { opens: now + rule.first * 60.0 };
                    run.said.clear();
                    info!("event: {title}: its needs hold ({}): it opens in {} min", needs_words(rule), rule.first);
                }
            }
            // An event with needs opens only while they hold.
            Phase::Shut { .. } if !rule.needs.is_empty() && !met && !run.forced => {
                run.phase = Phase::Waiting;
                run.said.clear();
                info!("event: {title}: its needs hold no more ({}): it waits", needs_words(rule));
            }
            Phase::Shut { opens } => {
                if let Some(&m) = rule.warn.iter().rev().find(|&&m| now + SLACK >= opens - m * 60.0 && now < opens && !run.said.contains(&m)) {
                    // Only the nearest warning due is said (a late start skips the larger ones).
                    run.said.extend(rule.warn.iter().filter(|&&w| w >= m));
                    announce(online_state, &words(&rule.say_warn, &title, left(opens, now).ceil().max(1.0).min(m)));
                }
                if now >= opens {
                    if let Some(f) = f.as_ref() {
                        // Nobody stands inside while it is made anew.
                        move_out(online_state, vet, &sessions, f, &words(&rule.say_moved, &f.title, 0.0), now);
                        if rule.reset {
                            // The dungeon made anew and its loot given in one lending of the
                            // world to the scripts (stage 5); the database told after.
                            let (done, filled) = nvf_play::script::with_world(rt, sim, |rt| {
                                let done = rt.game.reset_dungeon(f.cell);
                                (done, fill_loot(&mut rt.game, f, &mut ev_rng()))
                            });
                            if let Some(store) = chars.characters.store() {
                                for r in done.kept() {
                                    store.forget_items(nvf_store::OWNER_CONTAINER, &crate::online::server::stash::owner(r.0));
                                }
                                // Items back and drops cleared: their loose rows go (§26.45).
                                let gone: Vec<u32> = done.items.iter().chain(&done.cleared).map(|r| r.0).collect();
                                if !gone.is_empty() {
                                    store.set_loose(Vec::new(), gone, false);
                                }
                            }
                            // Given by the loot presets: kept as one operation, each container's
                            // rows as they are now (§26.45).
                            if !filled.is_empty() {
                                use super::ops::{Command, Holder, Live};
                                let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Default::default() };
                                let mut cmd = Command::new("loot", "server", format!("{}: {} containers from presets", f.title, filled.len()), fnv_game::online::ops::Plan::new());
                                for r in &filled {
                                    cmd = cmd.rows_of(Holder::Container(*r));
                                }
                                persist.ops.keep(&mut live, cmd);
                            }
                            let filled = filled.len();
                            info!(
                                "event: {} made anew: {filled} containers given loot from presets, {} guards back alive, {} containers refilled, {} items back, {} locks locked again, {} dropped items cleared",
                                f.title,
                                done.actors.len(),
                                done.containers.len(),
                                done.items.len(),
                                done.locks.len(),
                                done.cleared.len()
                            );
                        }
                        set_door(&mut sim.world, f, true);
                    }
                    run.phase = Phase::Open { shuts: now + rule.open * 60.0, next: opens.max(now - rule.every * 60.0) + rule.every * 60.0 };
                    run.said.clear();
                    announce(online_state, &words(&rule.say_open, &title, rule.open));
                    match f.as_ref() {
                        Some(f) => info!("event: {title} open: door {} unlocked", f.door),
                        None => info!("event: {title} open (run {} begins)", run.count + 1),
                    }
                    super::scripting::emit(nvf_lua::Event::EventOpen { name: rule.name.clone() });
                }
            }
            Phase::Open { shuts, next } => {
                if let Some(f) = f.as_ref() {
                    world_hold(&mut sim.world, f);
                }
                if let Some(&m) = rule.close_warn.iter().rev().find(|&&m| now + SLACK >= shuts - m * 60.0 && now < shuts && !run.said.contains(&m)) {
                    run.said.extend(rule.close_warn.iter().filter(|&&w| w >= m));
                    announce(online_state, &words(&rule.say_close_warn, &title, left(shuts, now).ceil().max(1.0).min(m)));
                }
                if now >= shuts {
                    let mut moved = 0;
                    if let Some(f) = f.as_ref() {
                        set_door(&mut sim.world, f, false);
                        if rule.on_close == OnClose::Out {
                            moved = move_out(online_state, vet, &sessions, f, &words(&rule.say_moved, &f.title, 0.0), now);
                        }
                    }
                    // It ran to its end: once more of its `times`, then on its schedule
                    // again, or waiting for its needs to hold anew.
                    run.count += 1;
                    run.forced = false;
                    run.phase = if rule.times > 0 && run.count >= rule.times {
                        Phase::Done
                    } else if rule.needs.is_empty() {
                        Phase::Shut { opens: next.max(now + 1.0) }
                    } else {
                        Phase::Waiting
                    };
                    run.said.clear();
                    announce(online_state, &words(&rule.say_close, &title, 0.0));
                    match f.as_ref() {
                        Some(f) => info!("event: {title} shut: door {} locked, {moved} players moved out, {} still inside; run {} times, {}", f.door, inside(online_state, f.cell).len(), run.count, run.status().word()),
                        None => info!("event: {title} shut; run {} times, {}", run.count, run.status().word()),
                    }
                    super::scripting::emit(nvf_lua::Event::EventClose { name: rule.name.clone() });
                }
            }
            Phase::Done => {}
        }
        run.met = met;
        let inside_now = f.as_ref().map_or(0, |f| inside(online_state, f.cell).len());
        states.push(EventState { name: rule.name.clone(), status: run.status(), count: run.count });
        let needs = if rule.needs.is_empty() { String::new() } else { format!("; needs {} ({})", needs_words(rule), if met { "they hold" } else { "they do not hold" }) };
        shown.push(format!("{} ({title}): {}, run {} times{}; {}; {inside_now} players inside{needs}", rule.name, run.status().word(), run.count, if rule.times > 0 { format!(" of {}", rule.times) } else { String::new() }, phase_words(run.phase, now)));
    }
    // Kept in the database when it changed.
    let all = kept_of(running, now, wall);
    // The same step read a second later differs by a second's rounding: only a real
    // change is written.
    let same = |a: &BTreeMap<String, Kept>, b: &BTreeMap<String, Kept>| {
        let near = |x: i64, y: i64| (x - y).abs() <= 2;
        a.len() == b.len()
            && a.iter().all(|(n, k)| {
                b.get(n).is_some_and(|o| {
                    k.count == o.count
                        && k.met == o.met
                        && match (k.phase, o.phase) {
                            (KeptPhase::Shut(x), KeptPhase::Shut(y)) => near(x, y),
                            (KeptPhase::Open(x, p), KeptPhase::Open(y, q)) => near(x, y) && near(p, q),
                            (x, y) => x == y,
                        }
                })
            })
    };
    let text = encode_state(&all);
    if !same(&decode_state(&text), &decode_state(&ev.kept)) {
        if let Some(store) = chars.characters.store() {
            store.set_meta(META_STATE, text.clone());
            ev.kept = text;
        }
    }
    if let Ok(mut s) = SHOWN.lock() {
        *s = shown;
    }
    if let Ok(mut s) = STATES.lock() {
        *s = states;
    }
}

/// The events' state to keep, each phase's end as real time; one not found is left out.
fn kept_of(running: &[Running], now: f32, wall: i64) -> Vec<(String, Kept)> {
    let to_wall = |t: f32| wall + (t - now).round() as i64;
    running
        .iter()
        .filter(|r| !r.broken)
        .map(|r| {
            let phase = match r.phase {
                Phase::Shut { opens } => KeptPhase::Shut(to_wall(opens)),
                Phase::Open { shuts, next } => KeptPhase::Open(to_wall(shuts), to_wall(next)),
                Phase::Waiting => KeptPhase::Waiting,
                Phase::Done => KeptPhase::Done,
            };
            (r.rule.name.clone(), Kept { count: r.count, met: r.met, phase })
        })
        .collect()
}

/// An event's needs in words: `announce: passed, fight: ended`.
fn needs_words(rule: &Rule) -> String {
    rule.needs.iter().map(|(n, need)| format!("{n}: {}", need.word())).collect::<Vec<_>>().join(", ")
}

/// A phase in words, for `events` and the log.
fn phase_words(phase: Phase, now: f32) -> String {
    match phase {
        Phase::Shut { opens } => format!("shut, opens in {:.1} min", left(opens, now)),
        Phase::Open { shuts, .. } => format!("open, shuts in {:.1} min", left(shuts, now)),
        Phase::Waiting => "shut, waits for its needs".to_string(),
        Phase::Done => "shut for good".to_string(),
    }
}

/// The server's random source for loot.
fn ev_rng() -> std::sync::MutexGuard<'static, super::loot::Rng> {
    LOOT_RNG.get_or_init(|| Mutex::new(super::loot::Rng::new())).lock().unwrap_or_else(|e| e.into_inner())
}

static LOOT_RNG: OnceLock<Mutex<super::loot::Rng>> = OnceLock::new();

/// The dungeon's containers that a loot line names, each emptied and given a roll of its
/// preset (`loot`, §26.33). Returns the containers filled.
fn fill_loot(game: &mut fnv_game::Game<'_>, f: &Found, rng: &mut super::loot::Rng) -> Vec<FormId> {
    if f.loot.is_empty() {
        return Vec::new();
    }
    let placed = game.world.placed;
    let forms = game.world.forms;
    let refs: Vec<FormId> = placed.by_cell.get(&f.cell).into_iter().flatten().copied().collect();
    let mut filled = Vec::new();
    for r in refs {
        let Some(p) = placed.get(r) else { continue };
        if forms.sig(p.base).as_ref() != Some(b"CONT") {
            continue;
        }
        // A line naming this container wins over one naming its base.
        let Some((_, preset)) = f.loot.iter().find(|(c, _)| *c == r).or_else(|| f.loot.iter().find(|(c, _)| *c == p.base)) else { continue };
        // Through the world itself, not console lines: a FormID of digits only reads as a
        // number there (00015169, the Stimpak, was no form), so most rolls were lost.
        let _ = game.world.remove_all_items(r);
        let got = super::loot::give(game, r, preset, rng, "event");
        debug!("event: loot: {} {r} from [{}]: {}", game.data.name(p.base), preset.name, if got.is_empty() { "nothing this time".into() } else { got.join(", ") });
        filled.push(r);
    }
    filled
}

/// While open: the door's respawn clock does not run (module notes).
fn world_hold(world: &mut fnv_sim::World<'_>, f: &Found) {
    world.stop_respawn_clock(f.door, fnv_sim::respawn_clocks::ClockKind::Unlocked);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_events_file_reads_its_blocks_and_defaults() {
        let r = parse("# events\n[bunker]\ndoor = 'abbunker.esp:00096B'\ncell = 'bunkermultiplayer1'\nevery = 60\nopen = 20 # minutes\nwarn = [1, 10, 5]\nclose-warn = '5 1'\non-close = 'stay'\n").unwrap();
        assert_eq!(r.len(), 1);
        let b = &r[0];
        assert_eq!((b.door.as_str(), b.cell.as_deref(), b.every, b.open), ("abbunker.esp:00096B", Some("bunkermultiplayer1"), 60.0, 20.0));
        assert_eq!(b.warn, vec![10.0, 5.0, 1.0]);
        assert_eq!(b.close_warn, vec![5.0, 1.0]);
        assert_eq!(b.on_close, OnClose::Stay);
        assert!(b.reset);
    }

    #[test]
    fn an_events_file_refuses_what_cannot_run() {
        assert!(parse("door = 'x'\n").is_err());
        assert!(parse("[a]\ndoor = 'd'\nevery = 10\nopen = 10\n").is_err());
        assert!(parse("[a]\ndoor = 'd'\nbogus = 1\n").is_err());
        assert!(parse("[a]\ndoor = 'd'\n[A]\ndoor = 'e'\n").is_err());
    }

    #[test]
    fn an_events_file_reads_a_chain() {
        let r = parse("[announce]\nevery = 60\nopen = 1\n\n[fight]\ndoor = 'd'\nneeds = ['announce: passed']\nfirst = 0\nopen = 20\n\n[prize]\nneeds = ['fight: Ended', 'announce:passed']\ntimes = 3\nevery = 1\nopen = 5\n").unwrap();
        assert_eq!(r.len(), 3);
        assert!(r[0].door.is_empty() && r[0].needs.is_empty());
        assert_eq!(r[1].needs, vec![("announce".to_string(), Need::Is(Status::Passed))]);
        assert_eq!(r[2].needs, vec![("fight".to_string(), Need::Ended), ("announce".to_string(), Need::Is(Status::Passed))]);
        assert_eq!(r[2].times, 3);
        // An unknown event, itself, a status that is none, a cell with no door.
        assert!(parse("[a]\nneeds = ['b: passed']\n").is_err());
        assert!(parse("[a]\nneeds = ['a: passed']\n").is_err());
        assert!(parse("[a]\n[b]\nneeds = ['a: sometime']\n").is_err());
        assert!(parse("[a]\ncell = 'c'\n").is_err());
    }

    #[test]
    fn a_status_follows_the_phase_and_the_count() {
        assert_eq!(status_of(Phase::Shut { opens: 1.0 }, 0), Status::Never);
        assert_eq!(status_of(Phase::Waiting, 0), Status::Never);
        assert_eq!(status_of(Phase::Open { shuts: 1.0, next: 2.0 }, 0), Status::Running);
        assert_eq!(status_of(Phase::Shut { opens: 1.0 }, 2), Status::Passed);
        assert_eq!(status_of(Phase::Waiting, 1), Status::Passed);
        assert_eq!(status_of(Phase::Done, 3), Status::Finished);
        let rules = parse("[a]\n[b]\n[c]\nneeds = ['a: ended', 'b: running']\n").unwrap();
        let of = |a, b| BTreeMap::from([("a".to_string(), a), ("b".to_string(), b)]);
        assert!(needs_met(&rules[2], &of(Status::Passed, Status::Running)));
        assert!(needs_met(&rules[2], &of(Status::Finished, Status::Running)));
        assert!(!needs_met(&rules[2], &of(Status::Never, Status::Running)));
        assert!(!needs_met(&rules[2], &of(Status::Passed, Status::Passed)));
        assert!(needs_met(&rules[0], &of(Status::Never, Status::Never)));
    }

    #[test]
    fn the_state_kept_reads_back() {
        let all = vec![
            ("Announce".to_string(), Kept { count: 4, met: false, phase: KeptPhase::Shut(1_797_000_000) }),
            ("fight".to_string(), Kept { count: 3, met: true, phase: KeptPhase::Open(1_797_000_600, 1_797_003_600) }),
            ("prize".to_string(), Kept { count: 3, met: true, phase: KeptPhase::Done }),
            ("later".to_string(), Kept { count: 0, met: false, phase: KeptPhase::Waiting }),
        ];
        let back = decode_state(&encode_state(&all));
        assert_eq!(back.len(), 4);
        for (name, k) in &all {
            assert_eq!(back.get(&name.to_ascii_lowercase()), Some(k));
        }
        assert!(decode_state("").is_empty());
        assert_eq!(decode_state("x\tnot\t0\tshut\t1\t0\nfight\t1\t1\tdone\t0\t0").len(), 1);
    }

    #[test]
    fn the_words_fill_in_name_and_minutes() {
        assert_eq!(words("{name} opens in {minutes} min.", "The bunker", 5.0), "The bunker opens in 5 min.");
        assert_eq!(words("{minutes}", "x", 1.5), "1.5");
    }
}
