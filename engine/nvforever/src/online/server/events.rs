//! Server events (private fork, docs/design/online-server.md §26.32): rules the server runs
//! on its own clock. The first kind is a **dungeon door** that opens on a schedule: the
//! owner asked (2026-12-06) for a dungeon whose door opens every so often, with warnings in
//! every player's chat before it opens and closes, its guards and loot made anew at each
//! opening.
//!
//! The rules are in a file of their own (server.toml's `events`, `--events <file>`; the
//! template `tools/online/events.toml`), TOML, one `[name]` table an event:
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
//!   `say-close-warn`, `say-close`, `say-moved`; `{name}` and `{minutes}` are filled in).
//!
//! **Shut** is a lock only a key opens (level 255, no key) on the door outside, in the
//! server's world and so on every player's (the lock is replicated). The server's checks
//! refuse such a door without its key (`checks`, §26.20) and a player's game does not open
//! it for anyone either (`fnv_sim::World::activate`: `unlock = doors` leaves key-only
//! locks shut). The door inside gets a lock of its own, open, so it never shares the
//! outside one: the way out is never shut. **Open** is that lock opened; the door's
//! respawn clock (an authored lock) does not run while the event holds it.
//!
//! The times are real time from the server's start (not saved: a restart starts the
//! schedule again, the door shut until `first`). Commands: `events` (each event, its
//! state and when it next changes), `event open|close <name>` (now, for a check).
//!
//! Log: `event: ...`.

use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net::Place;
use nvf_net::repl::{self, chat_channel, Chat};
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

/// One event as the file gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub name: String,
    pub door: String,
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
            // `warn` and `close-warn` may be arrays of minutes.
            let value = match (key.as_str(), val) {
                ("warn" | "close-warn", Val::Many(v)) => v.join(" "),
                _ => val.one(key).map_err(at)?.trim().to_string(),
            };
            let value = value.as_str();
            match key.as_str() {
                "door" => r.door = value.to_string(),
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
        if r.door.is_empty() {
            return Err(format!("event [{}]: no door", r.name));
        }
        if r.open >= r.every {
            return Err(format!("event [{}]: open ({} min) must be less than every ({} min)", r.name, r.open, r.every));
        }
    }
    Ok(rules)
}

static RULES: OnceLock<Vec<Rule>> = OnceLock::new();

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
    let _ = RULES.set(rules);
    Ok(n)
}

/// What the operator asked for (`event open|close <name>`), taken by the next round.
static ASKED: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());
/// Each event's state in words, for `events`.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Each event's name and whether it is open, for the scripts (§26.63).
static STATES: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// Each event's name and whether it is open (the scripts' `nvf.events.list`).
pub(in crate::online) fn states() -> Vec<(String, bool)> {
    STATES.lock().map(|s| s.clone()).unwrap_or_default()
}

/// `event open|close <name>` (admin): `Err` when no event has that name.
pub(in crate::online) fn ask(name: &str, open: bool) -> Result<String, String> {
    let rule = RULES.get().into_iter().flatten().find(|r| r.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no event {name:?} (events lists them)"))?;
    ASKED.lock().map_err(|_| "busy")?.push((rule.name.clone(), open));
    Ok(format!("event {}: {} at the next round", rule.name, if open { "opens" } else { "closes" }))
}

/// `events` (admin).
pub(in crate::online) fn shown() -> Vec<String> {
    let s = SHOWN.lock().map(|s| s.clone()).unwrap_or_default();
    if s.is_empty() {
        let n = RULES.get().map_or(0, Vec::len);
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
    /// Open, shutting at this time; the next opening after.
    Open { shuts: f32, next: f32 },
}

struct Running {
    rule: Rule,
    found: Option<Found>,
    phase: Phase,
    /// The warnings already said for this phase (their minutes).
    said: Vec<f32>,
}

/// The events' state (each frame on a server).
#[derive(Resource, Default)]
pub struct Events {
    running: Option<Vec<Running>>,
    last: f32,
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

/// The door outside shut (a key-only lock with no key) or open; the door inside always a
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
        if let Ok(s) = world.get(f.door) {
            s.lock = Some(fnv_sim::world::LockState { level: fnv_sim::world::KEY_ONLY_LEVEL, key: None, locked: true });
        }
        let _ = world.lock(f.door, Some(fnv_sim::world::KEY_ONLY_LEVEL));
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
    let now = time.elapsed_secs();
    if now - ev.last < EVERY {
        return;
    }
    ev.last = now;
    let Some(rules) = RULES.get().filter(|r| !r.is_empty()) else { return };
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let online_state = &mut *online_state;
    // Started once the world is there: each door found and shut.
    if ev.running.is_none() {
        let mut list = Vec::new();
        for rule in rules {
            let found = match nvf_play::script::with_world(rt, sim, |rt| find(&rt.game, rule)) {
                Ok(f) => {
                    set_door(&mut sim.world, &f, false);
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
                    Some(f)
                }
                Err(e) => {
                    error!("event: {}: {e}; the event does not run", rule.name);
                    None
                }
            };
            list.push(Running { rule: rule.clone(), found, phase: Phase::Shut { opens: now + rule.first * 60.0 }, said: Vec::new() });
        }
        ev.running = Some(list);
    }
    let asked: Vec<(String, bool)> = ASKED.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    let Some(running) = ev.running.as_mut() else { return };
    let mut shown = Vec::new();
    let mut states = Vec::new();
    for run in running.iter_mut() {
        let Some(f) = run.found.clone() else {
            shown.push(format!("{}: not running (its door or cell was not found; see the log)", run.rule.name));
            continue;
        };
        let rule = &run.rule;
        for (name, open) in asked.iter().filter(|(n, _)| *n == rule.name) {
            run.phase = match (run.phase, *open) {
                (Phase::Shut { .. }, true) => Phase::Shut { opens: now },
                (Phase::Open { next, .. }, false) => Phase::Open { shuts: now, next },
                (p, _) => {
                    info!("event: {name}: already {}", if *open { "open" } else { "shut" });
                    p
                }
            };
        }
        match run.phase {
            Phase::Shut { opens } => {
                if let Some(&m) = rule.warn.iter().rev().find(|&&m| now + SLACK >= opens - m * 60.0 && now < opens && !run.said.contains(&m)) {
                    // Only the nearest warning due is said (a late start skips the larger ones).
                    run.said.extend(rule.warn.iter().filter(|&&w| w >= m));
                    announce(online_state, &words(&rule.say_warn, &f.title, left(opens, now).ceil().max(1.0).min(m)));
                }
                if now >= opens {
                    // Nobody stands inside while it is made anew.
                    move_out(online_state, vet, &sessions, &f, &words(&rule.say_moved, &f.title, 0.0), now);
                    if rule.reset {
                        // The dungeon made anew and its loot given in one lending of the
                        // world to the scripts (stage 5); the database told after.
                        let (done, filled) = nvf_play::script::with_world(rt, sim, |rt| {
                            let done = rt.game.reset_dungeon(f.cell);
                            (done, fill_loot(&mut rt.game, &f, &mut ev_rng()))
                        });
                        if let Some(store) = chars.characters.store() {
                            for r in done.kept() {
                                store.forget_items(nvf_store::OWNER_CONTAINER, &crate::online::stash::owner(r.0));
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
                    set_door(&mut sim.world, &f, true);
                    run.phase = Phase::Open { shuts: now + rule.open * 60.0, next: opens.max(now - rule.every * 60.0) + rule.every * 60.0 };
                    run.said.clear();
                    announce(online_state, &words(&rule.say_open, &f.title, rule.open));
                    info!("event: {} open: door {} unlocked", f.title, f.door);
                    super::scripting::emit(nvf_lua::Event::EventOpen { name: rule.name.clone() });
                }
            }
            Phase::Open { shuts, next } => {
                world_hold(&mut sim.world, &f);
                if let Some(&m) = rule.close_warn.iter().rev().find(|&&m| now + SLACK >= shuts - m * 60.0 && now < shuts && !run.said.contains(&m)) {
                    run.said.extend(rule.close_warn.iter().filter(|&&w| w >= m));
                    announce(online_state, &words(&rule.say_close_warn, &f.title, left(shuts, now).ceil().max(1.0).min(m)));
                }
                if now >= shuts {
                    set_door(&mut sim.world, &f, false);
                    let moved = if rule.on_close == OnClose::Out { move_out(online_state, vet, &sessions, &f, &words(&rule.say_moved, &f.title, 0.0), now) } else { 0 };
                    run.phase = Phase::Shut { opens: next.max(now + 1.0) };
                    run.said.clear();
                    announce(online_state, &words(&rule.say_close, &f.title, 0.0));
                    info!("event: {} shut: door {} locked, {moved} players moved out, {} still inside", f.title, f.door, inside(online_state, f.cell).len());
                    super::scripting::emit(nvf_lua::Event::EventClose { name: rule.name.clone() });
                }
            }
        }
        let inside_now = inside(online_state, f.cell).len();
        states.push((rule.name.clone(), matches!(run.phase, Phase::Open { .. })));
        shown.push(match run.phase {
            Phase::Shut { opens } => format!("{} ({}): shut, opens in {:.1} min; {inside_now} players inside", rule.name, f.title, left(opens, now)),
            Phase::Open { shuts, .. } => format!("{} ({}): open, shuts in {:.1} min; {inside_now} players inside", rule.name, f.title, left(shuts, now)),
        });
    }
    if let Ok(mut s) = SHOWN.lock() {
        *s = shown;
    }
    if let Ok(mut s) = STATES.lock() {
        *s = states;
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
        assert!(parse("[a]\ncell = 'c'\n").is_err());
        assert!(parse("[a]\ndoor = 'd'\nevery = 10\nopen = 10\n").is_err());
        assert!(parse("[a]\ndoor = 'd'\nbogus = 1\n").is_err());
        assert!(parse("[a]\ndoor = 'd'\n[A]\ndoor = 'e'\n").is_err());
    }

    #[test]
    fn the_words_fill_in_name_and_minutes() {
        assert_eq!(words("{name} opens in {minutes} min.", "The bunker", 5.0), "The bunker opens in 5 min.");
        assert_eq!(words("{minutes}", "x", 1.5), "1.5");
    }
}
