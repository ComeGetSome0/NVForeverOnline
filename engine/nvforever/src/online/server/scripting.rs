//! An online server's Lua scripts, on the server (docs/design/online-server.md §26.63; the
//! host, its sandbox and limits: the `nvf-lua` crate). The server owner's packages in the
//! scripts' folder (server.toml's `scripts`) run here, on the server only: no client gets
//! or runs a script, and the protocol carries none.
//!
//! - **Where in the frame** ([`scripts_server`], after `Simulate`, before `Commit`): the
//!   players' joins, readiness, leaving, cells, levels and XP are read off the server's own
//!   tables; the events other systems noted ([`emit`]: chat lines, commands, kills, deaths,
//!   item operations, server events, quest starts, window buttons) are handed over; the
//!   frame's [`nvf_lua::View`] is made when a script will run (and a few times a second
//!   while a package hooks something); the scripts run within their budget; then the
//!   actions they asked for are made, each the way a player's or the operator's own is:
//!   items through the operations (`server::ops`, kind `script:<package>`, in the journal
//!   and the database), a kick through the sessions, a move through `life` (and the
//!   authority's expected arrival), the chat's and notices' own ways, console lines on the
//!   server's game. Everything a script did reaches the players by the replication as
//!   anything else does, and is kept by the same snapshots.
//! - **Hooks** (`chat_filter`, `can_login`, `can_damage`, `damage`, `xp_reward`,
//!   `barter_price`, `can_take`, `can_capture`, `can_travel`, `travel_price`) are asked in the middle of the system they belong to
//!   ([`Scripts::hook`]): those systems hold [`Scripts`] (it is not `Send`: they run on the
//!   main thread).
//! - **Zones** (`nvf.zones.add`, §26.298): found as a safe zone is ([`super::zones`]), and
//!   who stands in each is looked at twice a second at least while there are any.
//! - **Exchanges** (`nvf.exchange`, §26.298): what players carry, bank accounts and the
//!   package's rows are one operation; a faction's treasury, which is no holder of it, is
//!   asked first and moved right after it, in the same frame.
//! - **Quest rules** (`nvf.quests.rule`): set on the server's game each frame
//!   (`fnv_game::quest_rules`), with the players' characters and the real time; a start a
//!   rule refused is told to its player; the starts' times are kept in the store (package
//!   [`QUEST_STORE`]).
//! - **The console** (`lua list`, `lua reload <package>`, `lua off <package>`, `lua run
//!   <package> <code>`; a script's own command by its name) and `lua_ms` in the status line.
//!
//! Log: `lua: ...`, `lua[<package>]: ...`.

use crate::online::{OnlineState, Sessions};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_lua::{Action, Answer, Event, Hook, Target, Who};
use nvf_net::repl::{self, chat_channel, Chat};
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// The scripts' settings (server.toml: `scripts`, `lua-*`).
#[derive(Clone, Debug)]
pub struct Settings {
    pub dir: std::path::PathBuf,
    pub limits: nvf_lua::Limits,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();
/// Scripts are running: other systems note their events ([`emit`]).
static ON: AtomicBool = AtomicBool::new(false);
/// Events noted by other systems, for the next frame of the scripts.
static INBOX: Mutex<Vec<Event>> = Mutex::new(Vec::new());
/// The console's `lua` lines and the script commands typed there.
static CONSOLE: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The scripts' commands (name, admin only, help, package), for the chat and the console.
static COMMANDS: Mutex<Vec<(String, bool, String, String)>> = Mutex::new(Vec::new());
/// The terminals the scripts named (`nvf.world.terminal`): reference, (the name the script
/// gave it, its package). The bank's terminals' system (`server::terminals`) tells the
/// players' games of them and sends their uses back as `activate`.
static TERMINALS: Mutex<BTreeMap<u32, (String, String)>> = Mutex::new(BTreeMap::new());
/// What the players say they activated by hand (`server::terminals`), for the packages that
/// hear of it ([`uses`]).
static PENDING_USES: Mutex<Vec<(SessionId, u32)>> = Mutex::new(Vec::new());
/// The scripts' time in the last status line's second: most in a frame, on average (ms).
static LAST_MS: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));

/// The server stops (`false`) or restarts (`true`): asked by the console this frame.
static STOPPING: Mutex<Option<bool>> = Mutex::new(None);

/// The console's `stop` or `restart` (`admin`, earlier in the same frame): the scripts hear
/// `server_stop` this frame, and their store's writes go to the database before the end.
pub(in crate::online) fn stopping(restart: bool) {
    if let Ok(mut s) = STOPPING.lock() {
        *s = Some(restart);
    }
}

/// The package name the quest rules' start times are kept under in the store.
pub const QUEST_STORE: &str = "_quests";
/// How often the view is made while only hooks need it (seconds).
const VIEW_EVERY: f32 = 0.25;
/// How often a talking player's gated topics are asked again (seconds).
const GATES_EVERY: f32 = 0.25;

/// Set the scripts' folder and limits (main, at the server's start). `None`: no scripts.
pub fn set_settings(dir: Option<std::path::PathBuf>, budget_ms: f64, call_ms: f64, hook_ms: f64, memory_mb: u32) -> Result<(), String> {
    let Some(dir) = dir else { return Ok(()) };
    let ms = |v: f64, what: &str| -> Result<std::time::Duration, String> {
        if v.is_finite() && v > 0.0 && v <= 10_000.0 {
            Ok(std::time::Duration::from_secs_f64(v / 1000.0))
        } else {
            Err(format!("{what}: milliseconds above 0"))
        }
    };
    let limits = nvf_lua::Limits { budget: ms(budget_ms, "lua-budget-ms")?, call: ms(call_ms, "lua-call-ms")?, hook: ms(hook_ms, "lua-hook-ms")?, memory: (memory_mb.clamp(1, 4096) as usize) << 20, ..nvf_lua::Limits::default() };
    let _ = SETTINGS.set(Settings { dir, limits });
    Ok(())
}

/// Whether scripts run (other systems note events only then).
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Note an event for the scripts (module notes).
pub fn emit(e: Event) {
    if on() {
        if let Ok(mut q) = INBOX.lock() {
            q.push(e);
        }
    }
}

/// Player `s` says it activated `reference` by hand (`Term::Used`, §26.303).
pub(in crate::online) fn used(s: SessionId, reference: u32) {
    if on() {
        if let Ok(mut q) = PENDING_USES.lock() {
            q.push((s, reference));
        }
    }
}

/// A console line for the scripts (`lua ...`, or a script's command): the answers are the
/// console's replies, next frame.
pub(in crate::online) fn console(line: &str) {
    if SETTINGS.get().is_none() {
        reply("no scripts (server.toml's scripts names no folder)");
        return;
    }
    if !on() {
        reply("the scripts start once the world is up: asked again then");
    }
    if let Ok(mut q) = CONSOLE.lock() {
        q.push(line.to_string());
    }
}

/// A script's command of that name: admin only, its package.
pub(in crate::online) fn command(name: &str) -> Option<(bool, String)> {
    let name = name.to_ascii_lowercase();
    COMMANDS.lock().ok()?.iter().find(|c| c.0 == name).map(|c| (c.1, c.3.clone()))
}

/// The scripts' commands, for `help` and the chat's list: name, help.
pub(in crate::online) fn commands() -> Vec<(String, bool, String)> {
    COMMANDS.lock().map(|c| c.iter().map(|c| (c.0.clone(), c.1, c.2.clone())).collect()).unwrap_or_default()
}

/// The scripts' terminals (module notes of [`TERMINALS`]).
pub(in crate::online) fn terminals() -> BTreeMap<u32, (String, String)> {
    TERMINALS.lock().map(|t| t.clone()).unwrap_or_default()
}

/// For the status line: the scripts' milliseconds (most in a frame, average) of the last
/// second; none when no scripts run.
pub(in crate::online) fn status_ms() -> Option<(f64, f64)> {
    on().then(|| LAST_MS.lock().map(|l| *l).unwrap_or_default())
}

fn session_of(key: u64) -> SessionId {
    SessionId::new((key & 0xFF) as u8, (key >> 8) as u32)
}

/// Who session `s` is, for an event.
pub(in crate::online) fn who(online_state: &OnlineState, sessions: &Sessions, s: SessionId) -> Who {
    who_in(&online_state.peers, sessions, s)
}

/// [`who`], from the players' table alone.
pub(in crate::online) fn who_in(peers: &crate::online::Peers, sessions: &Sessions, s: SessionId) -> Who {
    let e = sessions.get(s);
    let name = peers.of(s).map(|p| p.name.clone()).filter(|n| !n.is_empty()).or_else(|| e.and_then(|e| e.name.clone())).unwrap_or_else(|| format!("player {}", s.slot()));
    let character = e.and_then(|e| e.character.as_ref().map(|c| c.as_str().to_string())).unwrap_or_else(|| name.clone());
    Who { session: s.key(), id: sessions.public(s).unwrap_or(0), character, name }
}

/// Who the character `public` is, here or away (away: its number and name alone).
fn who_of(online_state: &OnlineState, sessions: &Sessions, chars: &crate::online::ServerCharacters, public: u32) -> Who {
    match sessions.by_public(public) {
        Some(s) => who(online_state, sessions, s),
        None => Who { session: 0, id: public, character: String::new(), name: chars.characters.banks.name_of(public) },
    }
}

/// Player `s` died: by the hand of the player who last hurt it, if one did (`combat_lock`).
pub(in crate::online) fn death(online_state: &OnlineState, sessions: &Sessions, s: SessionId) {
    if on() {
        let killer = super::combat_lock::foe(s).filter(|k| *k != s).map(|k| who(online_state, sessions, k));
        emit(Event::Death { who: who(online_state, sessions, s), killer });
    }
}

/// A house changed hands (`housing`): its owner's number, its short name, how.
pub(in crate::online) fn house(change: nvf_lua::HouseChange, owner: u32, house: &str, why: &str) {
    if on() {
        if let Ok(mut q) = PENDING_HOUSES.lock() {
            q.push((change, owner, house.to_string(), why.to_string()));
        }
    }
}

type House = (nvf_lua::HouseChange, u32, String, String);

static PENDING_HOUSES: Mutex<Vec<House>> = Mutex::new(Vec::new());

/// Player `who` staked at a game or was paid by it (`wagers`), `staked` up at it before.
pub(in crate::online) fn casino(who: Who, w: &repl::Wager, staked: i64) {
    if on() {
        if let Ok(mut q) = PENDING_BETS.lock() {
            q.push((who, w.clone(), staked));
        }
    }
}

static PENDING_BETS: Mutex<Vec<(Who, repl::Wager, i64)>> = Mutex::new(Vec::new());

/// An item operation made on player `s` (`server::ops`): `lines` form, count (below 0 out of
/// it). Its Editor IDs are found when the scripts take it.
pub(in crate::online) fn item_op(s: SessionId, kind: &str, lines: Vec<(u32, i64)>) {
    if let Ok(mut q) = PENDING_OPS.lock() {
        q.push((s, kind.to_string(), lines));
    }
}

/// The `xp_reward` hook (`online::progress`): the XP player `who` gets (`why`: "kill",
/// "reward").
pub(in crate::online) fn xp_hook(scripts: &mut Scripts, who: Who, xp: u32, why: &str) -> u32 {
    if !scripts.hooks("xp_reward") {
        return xp;
    }
    match scripts.hook(&Hook::XpReward { who, amount: f64::from(xp), why: why.into() }) {
        Some(Answer::Number(n)) if n.is_finite() => n.clamp(0.0, 1.0e6).round() as u32,
        _ => xp,
    }
}

/// A player killed an NPC or a creature (`online::progress`): reference, base.
pub(in crate::online) fn kill(killer: Option<SessionId>, reference: u32, base: u32) {
    if on() {
        if let Ok(mut q) = PENDING_KILLS.lock() {
            q.push((killer, reference, base));
        }
    }
}

static PENDING_KILLS: Mutex<Vec<(Option<SessionId>, u32, u32)>> = Mutex::new(Vec::new());

/// An item operation on a player: its session, kind, lines (form, count).
type ItemOp = (SessionId, String, Vec<(u32, i64)>);

static PENDING_OPS: Mutex<Vec<ItemOp>> = Mutex::new(Vec::new());

/// What the scripts last saw of a player (for its events).
#[derive(Default, Clone)]
struct Seen {
    who: Option<Who>,
    ready: bool,
    cell: Option<String>,
    level: Option<u32>,
    xp: Option<f64>,
    faction: Option<String>,
}

/// The packages' zones on the server (module notes).
#[derive(Default)]
struct ZonesFound {
    /// As the packages last named them, and those found.
    named: Vec<(String, String, nvf_lua::ZoneAt)>,
    found: BTreeMap<(String, String), super::zones::Shape>,
    /// When they were last looked for.
    at: f32,
    /// Who was in each at the last view.
    inside: BTreeMap<(String, String), BTreeSet<u64>>,
}

/// Real seconds after which the zones not found, and those at a point of the quest editor's
/// (it may have been moved), are looked for again.
const ZONES_AGAIN: f32 = 5.0;
/// Real seconds between looks at who is in the zones, at most.
const ZONES_EVERY: f32 = 0.5;

/// The things whose use the packages hear of (`nvf.world.use`): as last named (name,
/// package), and by reference who hears of it by which name.
#[derive(Default)]
struct UsesHeard {
    named: Vec<(String, String)>,
    by: BTreeMap<u32, Vec<(String, String)>>,
    /// Who used one lately, and when: what the use asks for reads their skills (`view`).
    lately: Vec<(SessionId, f32)>,
}

/// Seconds a player's skills stay in the view after a thing was used: the event may wait
/// for a later frame's turn.
const USED_LATELY: f32 = 5.0;

/// The scripts on the server (module notes): a non-`Send` resource.
#[derive(Default)]
pub struct Scripts {
    host: Option<nvf_lua::Host>,
    tried: bool,
    frame: u64,
    seen: BTreeMap<SessionId, Seen>,
    last_view: f32,
    last_status: f32,
    /// The quest rules last set on the game, and the starts' times kept.
    rules_set: Vec<nvf_lua::QuestRule>,
    /// The topics last set on the game (`nvf.dialogue.gate`, `on`): the names as the host
    /// gave them, the gated ones found in the load order, and when each talking player's
    /// gates were last asked, and about whom.
    topics_set: (Vec<String>, Vec<String>),
    gated: Vec<(FormId, String)>,
    gates_asked: BTreeMap<FormId, (FormId, f32)>,
    /// The players with a window open: package, window id.
    windows: BTreeMap<(SessionId, String), String>,
    /// The terminals the packages named, as last resolved.
    terminals_named: Vec<(String, String)>,
    uses: UsesHeard,
    /// The ways between two watched references, as first reckoned: both are placed, and
    /// the doors between them are the data's.
    ways: BTreeMap<(String, String), Option<f32>>,
    /// The routes of those the packages spawned (`nvf.world.manner`).
    beats: super::beats::Beats,
    /// The containers they keep stocked (`nvf.world.stock`).
    stocks: super::stocks::Stocks,
    zones: ZonesFound,
    /// The Editor IDs of the data's items (`nvf.world.has_item`), read once: the load order
    /// stands for the server's whole run.
    items: Option<std::sync::Arc<std::collections::BTreeSet<String>>>,
}

impl Scripts {
    /// Ask the scripts' hooks (module notes); `None`: nobody hooks it.
    pub fn hook(&mut self, h: &Hook) -> Option<Answer> {
        let host = self.host.as_mut()?;
        if !host.hooks(h.name()) {
            return None;
        }
        let a = host.hook(h);
        for l in host.take_log() {
            log_line(&l);
        }
        a
    }

    /// Whether a hook is asked at all (to save making its arguments).
    pub fn hooks(&self, name: &str) -> bool {
        self.host.as_ref().is_some_and(|h| h.hooks(name))
    }
}

fn log_line(l: &nvf_lua::LogLine) {
    if l.warn {
        warn!("{}", l.text);
    } else {
        info!("{}", l.text);
    }
}

/// A form's Editor ID (its id in hex when it has none).
fn edid(game: &fnv_game::Game<'_>, f: FormId) -> String {
    game.data.edid_of.get(&f).cloned().unwrap_or_else(|| format!("{:08X}", f.0))
}

/// The name an actor or a thing is shown by, for a script: the reference's while `sim` has
/// it (a levelled creature is called by what it is made of), else its base's; its Editor ID
/// when it has none.
fn shown(sim: Option<&nvf_play::sim::SimState>, game: &fnv_game::Game<'_>, reference: u32, base: FormId) -> String {
    let named = sim.and_then(|s| s.ref_shown_name(Some(game), reference)).map(str::to_string);
    named.or_else(|| game.data.full_names.get(&base).filter(|n| !n.is_empty()).cloned()).unwrap_or_else(|| edid(game, base))
}

/// A form named by Editor ID, hex id, or its plugin and its number there
/// (`FalloutNV.esm:104C0F`: most placed things have no Editor ID, and a hex id is another
/// one in another load order).
fn form(game: &fnv_game::Game<'_>, name: &str) -> Option<FormId> {
    if let Some((plugin, hex)) = name.rsplit_once(':') {
        let i = game.data.load_order.iter().position(|p| p.eq_ignore_ascii_case(plugin.trim()))?;
        let low = u32::from_str_radix(hex.trim(), 16).ok().filter(|f| *f <= 0xFF_FFFF)?;
        return Some(FormId((i as u32) << 24 | low));
    }
    let hex = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")).or((name.len() == 8).then_some(name));
    if let Some(id) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
        return Some(FormId(id));
    }
    game.data.by_edid(name)
}

/// A player's place: its cell's Editor ID (outside: the cell's, else the worldspace's with
/// the square), its name, its id, whether inside.
fn place_of(sim: &nvf_play::sim::SimState, game: &fnv_game::Game<'_>, s: &nvf_net::net::PlayerState) -> (String, String, u32, bool) {
    place_at(sim, game, s.place, s.feet)
}

/// [`place_of`], for any place and feet.
fn place_at(sim: &nvf_play::sim::SimState, game: &fnv_game::Game<'_>, place: nvf_net::net::Place, feet: [f32; 3]) -> (String, String, u32, bool) {
    match place {
        nvf_net::net::Place::Interior(c) => (edid(game, FormId(c)), game.data.name(FormId(c)), c, true),
        nvf_net::net::Place::Exterior(w) => {
            let sq = fnv_world::cell_of(feet[0], feet[1]);
            let cell = sim.world.placed.world_grid.get(&FormId(w)).and_then(|g| g.get(&sq)).copied();
            let named = cell.and_then(|c| game.data.edid_of.get(&c).cloned());
            let e = named.unwrap_or_else(|| format!("{} {},{}", edid(game, FormId(w)), sq.0, sq.1));
            (e, game.data.name(FormId(w)), cell.map_or(0, |c| c.0), false)
        }
    }
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn scripts_server(
    time: Res<Time<Real>>,
    mut scripts: NonSendMut<Scripts>,
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    mut sessions: ResMut<Sessions>,
    mut vet: ResMut<crate::online::ServerChecks>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut factions: Option<ResMut<super::factions::Factions>>,
    play: Option<Res<nvf_play::PlayWorld>>,
) {
    let scripts = &mut *scripts;
    let online_state = &mut *online_state;
    let chars = &mut *chars;
    let now = time.elapsed_secs();
    scripts.frame += 1;
    // The windows' presses, taken every frame (nobody's when no script runs).
    let presses = std::mem::take(&mut online_state.repl.window_in);
    // Started once the database has been read (the stores) and the world is up.
    if !scripts.tried {
        let Some(set) = SETTINGS.get() else {
            scripts.tried = true;
            return;
        };
        if !chars.characters.store_opened() || sim.is_none() || script.as_ref().and_then(|s| s.rt.as_ref()).is_none() {
            return;
        }
        scripts.tried = true;
        let mut host = nvf_lua::Host::new(set.dir.clone(), set.limits);
        host.load_store(chars.characters.take_script_rows());
        let loaded = host.load_all();
        info!(
            "lua: {} script packages loaded from {} ({}); budget {:.1} ms a frame, {:.1} ms a call, {:.2} ms a hook, {} MB a package",
            loaded.len(),
            set.dir.display(),
            if loaded.is_empty() { "none".into() } else { loaded.join(", ") },
            set.limits.budget.as_secs_f64() * 1000.0,
            set.limits.call.as_secs_f64() * 1000.0,
            set.limits.hook.as_secs_f64() * 1000.0,
            set.limits.memory >> 20
        );
        host.emit(Event::ServerStart);
        ON.store(true, Ordering::Relaxed);
        scripts.host = Some(host);
    }
    let Some(host) = scripts.host.as_mut() else { return };
    let real = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let clock = nvf_lua::Clock { real, uptime: f64::from(now), frame: scripts.frame };
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };

    // The console's lines.
    let lines: Vec<String> = CONSOLE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for line in lines {
        console_line(host, &line);
    }

    // Who joined, plays, left (module notes).
    let live: Vec<SessionId> = sessions.iter().filter(|e| e.closing.is_none() && e.name.is_some()).map(|e| e.id).collect();
    let live_set: BTreeSet<SessionId> = live.iter().copied().collect();
    for (s, seen) in std::mem::take(&mut scripts.seen) {
        if live_set.contains(&s) {
            scripts.seen.insert(s, seen);
        } else if let Some(w) = seen.who {
            host.forget(s.key());
            scripts.windows.retain(|(p, _), _| *p != s);
            let why = sessions.get(s).and_then(|e| e.closing.as_ref()).map_or_else(|| "left".to_string(), |c| c.to_string());
            host.emit(Event::PlayerLeave { who: w, why });
        }
    }
    for &s in &live {
        let w = who(online_state, &sessions, s);
        let seen = scripts.seen.entry(s).or_default();
        if seen.who.is_none() {
            seen.who = Some(w.clone());
            host.emit(Event::PlayerJoin { who: w.clone() });
        }
        let playing = sessions.phase(s) == Some(nvf_net::sessions::Phase::Playing) && online_state.peers.stand_in(s).is_some() && chars.characters.on_stand_in(s);
        if playing && !seen.ready {
            seen.ready = true;
            seen.who = Some(w.clone());
            host.emit(Event::PlayerReady { who: w });
        }
    }

    // The buttons the players pressed on the scripts' windows.
    for (id, m) in presses {
        let nvf_net::repl::Window::Press { id: window, button, selected, input } = m else { continue };
        let Some(s) = sessions.if_live(id) else { continue };
        let w = who(online_state, &sessions, s);
        pressed(&mut scripts.windows, host, w, s, window, button, selected, input);
    }
    // What the other systems noted.
    let noted: Vec<Event> = INBOX.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for e in noted {
        host.emit(e);
    }
    let ops: Vec<ItemOp> = PENDING_OPS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (s, kind, lines) in ops {
        let lines = lines.into_iter().map(|(f, n)| (edid(&rt.game, FormId(f)), n)).collect();
        host.emit(Event::ItemOp { who: who(online_state, &sessions, s), kind, lines });
    }

    let kills: Vec<(Option<SessionId>, u32, u32)> = PENDING_KILLS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (k, r, b) in kills {
        let base = if b != 0 { FormId(b) } else { rt.game.world.placed.get(FormId(r)).map_or(FormId(0), |p| p.base) };
        let victim = nvf_lua::Victim { reference: r, base: base.0, edid: edid(&rt.game, base), name: shown(Some(sim), &rt.game, r, base) };
        host.emit(Event::Kill { killer: k.map(|s| who(online_state, &sessions, s)), victim });
    }
    let houses: Vec<House> = PENDING_HOUSES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (change, owner, house, why) in houses {
        host.emit(Event::House { change, who: who_of(online_state, &sessions, chars, owner), house, why });
    }
    let bets: Vec<(Who, repl::Wager, i64)> = PENDING_BETS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (who, w, staked) in bets {
        let against = match w.payer {
            0 => "casino",
            1 => "house",
            2 => "npc",
            _ => "players",
        };
        let place = if matches!(w.payer, 0 | 2) { edid(&rt.game, FormId(w.place)) } else { String::new() };
        let game = nvf_play::online::minigames::tables::game::word(w.game);
        let change = i64::from(w.change);
        let bet = nvf_lua::Bet { game: game.trim_start_matches("the ").to_string(), against: against.into(), item: edid(&rt.game, FormId(w.item)), stake: if change < 0 { -change } else { staked }, place };
        host.emit(Event::Casino { who, bet, won: (change > 0).then_some(change) });
    }
    uses(host, &mut scripts.uses, online_state, &sessions, sim, rt, now);
    // Quest rules on the game, and what came of them.
    quests(host, &mut scripts.rules_set, online_state, &sessions, rt, real);

    // The topics the scripts gate and hear, on the game, and what came of them.
    let gating = topics(host, TopicsKept { set: &mut scripts.topics_set, gated: &mut scripts.gated, asked: &mut scripts.gates_asked }, online_state, &sessions, rt, now);

    // The view, when a script will run (or a hook may) (module notes).
    let game_hour = sim.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR).and_then(|(id, _)| sim.world.global(id).ok()).unwrap_or(0.0);
    let hooked = gating || nvf_lua::HOOKS.iter().any(|h| host.hooks(h));
    if host.wants(&clock, game_hour) || (hooked && now - scripts.last_view >= VIEW_EVERY) || now - scripts.last_view >= if scripts.zones.named.is_empty() { 1.0 } else { ZONES_EVERY } {
        scripts.last_view = now;
        let mut view = view(online_state, &sessions, chars, factions.as_deref(), sim, rt, (game_hour, &scripts.uses.lately));
        view.characters = chars.characters.banks.names_shared();
        view.items = scripts.items.get_or_insert_with(|| std::sync::Arc::new(rt.game.data.edid_of.iter().filter(|(f, _)| sim.forms.item(**f).is_some()).map(|(_, e)| e.to_lowercase()).collect())).clone();
        if host.permitted("bank") {
            view.balances = chars.characters.banks.accounts().filter(|a| a.1 != 0 && chars.characters.banks.known(a.0)).collect();
        }
        // The tagged spawns that live (`nvf.world.alive`): in the world, not taken away,
        // not dead.
        for (package, tag, refs) in host.spawns() {
            let alive = refs.iter().filter(|r| sim.world.peek(FormId(**r)).is_some_and(|s| !s.deleted()) && !rt.game.is_dead(FormId(**r))).count();
            view.tagged.insert((package, tag), alive as u32);
        }
        watched(host, &mut scripts.ways, sim, rt, &mut view);
        for (who, package, zone, inside) in zones(host, &mut scripts.zones, online_state, &sessions, sim, rt, play.as_deref().map(|p| &p.0), now, &mut view) {
            host.emit(Event::Zone { who, package, zone, inside });
        }
        // Cells, levels and XP that changed since the last view.
        for p in &view.players {
            let s = session_of(p.session);
            let Some(seen) = scripts.seen.get_mut(&s).filter(|s| s.ready) else { continue };
            let w = Who { session: p.session, id: p.id, character: p.character.clone(), name: p.name.clone() };
            if !p.cell.is_empty() && seen.cell.as_deref() != Some(p.cell.as_str()) {
                let from = seen.cell.replace(p.cell.clone()).unwrap_or_default();
                host.emit(Event::CellEnter { who: w.clone(), cell: p.cell.clone(), from });
            }
            if let Some(was) = seen.level.replace(p.level) {
                if p.level > was {
                    host.emit(Event::LevelUp { who: w.clone(), level: p.level });
                }
            }
            if let Some(was) = seen.faction.replace(p.faction.clone()).filter(|was| *was != p.faction) {
                let named = |f: &str| Some(f.to_string()).filter(|f| !f.is_empty());
                host.emit(Event::FactionChange { who: w.clone(), faction: named(&p.faction), from: named(&was) });
            }
            if let Some(was) = seen.xp.replace(p.xp) {
                if p.xp > was {
                    host.emit(Event::Xp { who: w, amount: p.xp - was });
                }
            }
        }
        host.set_view(view);
    }

    if let Some(restart) = STOPPING.lock().ok().and_then(|mut s| s.take()) {
        host.emit(Event::ServerStop { restart });
    }
    host.tick(clock, game_hour);

    // The actions asked (module notes).
    for (package, id, a) in host.take_actions() {
        // A tag's spawns are the host's to keep: those a tagged spawn made, those a
        // despawn takes away.
        let r = match &a {
            Action::Despawn { tag } => {
                let refs = host.take_spawns(&package, tag);
                let gone = despawn(sim, rt, &refs);
                info!("lua[{package}]: despawn {tag:?}: {gone} of {} references taken away", refs.len());
                Ok(())
            }
            Action::Manner { tag, manner } => {
                let spots = manner.route.iter().map(|t| super::beats::post(rt, spot_of(online_state, rt, t)?)).collect::<Result<Vec<_>, String>>();
                spots.and_then(|spots| {
                    let refs: Vec<u32> = host.spawns().into_iter().filter(|(p, t, _)| *p == package && t == tag).flat_map(|(_, _, r)| r).collect();
                    if refs.is_empty() {
                        return Err(format!("no spawns with the tag {tag:?}"));
                    }
                    for r in refs {
                        super::beats::set(&mut scripts.beats, sim, rt, FormId(r), manner, &spots);
                    }
                    Ok(())
                })
            }
            Action::Stock { tag, preset, minutes, fresh } => {
                let refs: Vec<u32> = host.spawns().into_iter().filter(|(p, t, _)| *p == package && t == tag).flat_map(|(_, _, r)| r).collect();
                match super::stocks::set(&mut scripts.stocks, host, sim, &package, &refs, preset, *minutes, *fresh, real) {
                    0 => Err(format!("no container with the tag {tag:?}")),
                    _ => Ok(()),
                }
            }
            Action::Spawn { tag: Some(tag), .. } => {
                let from = sim.world.next_created();
                let r = act(online_state, chars, &mut persist, &mut sessions, &mut vet, sim, rt, &package, &a, &mut scripts.windows, now);
                // Below the counter too: the tables of the minigames have fixed numbers above
                // it (`fnv_game::drink_table::Bar::refs`), and one of them never dies.
                let made = from..sim.world.next_created();
                let made: Vec<u32> = sim.world.created().filter(|(id, s)| made.contains(&id.0) && !s.deleted()).map(|(id, _)| id.0).collect();
                if !made.is_empty() {
                    host.spawned(&package, tag, &made);
                }
                r
            }
            // All or nothing, the package's rows with it (`exchange`).
            Action::Exchange { shares, money, rows, why } => {
                if host.unchanged(&package, rows) {
                    exchange(online_state, chars, &mut persist, &sessions, sim, rt, factions.as_deref_mut(), &package, (shares, money, rows), why).inspect(|()| host.write_rows(&package, rows))
                } else {
                    Err("what it writes has changed since it was asked".to_string())
                }
            }
            Action::FactionTell { faction, text } => factions.as_deref_mut().ok_or_else(|| "no factions on this server".to_string()).and_then(|f| f.tell_all(faction, text)),
            _ => act(online_state, chars, &mut persist, &mut sessions, &mut vet, sim, rt, &package, &a, &mut scripts.windows, now),
        };
        match r {
            Ok(()) => host.done(&package, id, true, ""),
            Err(why) => host.done(&package, id, false, &why),
        }
    }
    scripts.beats.step(sim, rt, now);
    scripts.stocks.step(host, online_state, chars, &mut persist, sim, rt, real, now);
    // The store's writes, to the database.
    let writes = host.take_store_writes();
    if !writes.is_empty() {
        match chars.characters.store() {
            Some(store) => {
                for (p, k, v) in writes {
                    store.set_script(&p, &k, v);
                }
            }
            None => warn!("lua: no database: {} store writes not kept", writes.len()),
        }
    }
    for l in host.take_log() {
        log_line(&l);
    }
    if let Ok(mut c) = COMMANDS.lock() {
        *c = host.commands();
    }
    let named = host.terminals();
    if named != scripts.terminals_named {
        let mut found = BTreeMap::new();
        for (name, package) in &named {
            match reference(rt, name) {
                Ok(r) if rt.game.data.terminals.contains_key(&rt.game.world.placed.get(r).map_or(FormId(0), |p| p.base)) => {
                    info!("lua[{package}]: terminal {name} is {r}");
                    found.insert(r.0, (name.clone(), package.clone()));
                }
                Ok(r) => warn!("lua[{package}]: terminal {name} ({r}) is no terminal: a player's game opens only a terminal's screen"),
                Err(e) => warn!("lua[{package}]: terminal {name}: {e}"),
            }
        }
        if let Ok(mut t) = TERMINALS.lock() {
            *t = found;
        }
        scripts.terminals_named = named;
    }
    if now - scripts.last_status >= 1.0 {
        scripts.last_status = now;
        let w = host.window(f64::from(now));
        if let Ok(mut l) = LAST_MS.lock() {
            *l = w;
        }
    }
}

/// What the players used by hand (§26.303): each package hears of the things it named
/// (`nvf.world.use`) and of its own tagged spawns, once the server has seen that the
/// player's body lives and is within reach of it.
fn uses(host: &mut nvf_lua::Host, heard_by: &mut UsesHeard, online_state: &OnlineState, sessions: &Sessions, sim: &nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, at: f32) {
    heard_by.lately.retain(|(_, t)| at - t < USED_LATELY);
    let heard = PENDING_USES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    if heard.is_empty() {
        return;
    }
    let now = host.uses();
    if now != heard_by.named {
        heard_by.by.clear();
        for (name, package) in &now {
            match reference(rt, name) {
                Ok(r) => heard_by.by.entry(r.0).or_default().push((package.clone(), name.clone())),
                Err(e) => warn!("lua[{package}]: the use of {name}: {e}"),
            }
        }
        heard_by.named = now;
    }
    for (s, r) in heard {
        let mut hear: Vec<(String, String, String)> = heard_by.by.get(&r).into_iter().flatten().map(|(p, n)| (p.clone(), n.clone(), String::new())).collect();
        hear.extend(host.spawns().into_iter().filter(|(_, _, refs)| refs.contains(&r)).map(|(p, t, _)| (p, String::new(), t)));
        if hear.is_empty() {
            continue;
        }
        let w = who(online_state, sessions, s);
        let Some(actor) = sessions.if_live(s).and_then(|s| online_state.peers.stand_in(s)).filter(|a| !rt.game.is_dead(*a)) else { continue };
        if let Some(why) = super::terminals::out_of_reach(&sim.world, actor, r) {
            info!("lua: {} says it used {r:08X}, not taken: {why}", w.name);
            continue;
        }
        heard_by.lately.push((s, at));
        info!("lua: {} used {r:08X} ({})", w.name, hear.iter().map(|(p, n, t)| format!("{p}: {n}{t}")).collect::<Vec<_>>().join(", "));
        for (package, name, tag) in hear {
            host.emit(Event::Use { who: w.clone(), package, reference: r, name, tag });
        }
    }
}

/// Set the quest rules on the game and take what came of them (module notes).
fn quests(host: &mut nvf_lua::Host, set: &mut Vec<nvf_lua::QuestRule>, online_state: &OnlineState, sessions: &Sessions, rt: &mut nvf_play::script::Runtime, real: f64) {
    let rules = host.quest_rules();
    if rules.is_empty() && set.is_empty() {
        return;
    }
    let game = &mut rt.game;
    if rules != *set || game.quest_rules.is_none() {
        let mut r = game.quest_rules.take().unwrap_or_default();
        r.rules.clear();
        for q in &rules {
            match form(game, &q.quest).filter(|f| game.data.is_quest(*f)) {
                Some(f) => {
                    r.rules.insert(f, fnv_game::quest_rules::Rule { cooldown: q.cooldown, per_player: q.per_player, min_players: q.min_players, message: q.message.clone() });
                }
                None => warn!("lua[{}]: quest rule for {:?}: no quest of that Editor ID in the load order", q.package, q.quest),
            }
        }
        // The starts' times the store kept (module notes).
        if r.last.is_empty() {
            for (k, v) in host.store_values(QUEST_STORE) {
                let Some((q, who)) = k.split_once('|') else { continue };
                let (Some(q), Ok(at)) = (form(game, q), v.parse::<f64>()) else { continue };
                r.last.insert((q, who.to_string()), at);
            }
        }
        info!("lua: {} quest rules set on the server's game", r.rules.len());
        game.quest_rules = Some(r);
        *set = rules;
    }
    let actors: BTreeMap<FormId, SessionId> = online_state.peers.stand_ins(sessions).into_iter().filter_map(|(s, (a, _))| a.map(|a| (a, s))).collect();
    let Some(r) = game.quest_rules.as_mut() else { return };
    r.now = real;
    r.players = sessions.iter().filter(|e| e.closing.is_none() && e.character.is_some()).count() as u32;
    r.who = actors.iter().filter_map(|(a, s)| sessions.get(*s).and_then(|e| e.character.as_ref()).map(|c| (*a, c.as_str().to_string()))).collect();
    let happened = std::mem::take(&mut r.happened);
    let last = r.last.clone();
    for h in happened {
        let (quest, actor) = match &h {
            fnv_game::quest_rules::Happened::Started { quest, actor } | fnv_game::quest_rules::Happened::Refused { quest, actor, .. } => (*quest, *actor),
        };
        let s = actor.and_then(|a| actors.get(&a).copied());
        let w = s.map(|s| who(online_state, sessions, s));
        let q = edid(game, quest);
        match h {
            fnv_game::quest_rules::Happened::Started { .. } => {
                info!("lua: quest {q} started{}", w.as_ref().map_or(String::new(), |w| format!(" by {}", w.name)));
                for ((lq, who), at) in last.iter().filter(|((lq, _), _)| *lq == quest) {
                    let _ = lq;
                    host.store_put(QUEST_STORE, &format!("{q}|{who}"), &at.to_string());
                }
                host.emit(Event::QuestStart { who: w, quest: q });
            }
            fnv_game::quest_rules::Happened::Refused { why, .. } => {
                info!("lua: quest {q} not started{}: {why}", w.as_ref().map_or(String::new(), |w| format!(" for {}", w.name)));
                if let (Some(s), Some(link)) = (s, online_state.link.as_ref()) {
                    link.send_to(s, repl::pack_notice(&why));
                }
                host.emit(Event::QuestRefused { who: w, quest: q, why });
            }
        }
    }
}

/// What [`topics`] keeps between frames ([`Scripts`]'s fields of the same names).
struct TopicsKept<'a> {
    set: &'a mut (Vec<String>, Vec<String>),
    gated: &'a mut Vec<(FormId, String)>,
    asked: &'a mut BTreeMap<FormId, (FormId, f32)>,
}

/// The topics the scripts gate and hear (`nvf.dialogue.gate`, `nvf.dialogue.on`;
/// online-server.md §26.203), on the server's game (`fnv_game::line_rules`):
///
/// - the topics, by Editor ID, set on the game when the packages' lists or the quests' own
///   topics change (`quests::new_talk`);
/// - a heard topic a player chose, told to the scripts (`dialogue`);
/// - each talking player's gated topics asked when its talk starts or turns to another
///   actor, and every [`GATES_EVERY`] while it lasts: those the gates open are the game's
///   `open` for that player. A player who does not talk has none open.
///
/// Returns whether a player's gates are being asked (the view is kept fresh for them).
fn topics(host: &mut nvf_lua::Host, kept: TopicsKept<'_>, online_state: &OnlineState, sessions: &Sessions, rt: &mut nvf_play::script::Runtime, now: f32) -> bool {
    let names = host.dialogue_topics();
    let game = &mut rt.game;
    // The quests' own topics (`quests`, §26.276) are found by name before the plugins'.
    let new = super::quests::new_talk(game);
    if names.0.is_empty() && names.1.is_empty() && game.line_rules.is_none() {
        return false;
    }
    if new || names != *kept.set || game.line_rules.is_none() {
        let mut r = game.line_rules.take().unwrap_or_default();
        let topic = |game: &fnv_game::Game<'_>, n: &str, what: &str| match game.served_topic(n).or_else(|| form(game, n).filter(|f| game.data.topics.contains_key(f))) {
            Some(f) => Some(f),
            None => {
                warn!("lua: {what} of topic {n:?}: no topic of that Editor ID in the load order or the quests");
                None
            }
        };
        *kept.gated = names.0.iter().filter_map(|n| topic(game, n, "a gate").map(|f| (f, n.clone()))).collect();
        r.gated = kept.gated.iter().map(|(f, _)| *f).collect();
        r.heard = names.1.iter().filter_map(|n| topic(game, n, "a listener")).collect();
        r.open.retain(|(_, t)| r.gated.contains(t));
        kept.asked.clear();
        info!("lua: {} gated and {} heard topics set on the server's game", r.gated.len(), r.heard.len());
        game.line_rules = Some(r);
        *kept.set = names;
    }
    let actors: BTreeMap<FormId, SessionId> = online_state.peers.stand_ins(sessions).into_iter().filter_map(|(s, (a, _))| a.map(|a| (a, s))).collect();
    let speaker = |game: &fnv_game::Game<'_>, actor: FormId| {
        let base = game.world.placed.get(actor).map_or(FormId(0), |p| p.base);
        nvf_lua::Victim { reference: actor.0, base: base.0, edid: edid(game, base), name: shown(None, game, actor.0, base) }
    };
    // The heard topics chosen.
    let chosen = game.line_rules.as_mut().map(|r| std::mem::take(&mut r.chosen)).unwrap_or_default();
    for c in chosen {
        let Some(s) = c.player.and_then(|p| actors.get(&p).copied()) else { continue };
        let (topic, w) = (game.served_edid(c.topic).map_or_else(|| edid(game, c.topic), str::to_string), who(online_state, sessions, s));
        info!("lua: {} chose topic {topic} with {}", w.name, edid(game, game.world.placed.get(c.actor).map_or(FormId(0), |p| p.base)));
        host.emit(Event::Dialogue { who: w, topic, speaker: speaker(game, c.actor) });
        // The scripts hear of it this frame, and the player may skip the line: the gates are
        // asked again in the next one, before the list after it is made.
        if let Some((_, at)) = c.player.and_then(|p| kept.asked.get_mut(&p)) {
            *at = now - GATES_EVERY * 0.99;
        }
    }
    // The talking players' gates.
    if kept.gated.is_empty() {
        return false;
    }
    let talking: BTreeMap<FormId, FormId> = game.personal_talkers().into_iter().filter_map(|p| game.conversation_of(p).map(|c| (p, c.actor))).collect();
    let gone: Vec<FormId> = kept.asked.keys().copied().filter(|p| !talking.contains_key(p)).collect();
    for p in gone {
        kept.asked.remove(&p);
        if let Some(r) = game.line_rules.as_mut() {
            r.open.retain(|(q, _)| *q != p);
        }
    }
    for (&p, &actor) in &talking {
        if kept.asked.get(&p).is_some_and(|(a, at)| *a == actor && now - *at < GATES_EVERY) {
            continue;
        }
        let Some(&s) = actors.get(&p) else { continue };
        kept.asked.insert(p, (actor, now));
        let (w, sp) = (who(online_state, sessions, s), speaker(game, actor));
        // Only of the topics this actor has a line for: a server's quests may have hundreds.
        let base = FormId(sp.base);
        let open: Vec<FormId> = kept.gated.iter().filter(|(f, _)| speaks(game, *f, base)).filter(|(_, n)| host.gate(n, &w, &sp)).map(|(f, _)| *f).collect();
        if let Some(r) = game.line_rules.as_mut() {
            r.open.retain(|(q, _)| *q != p);
            r.open.extend(open.into_iter().map(|t| (p, t)));
        }
        // A list the player is choosing from loses what was shut since it was made.
        let gone = game.drop_shut_choices(p);
        if gone > 0 {
            info!("lua: {gone} topics shut since {}'s list was made are taken out of it", w.name);
        }
    }
    !talking.is_empty()
}

/// Whether `topic` may have a line for an actor of `base`: false when every line of it is
/// some other actor's own (INFO's speaker). An actor made of a levelled list or a template
/// may say its source's lines, so only a plain NPC is told apart.
fn speaks(game: &fnv_game::Game<'_>, topic: FormId, base: FormId) -> bool {
    if game.data.sig(base) != Some(*b"NPC_") {
        return true;
    }
    let dv = game.dialogue_view();
    dv.lines_tried(topic).iter().any(|i| dv.info(i).and_then(|d| d.speaker).is_none_or(|s| s == base || game.data.sig(s) != Some(*b"NPC_")))
}

/// The skills and attributes a script reads (`p:av`), by name.
const VALUES: [(&str, u16); 20] = {
    use fnv_game::actor_values::*;
    [
        ("strength", STRENGTH),
        ("perception", PERCEPTION),
        ("endurance", ENDURANCE),
        ("charisma", CHARISMA),
        ("intelligence", INTELLIGENCE),
        ("agility", AGILITY),
        ("luck", LUCK),
        ("barter", BARTER),
        ("energyweapons", ENERGY_WEAPONS),
        ("explosives", EXPLOSIVES),
        ("lockpick", LOCKPICK),
        ("medicine", MEDICINE),
        ("meleeweapons", MELEE_WEAPONS),
        ("repair", REPAIR),
        ("science", SCIENCE),
        ("guns", GUNS),
        ("sneak", SNEAK),
        ("speech", SPEECH),
        ("survival", SURVIVAL),
        ("unarmed", UNARMED),
    ]
};

/// The frame's view of the world (module notes).
fn view(online_state: &OnlineState, sessions: &Sessions, chars: &mut crate::online::ServerCharacters, factions: Option<&super::factions::Factions>, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, (game_hour, lately): (f32, &[(SessionId, f32)])) -> nvf_lua::View {
    let mut players = Vec::new();
    let talking = rt.game.personal_talkers();
    for e in sessions.iter().filter(|e| e.closing.is_none() && e.name.is_some()) {
        let s = e.id;
        let Some(p) = online_state.peers.of(s) else { continue };
        let w = who(online_state, sessions, s);
        let ready = sessions.phase(s) == Some(nvf_net::sessions::Phase::Playing) && p.actor.is_some();
        let (level, xp) = chars.characters.progress_of(s).unwrap_or((1, 0.0));
        let (health, health_max) = match p.actor.filter(|a| sim.world.peek(*a).is_some()) {
            Some(a) => nvf_play::script::with_world(rt, sim, |rt| rt.game.health_now_and_full(a)),
            None => (0.0, 0.0),
        };
        let (cell, cell_name, cell_id, interior) = p.samples.back().map(|(_, st)| place_of(sim, &rt.game, st)).unwrap_or_default();
        let pos = p.samples.back().map_or([0.0; 3], |(_, st)| st.feet);
        let space = p.samples.back().map_or(0, |(_, st)| match st.place {
            nvf_net::net::Place::Interior(c) => c,
            nvf_net::net::Place::Exterior(w) => w,
        });
        // What a talk's answers, and a thing used (§26.303), may ask for (`p:av`).
        let values: BTreeMap<String, f32> = match p.actor.filter(|a| (talking.contains(a) || lately.iter().any(|(l, _)| *l == s)) && sim.world.peek(*a).is_some()) {
            Some(a) => nvf_play::script::with_world(rt, sim, |rt| VALUES.iter().filter_map(|(n, c)| Some((n.to_string(), fnv_game::functions::actor_value(&mut rt.game, a, *c).ok()? as f32))).collect()),
            None => BTreeMap::new(),
        };
        let place = if space == 0 { String::new() } else { edid(&rt.game, FormId(space)) };
        let items: Vec<(String, i32)> = match chars.characters.inventory_mut(&mut sim.world, s, p.actor) {
            Some(inv) => inv.iter().collect::<Vec<_>>().into_iter().map(|(f, n)| (edid(&rt.game, f), n)).collect(),
            None => Vec::new(),
        };
        players.push(nvf_lua::PlayerView {
            session: s.key(),
            slot: s.slot(),
            character: w.character,
            name: w.name,
            id: w.id,
            account: e.name.clone().unwrap_or_default(),
            admin: crate::online::roles::is_admin(sessions, s),
            ready,
            level: level.max(1) as u32,
            xp,
            health: health as f32,
            health_max: health_max as f32,
            dead: ready && health <= 0.0,
            cell,
            cell_name,
            cell_id,
            interior,
            pos,
            space,
            place,
            values,
            items,
            party: p.actor.and_then(|a| rt.game.party_of(a)).unwrap_or(0),
            party_leader: p.actor.is_some_and(|a| rt.game.party_leader(a) == Some(a)),
            party_members: Vec::new(),
            faction: factions.zip(chars.characters.public_of(s)).and_then(|(f, c)| f.name_of(c)).unwrap_or_default().to_string(),
            faction_rank: factions.zip(chars.characters.public_of(s)).and_then(|(f, c)| f.mine(c)).map(|m| super::factions::rank_name(m.rank).to_string()).unwrap_or_default(),
        });
    }
    // Each party's members by session, for `p:party_members()`.
    let of: Vec<(u32, u64)> = players.iter().filter(|p| p.party != 0).map(|p| (p.party, p.session)).collect();
    for p in players.iter_mut().filter(|p| p.party != 0) {
        p.party_members = of.iter().filter(|m| m.0 == p.party).map(|m| m.1).collect();
    }
    players.sort_by_key(|p| p.slot);
    let days = sim.world.forms.global_by_edid(fnv_sim::clock::GAME_DAYS_PASSED).and_then(|(id, _)| sim.world.global(id).ok()).unwrap_or(0.0);
    nvf_lua::View { players, events: crate::online::events::states().into_iter().map(|e| nvf_lua::EventView { name: e.name, open: e.status == crate::online::events::Status::Running, status: e.status.word(), count: e.count }).collect(), game_hour, game_days: f64::from(days), max_players: super::admin::max_players() as usize, tagged: BTreeMap::new(), factions: factions.map(|f| f.seen_by_scripts()).unwrap_or_default(), points: factions.map(points).unwrap_or_default(), ..Default::default() }
}

/// The capture points as the scripts read them (`nvf.captures`).
fn points(f: &super::factions::Factions) -> Vec<nvf_lua::PointView> {
    let named = |id: u32| f.name_by_id(id).map(str::to_string);
    f.points.iter().map(|p| nvf_lua::PointView { id: p.id.clone(), title: p.title.clone(), owner: p.owner.and_then(|o| named(o.0)), capturing: p.run.and_then(|r| named(r.0)) }).collect()
}

/// The packages' zones (module notes): found when they are new, who stands in each into the
/// view, and who came in or left since the last one: who, package, zone, whether it is in.
#[allow(clippy::too_many_arguments)]
fn zones(host: &nvf_lua::Host, st: &mut ZonesFound, online_state: &OnlineState, sessions: &Sessions, sim: &nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, play: Option<&nvf_play::PlayData>, now: f32, view: &mut nvf_lua::View) -> Vec<(Who, String, String, bool)> {
    let named = host.zones();
    let changed = named != st.named;
    if changed {
        // One that was moved is looked for anew, with nobody in it.
        for (p, id, at) in &st.named {
            if !named.iter().any(|n| n.0 == *p && n.1 == *id && n.2 == *at) {
                let key = (p.clone(), id.clone());
                st.found.remove(&key);
                st.inside.remove(&key);
            }
        }
        st.named = named;
    }
    if changed || now - st.at >= ZONES_AGAIN {
        st.at = now;
        for (package, id, at) in &st.named {
            let key = (package.clone(), id.clone());
            let moves = matches!(at, nvf_lua::ZoneAt::Named(n) if super::rules::point_named(n).is_some());
            if st.found.contains_key(&key) && !moves {
                continue;
            }
            match zone_shape(sim, rt, play, at) {
                Some(s) => {
                    if st.found.insert(key, s).is_none() {
                        info!("lua[{package}]: zone {id:?} is there ({at:?})");
                    }
                }
                None => {
                    st.found.remove(&key);
                    if changed {
                        warn!("lua[{package}]: zone {id:?}: {at:?} is no cell, placed reference or point: looked for again");
                    }
                }
            }
        }
    }
    let placed = sim.world.placed;
    let mut told = Vec::new();
    for (key, shape) in &st.found {
        let mut inside = BTreeSet::new();
        for p in view.players.iter().filter(|p| p.ready) {
            let at = online_state.peers.stand_in(session_of(p.session)).and_then(|a| super::zones::stands_at(&sim.world, a));
            if at.is_some_and(|(cell, pos)| shape.holds(placed, cell, pos)) {
                inside.insert(p.session);
            }
        }
        let was = st.inside.insert(key.clone(), inside.clone()).unwrap_or_default();
        for (s, now_in) in inside.difference(&was).map(|s| (s, true)).chain(was.difference(&inside).map(|s| (s, false))) {
            // One that left the server is told as such (`player_leave`).
            if let Some(s) = sessions.if_live(session_of(*s)) {
                told.push((who(online_state, sessions, s), key.0.clone(), key.1.clone(), now_in));
            }
        }
        view.zones.insert(key.clone(), inside.into_iter().collect());
    }
    told
}

/// The volume a package's zone is: as the safe zones' file reads the same words
/// (`zones::safe_zones_server`), or a sphere round a spot.
fn zone_shape(sim: &nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, play: Option<&nvf_play::PlayData>, at: &nvf_lua::ZoneAt) -> Option<super::zones::Shape> {
    use super::zones::{parse, ref_zone, Shape, DEFAULT_RADIUS};
    match at {
        nvf_lua::ZoneAt::Sphere { cell, pos, radius } => {
            let cell = form(&rt.game, cell).filter(|c| matches!(rt.game.data.sig(*c), Some(s) if s == *b"CELL" || s == *b"WRLD"))?;
            Some(Shape::Sphere { cell, at: *pos, radius: *radius })
        }
        nvf_lua::ZoneAt::Named(line) => {
            let (cell, name, radius, _) = parse(line);
            if cell {
                return sim.refs.cell_by_edid(name).or_else(|| form(&rt.game, name)).map(Shape::Cell);
            }
            if let Some(id) = super::rules::point_named(name) {
                return super::rules::spot(&rt.game, id).ok().map(|(cell, at, _)| Shape::Sphere { cell, at, radius: radius.unwrap_or(DEFAULT_RADIUS) });
            }
            ref_zone(rt, play, reference(rt, name).ok()?, radius)
        }
    }
}

/// The references the packages watch (`nvf.world.where`, `p:distance`) and the ways they
/// asked for (`nvf.world.way`), into the view.
fn watched(host: &nvf_lua::Host, ways: &mut BTreeMap<(String, String), Option<f32>>, sim: &nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, view: &mut nvf_lua::View) {
    let (refs, asked) = host.watched();
    for name in refs {
        let seen = reference(rt, &name).ok().and_then(|r| {
            let (space, pos) = super::checks::spot_of(&sim.world, r)?;
            let space = space?;
            let inside = sim.forms.sig(space) == Some(*b"CELL");
            let place = if inside { nvf_net::net::Place::Interior(space.0) } else { nvf_net::net::Place::Exterior(space.0) };
            let (cell, cell_name, _, interior) = place_at(sim, &rt.game, place, pos);
            let base = sim.world.placed.get(r).map_or(FormId(0), |p| p.base);
            let there = super::terminals::stands(&sim.world, r.0) && sim.world.is_enabled(r).unwrap_or(true) && !rt.game.is_dead(r);
            Some(nvf_lua::RefView { name: shown(Some(sim), &rt.game, r.0, base), cell, cell_name, interior, space: space.0, pos, there })
        });
        view.refs.insert(name, seen);
    }
    ways.retain(|k, _| asked.contains(k));
    if asked.iter().any(|k| !ways.contains_key(k)) {
        let graph = fnv_game::quest_targets::DoorGraph::build(sim.world.placed);
        for k in asked {
            let d = ways.entry(k.clone()).or_insert_with(|| way(&graph, sim, reference(rt, &k.0).ok()?, reference(rt, &k.1).ok()?));
            view.ways.insert(k, *d);
        }
    } else {
        view.ways = ways.clone();
    }
}

/// How far placed reference `to` is from `from`, as they were placed: in one place, straight;
/// else straight to the load door that starts the way there. A locked door counts as open
/// (an NPC's own door is often locked at night [hypothesis]).
fn way(graph: &fnv_game::quest_targets::DoorGraph, sim: &nvf_play::sim::SimState, from: FormId, to: FormId) -> Option<f32> {
    use fnv_game::quest_targets::Place;
    let placed = sim.world.placed;
    let (a, b) = (placed.get(from)?, placed.get(to)?);
    let (pa, pb) = (Place::of_cell(placed, a.cell?), Place::of_cell(placed, b.cell?));
    let end = if pa == pb { b.pos } else { placed.get(graph.first_door(&sim.world, pa, pb, true)?)?.pos };
    Some((0..3).map(|i| (a.pos[i] - end[i]).powi(2)).sum::<f32>().sqrt())
}

fn reply(t: impl AsRef<str>) {
    super::admin::reply(t);
}

/// A console line for the scripts (module notes).
fn console_line(host: &mut nvf_lua::Host, line: &str) {
    let (word, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, r)| (w, r.trim()));
    if !word.eq_ignore_ascii_case("lua") {
        // A script's command typed at the console: its player is none.
        let args: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
        match command(word) {
            Some((_, package)) => host.emit(Event::Command { who: None, package, name: word.to_ascii_lowercase(), args, line: rest.to_string() }),
            None => reply(format!("error: no command {word:?} (help lists them)")),
        }
        return;
    }
    let (sub, rest) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(w, r)| (w, r.trim()));
    match sub.to_ascii_lowercase().as_str() {
        "" | "list" => {
            let st = host.status();
            if st.is_empty() {
                reply(format!("no script packages in {}", host.dir().display()));
            }
            for p in st {
                reply(format!(
                    "{}: {}; {:.2} ms in the last second, {:.0} ms in all, {} calls, {} errors, {} cut; {} KB; permissions: {}; commands: {}",
                    p.name,
                    p.off.as_deref().map_or("on".to_string(), |o| format!("off ({o})")),
                    p.ms_last,
                    p.ms_total,
                    p.calls,
                    p.errors,
                    p.cuts,
                    p.memory_kb,
                    if p.permissions.is_empty() { "none".into() } else { p.permissions.join(", ") },
                    if p.commands.is_empty() { "none".into() } else { p.commands.join(", ") }
                ));
            }
        }
        "reload" if rest.is_empty() || rest.eq_ignore_ascii_case("all") => {
            let loaded = host.load_all();
            super::quests::read_talk();
            reply(format!("{} packages loaded again: {}", loaded.len(), loaded.join(", ")));
        }
        "reload" => match host.reload(rest) {
            Ok(t) => {
                if rest.eq_ignore_ascii_case("quests") {
                    super::quests::read_talk();
                }
                reply(t);
            }
            Err(e) => reply(format!("error: {e} (the old one runs on)")),
        },
        "off" if !rest.is_empty() => match host.turn_off(rest) {
            Ok(()) => {
                if rest.eq_ignore_ascii_case("quests") {
                    super::quests::no_talk();
                }
                reply(format!("{rest} is off until lua reload {rest}"));
            }
            Err(e) => reply(format!("error: {e}")),
        },
        "run" => {
            let (package, code) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(p, c)| (p, c.trim()));
            if code.is_empty() {
                reply("lua run <package> <code>");
                return;
            }
            match host.run(package, code) {
                Ok(t) => reply(t),
                Err(e) => reply(format!("error: {e}")),
            }
        }
        _ => reply("lua [list] | lua reload [<package>|all] | lua off <package> | lua run <package> <code>"),
    }
    for l in host.take_log() {
        log_line(&l);
    }
}

/// The placed reference a script names.
fn reference(rt: &nvf_play::script::Runtime, r: &str) -> Result<FormId, String> {
    let f = form(&rt.game, r).ok_or_else(|| format!("no reference {r:?}"))?;
    rt.game.world.placed.get(f).map(|_| f).ok_or_else(|| format!("{r} is no placed reference"))
}

/// Where a target is: worldspace (outside) or interior, feet, yaw.
fn spot_of(online_state: &OnlineState, rt: &nvf_play::script::Runtime, t: &Target) -> Result<(u32, u32, [f32; 3], f32), String> {
    match t {
        Target::Reference(r) => {
            let f = reference(rt, r)?;
            let placed = rt.game.world.placed;
            let p = placed.get(f).ok_or("not placed")?;
            Ok(match p.cell.and_then(|c| placed.world_of(c)) {
                Some(w) => (w.0, 0, p.pos, p.rot[2]),
                None => (0, p.cell.map_or(0, |c| c.0), p.pos, p.rot[2]),
            })
        }
        Target::Spot { cell, pos, yaw, .. } => {
            let c = form(&rt.game, cell).filter(|c| rt.game.data.edid_of.contains_key(c)).ok_or_else(|| format!("no cell {cell:?}"))?;
            // A worldspace's own name: the spot is outdoors in it.
            if rt.game.data.sig(c) == Some(*b"WRLD") {
                return Ok((c.0, 0, *pos, *yaw));
            }
            let placed = rt.game.world.placed;
            Ok(match placed.world_of(c) {
                Some(w) => (w.0, 0, *pos, *yaw),
                None => (0, c.0, *pos, *yaw),
            })
        }
        Target::Player(k) => {
            let (_, st) = online_state.peers.of(session_of(*k)).and_then(|p| p.samples.back()).ok_or("that player is not in the world")?;
            Ok(match st.place {
                nvf_net::net::Place::Exterior(w) => (w, 0, st.feet, st.yaw),
                nvf_net::net::Place::Interior(c) => (0, c, st.feet, st.yaw),
            })
        }
    }
}

/// The cells `cell` names: a cell, or a worldspace's, every one of its grid (§26.209; a farm
/// under the sky).
fn cells_of(game: &fnv_game::Game, cell: &str) -> Result<std::collections::BTreeSet<FormId>, String> {
    let c = form(game, cell).ok_or_else(|| format!("no cell {cell:?}"))?;
    match game.data.sig(c) {
        Some(s) if s == *b"CELL" => Ok(std::iter::once(c).collect()),
        Some(s) if s == *b"WRLD" => Ok(game.world.placed.world_grid.get(&c).map(|g| g.values().copied().collect()).unwrap_or_default()),
        _ => Err(format!("{cell:?} is no cell and no worldspace")),
    }
}

/// The game's caps.
const CAPS: u32 = 0x0F;

/// The kind of a script's operations (`script:<package>`), made once a package.
fn op_kind(package: &str) -> &'static str {
    static KINDS: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());
    let mut k = KINDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = k.get(package) {
        return s;
    }
    let s: &'static str = Box::leak(format!("script:{package}").into_boxed_str());
    k.insert(package.to_string(), s);
    s
}

/// A script's exchange (`nvf.exchange`, online-server.md §26.298): every player named is here
/// and every item an item, or nothing is done; then all that goes out and comes in, the bank
/// accounts' caps too, is one operation (refused whole when anyone holds too little), written
/// with the package's `rows` and the accounts' journal lines in one. The factions' treasuries
/// are asked before it and moved after it; XP and perks go to the characters then, as a
/// reward's do.
#[allow(clippy::too_many_arguments)]
fn exchange(
    online_state: &OnlineState,
    chars: &mut crate::online::ServerCharacters,
    persist: &mut crate::online::PersistenceQueue,
    sessions: &Sessions,
    sim: &mut nvf_play::sim::SimState,
    rt: &mut nvf_play::script::Runtime,
    mut factions: Option<&mut super::factions::Factions>,
    package: &str,
    (shares, money, rows): (&[nvf_lua::Share], &[(nvf_lua::Purse, i64)], &[nvf_lua::Row]),
    why: &str,
) -> Result<(), String> {
    use super::ops::{Command, Holder, Live, Outcome};
    use nvf_lua::Purse;
    let mut plan = fnv_game::online::ops::Plan::new();
    let mut told: Vec<(SessionId, u32)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for h in shares {
        let s = sessions.if_live(session_of(h.session)).ok_or("the player has left")?;
        if online_state.peers.stand_in(s).is_none() || chars.characters.character_of(s).is_none() {
            return Err("the player has no body here".into());
        }
        let items = |lines: &[(String, i32)]| -> Result<BTreeMap<u32, i64>, String> {
            let mut of = BTreeMap::new();
            for (item, n) in lines {
                let f = form(&rt.game, item).filter(|f| sim.forms.item(*f).is_some()).ok_or_else(|| format!("{item} is no item"))?;
                *of.entry(f.0).or_default() += i64::from(*n);
            }
            Ok(of)
        };
        for (f, n) in items(&h.take)? {
            plan.take(Holder::Player(s), f, n);
            told.push((s, f));
        }
        for (f, n) in items(&h.give)? {
            plan.give(Holder::Player(s), f, n);
            told.push((s, f));
        }
        for p in &h.perks {
            form(&rt.game, p).filter(|p| rt.game.data.perks.contains_key(p)).ok_or_else(|| format!("{p} is no perk"))?;
        }
        names.push(who(online_state, sessions, s).name);
    }
    // The accounts and the treasuries, each once with the sum of what moves on it.
    let (mut accounts, mut treasuries): (BTreeMap<u32, i64>, BTreeMap<String, i64>) = Default::default();
    for (of, n) in money {
        match of {
            Purse::Account(a) => *accounts.entry(*a).or_default() += n,
            Purse::Faction(f) => *treasuries.entry(f.trim().to_lowercase()).or_default() += n,
        }
    }
    let banks = &chars.characters.banks;
    let mut ledger = Vec::new();
    if !accounts.is_empty() && !banks.loaded {
        return Err("the bank is closed: its accounts were not read from the database".into());
    }
    let most = super::bank::settings().rules.max_balance;
    for (&account, &n) in accounts.iter().filter(|a| *a.1 != 0) {
        let (name, after) = (banks.name_of(account), banks.balance(account) + n);
        if !banks.known(account) {
            return Err(format!("no character #{account}"));
        }
        if n < 0 && banks.frozen(account) {
            return Err(format!("{name}'s account is frozen"));
        }
        if after < 0 || (n > 0 && after > most) {
            return Err(format!("{name}'s account would hold {after} caps (0 to {most})"));
        }
        if n < 0 {
            plan.take(Holder::Bank(account), CAPS, -n);
        } else {
            plan.give(Holder::Bank(account), CAPS, n);
        }
        let detail = if why.is_empty() { format!("by the script {package}") } else { why.to_string() };
        ledger.push(nvf_store::LedgerRow { account, delta: n, balance_after: after, kind: "script".into(), other: package.into(), detail, ..Default::default() });
        names.push(format!("{name}'s account"));
    }
    let mut treasury = Vec::new();
    for (name, n) in treasuries.iter().filter(|t| *t.1 != 0) {
        treasury.push((factions.as_deref().ok_or("no factions on this server")?.may_change(name, *n)?, *n));
        names.push(format!("the treasury of {name}"));
    }
    let empty = plan.is_empty();
    if !empty || !rows.is_empty() {
        let kept = rows.iter().map(|r| (package.to_string(), r.key.clone(), r.now.clone())).collect();
        let cmd = Command::new(op_kind(package), &names.join(", "), why.to_string(), plan).scripts(kept).ledger(ledger.clone());
        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
        // Rows alone move nothing: only kept.
        let out = if empty { persist.ops.keep(&mut live, cmd) } else { persist.ops.execute(&mut live, cmd) };
        if let Outcome::Refused(why) = out {
            return Err(why.to_string());
        }
    }
    chars.characters.banks.noted(&ledger);
    for (id, n) in treasury {
        let ops = factions.as_deref_mut().map(|f| f.changed(id, n, package)).unwrap_or_default();
        if let Some(store) = chars.characters.store() {
            for op in ops {
                store.faction(op);
            }
        }
    }
    for (s, f) in told {
        chars.characters.recount(s, f);
    }
    for h in shares {
        let s = session_of(h.session);
        if let Some(actor) = online_state.peers.stand_in(s).filter(|_| h.xp > 0) {
            rt.game.online_rewards.push(fnv_game::online_fns::OnlineReward { player: actor, quest: FormId(0), xp: f64::from(h.xp), caps: 0, item: None });
        }
        for p in &h.perks {
            // One it has every rank of is told to the player, and the rest stands.
            if let Err(e) = perk(online_state, chars, sessions, sim, rt, package, h.session, p) {
                info!("lua[{package}]: exchange: {e}");
            }
        }
    }
    let shown: Vec<String> = shares.iter().zip(&names).map(|(h, n)| format!("{n}: {:?} for {:?}, {} XP{}", h.take, h.give, h.xp, if h.perks.is_empty() { String::new() } else { format!(", perks {:?}", h.perks) })).collect();
    let moved: Vec<String> = money.iter().map(|(of, n)| format!("{n:+} caps {}", match of {
        Purse::Account(a) => format!("on {}'s account", chars.characters.banks.name_of(*a)),
        Purse::Faction(f) => format!("in the treasury of {f}"),
    })).collect();
    info!("lua[{package}]: exchange ({why}): {}", shown.into_iter().chain(moved).collect::<Vec<_>>().join("; "));
    Ok(())
}

/// One rank more of a perk for a player (`p:perk`, an exchange's): on its character, and told.
#[allow(clippy::too_many_arguments)]
fn perk(online_state: &OnlineState, chars: &mut crate::online::ServerCharacters, sessions: &Sessions, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, package: &str, session: u64, perk: &str) -> Result<(), String> {
    let s = sessions.if_live(session_of(session)).ok_or("the player has left")?;
    let link = online_state.link.as_ref().ok_or("the server is not hosting")?;
    let p = form(&rt.game, perk).ok_or_else(|| format!("no perk {perk:?}"))?;
    let (name, ranks) = rt.game.data.perks.get(&p).map(|d| (d.name.clone(), d.ranks.max(1))).ok_or_else(|| format!("{perk} is no perk"))?;
    let has = chars.characters.progression_of(s).and_then(|c| c.perks.get(&p)).is_some_and(|r| *r >= ranks);
    let name = if name.is_empty() { perk.to_string() } else { name };
    let tell = |key: &str| {
        let l = online_state.langs.get(&s).map_or(super::lang::ENGLISH, String::as_str);
        let words = super::lang::text(l, key, &[("perk", &name)]);
        link.send_to(s, repl::pack_notice(&words));
        link.send_to(s, repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: "Server".into(), text: words }));
    };
    if has {
        tell("perk.have");
        return Err(format!("the player has every rank of {perk} already"));
    }
    // As an admin's `perk` (§26.66): the server's character, kept and sent whole.
    chars.characters.grant(s, online_state.peers.stand_in(s), rt, sim, super::characters::Grant::Perk(p), &format!("the script {package}"))?;
    tell("perk.got");
    Ok(())
}

/// Make one action (module notes): `Err` says why not.
#[allow(clippy::too_many_arguments)]
fn act(
    online_state: &mut OnlineState,
    chars: &mut crate::online::ServerCharacters,
    persist: &mut crate::online::PersistenceQueue,
    sessions: &mut Sessions,
    vet: &mut crate::online::ServerChecks,
    sim: &mut nvf_play::sim::SimState,
    rt: &mut nvf_play::script::Runtime,
    package: &str,
    a: &Action,
    windows: &mut BTreeMap<(SessionId, String), String>,
    now: f32,
) -> Result<(), String> {
    let live = |k: u64| -> Result<SessionId, String> {
        let s = session_of(k);
        sessions.if_live(s).ok_or_else(|| "the player has left".to_string())
    };
    let link = online_state.link.as_ref().filter(|l| l.is_host()).ok_or("the server is not hosting")?;
    match a {
        Action::Tell { session, text } => {
            let s = live(*session)?;
            link.send_to(s, repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: "Server".into(), text: text.clone() }));
        }
        Action::Notify { session, text } => {
            let s = live(*session)?;
            link.send_to(s, repl::pack_notice(text));
        }
        Action::Broadcast { from, text } => {
            let line = repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: from.clone(), text: text.clone() });
            for (id, _) in online_state.peers.slots() {
                link.send_reliable(Some(id), line.clone());
            }
            info!("chat: [Everyone] {from} (lua[{package}]): {text}");
        }
        Action::NotifyAll { text } => {
            for (id, _) in online_state.peers.slots() {
                link.send_reliable(Some(id), repl::pack_notice(text));
            }
        }
        Action::AdminNotice { text } => {
            reply(format!("lua: {text}"));
            for e in sessions.iter().filter(|e| e.closing.is_none()) {
                if crate::online::roles::is_admin(sessions, e.id) {
                    link.send_to(e.id, repl::pack_chat(&Chat::Line { channel: chat_channel::GLOBAL, from: "Scripts".into(), text: text.clone() }));
                }
            }
        }
        Action::Kick { session, why } => {
            let s = live(*session)?;
            if !super::sessions::kick(online_state, sessions, s, &format!("by script {package}: {why}")) {
                return Err("the player is leaving already".into());
            }
        }
        Action::Give { session, item, count, why } | Action::Take { session, item, count, why } => {
            let s = live(*session)?;
            let f = form(&rt.game, item).filter(|f| sim.forms.item(*f).is_some()).ok_or_else(|| format!("{item} is no item"))?;
            let kind = op_kind(package);
            let actors = super::ops::Live::actors_of(&online_state.peers, sessions);
            let out = if matches!(a, Action::Give { .. }) {
                super::ops::give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (s, sessions.live(s)), kind, &[(f.0, *count)])
            } else {
                super::ops::take_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, s, kind, &[(f.0, *count)])
            };
            match out {
                super::ops::Outcome::Done(_) | super::ops::Outcome::Repeat(_) => {
                    chars.characters.recount(s, f.0);
                    if !why.is_empty() {
                        info!("lua[{package}]: {} {count} x {item} {} {}: {why}", if matches!(a, Action::Give { .. }) { "gave" } else { "took" }, if matches!(a, Action::Give { .. }) { "to" } else { "from" }, who(online_state, sessions, s).name);
                    }
                }
                super::ops::Outcome::Refused(why) => return Err(why.to_string()),
            }
        }
        Action::Teleport { session, to } => {
            let s = live(*session)?;
            let (world, interior, pos, yaw) = spot_of(online_state, rt, to)?;
            let place = if interior != 0 { nvf_net::net::Place::Interior(interior) } else { nvf_net::net::Place::Exterior(world) };
            vet.authority.expect(s, place, pos, now);
            link.send_to(s, repl::pack_life(&repl::Life::SpawnAt { world, interior, pos, yaw, kit: Vec::new() }));
        }
        Action::Equip { session, item } => {
            let s = live(*session)?;
            let f = form(&rt.game, item).filter(|f| sim.forms.item(*f).is_some()).ok_or_else(|| format!("{item} is no item"))?;
            for bytes in repl::pack_effects(&[repl::Effect::Equip { items: vec![f.0] }], super::replication::ITEM) {
                link.send_to(s, bytes);
            }
        }
        Action::RespawnRule { session, rule } => {
            let s = live(*session)?;
            let rule = match rule {
                Some(r) => {
                    let at = r.at.iter().map(|t| spot_of(online_state, rt, t)).collect::<Result<Vec<_>, String>>()?;
                    Some(super::life::Rule { at, wait: r.wait, keep: r.keep, package: package.to_string() })
                }
                None => None,
            };
            super::life::set_rule(s, rule);
        }
        Action::Heal { session, amount } => {
            let s = live(*session)?;
            let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
            let n = amount.map_or(100_000.0, |a| a.max(0.0));
            super::admin::run_as(rt, sim, actor, &format!("player.RestoreAV Health {n}"))?;
        }
        Action::Kill { session } => {
            let s = live(*session)?;
            let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
            super::admin::run_as(rt, sim, actor, "player.Kill")?;
        }
        Action::SetAv { session, av, value } => {
            let s = live(*session)?;
            if !av.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(format!("no actor value {av:?}"));
            }
            let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
            super::admin::run_as(rt, sim, actor, &format!("player.SetAV {av} {value}"))?;
        }
        Action::Spawn { form: f, count, at, .. } => {
            let base = form(&rt.game, f).ok_or_else(|| format!("no form {f:?}"))?;
            match at {
                Target::Player(k) => {
                    let s = live(*k)?;
                    let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
                    super::admin::run_as(rt, sim, actor, &format!("player.PlaceAtMe {base} {count}"))?;
                }
                Target::Reference(r) => {
                    // A console line names a reference by its eight digits, without `0x`
                    // [observed 2026-12-19: `0x13000B67.PlaceAtMe` is an unresolved name].
                    let r = reference(rt, r)?.0;
                    run(rt, sim, &format!("{r:08X}.PlaceAtMe {base} {count}"))?;
                }
                Target::Spot { lean, .. } => {
                    let (world, interior, pos, yaw) = spot_of(online_state, rt, at)?;
                    let place = FormId(if interior != 0 { interior } else { world });
                    nvf_play::script::with_world(rt, sim, |rt| rt.game.place_at_spot(base, *count, place, pos, [lean[0], lean[1], yaw]))?;
                }
            }
        }
        // The host's own rows are taken in `scripts_server`, before this.
        Action::Despawn { .. } | Action::Manner { .. } | Action::Stock { .. } | Action::Exchange { .. } | Action::FactionTell { .. } => return Err("it is made with the host's own rows".into()),
        Action::ResetCell { cell } => {
            let cells = cells_of(&rt.game, cell)?;
            let players: std::collections::BTreeSet<FormId> = online_state.peers.stand_ins(sessions).into_values().filter_map(|(a, _)| a).collect();
            let (n, gone) = nvf_play::script::with_world(rt, sim, |rt| {
                // The litter first: a body that has a clock is not reset only to go.
                let gone = crate::online::respawn::sweep_cell(chars, &mut rt.game, &cells, &players);
                (crate::online::respawn::reset_cell(chars, &mut rt.game, &cells, "a script's cell reset"), gone)
            });
            info!("lua[{package}]: {cell} reset ({} cells): {n} objects back as authored, {gone} left lying taken away", cells.len());
        }
        Action::Fill { containers, preset, cell } => {
            let p = super::loot::preset(preset).ok_or_else(|| format!("no loot preset {preset:?} (server.toml's loot file)"))?;
            let cells = cell.as_deref().map(|c| cells_of(&rt.game, c)).transpose()?;
            let n = super::world_loot::fill_now(online_state, chars, persist, sim, rt, containers, cells.as_ref(), p, package);
            let place = cell.as_deref().map(|c| format!(" in {c}")).unwrap_or_default();
            if n == 0 {
                return Err(format!("no placed container's Editor ID begins with {containers:?}{place}"));
            }
            info!("lua[{package}]: {n} containers {containers}...{place} filled from [{preset}]");
        }
        Action::Reward { session, xp, caps } => {
            let s = live(*session)?;
            let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
            // An event's reward with no quest: `online::progress` puts the XP on the
            // character, gives the caps as one operation and tells the player's game.
            rt.game.online_rewards.push(fnv_game::online_fns::OnlineReward { player: actor, quest: FormId(0), xp: f64::from(*xp), caps: (*caps).min(i32::MAX as u32) as i32, item: None });
            info!("lua[{package}]: reward for {}: {xp} XP, {caps} caps", who(online_state, sessions, s).name);
        }
        Action::Perk { session, perk } => self::perk(online_state, chars, sessions, sim, rt, package, *session, perk)?,
        Action::Lock { reference, level } => {
            let r = self::reference(rt, reference)?;
            run(rt, sim, &format!("{:08X}.Lock {level}", r.0))?;
        }
        Action::Unlock { reference } => {
            let r = self::reference(rt, reference)?;
            run(rt, sim, &format!("{:08X}.Unlock", r.0))?;
        }
        Action::Respawn { reference } => {
            let r = form(&rt.game, reference).ok_or_else(|| format!("no reference {reference:?}"))?;
            let done = nvf_play::script::with_world(rt, sim, |rt| {
                let game = &mut rt.game;
                let hours = crate::online::respawn::hours(game);
                let due: Vec<_> = game.respawn_pending(hours).into_iter().filter(|p| p.reference == r).map(|p| (p.reference, p.kind)).collect();
                let mut n = 0;
                for (r, kind) in due {
                    if let Some(done) = game.respawn_object(r, kind) {
                        crate::online::respawn::after_reset(chars, game, &done, "a script's respawn");
                        n += 1;
                    }
                }
                n
            });
            if done == 0 {
                return Err(format!("{reference} has no respawn clock running"));
            }
        }
        Action::EventOpen { name } => {
            crate::online::events::ask(name, crate::online::events::Ask::Open)?;
        }
        Action::EventClose { name } => {
            crate::online::events::ask(name, crate::online::events::Ask::Close)?;
        }
        Action::Run { line, on } => {
            match on {
                Some(k) => {
                    let s = live(*k)?;
                    let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
                    let out = super::admin::run_as(rt, sim, actor, line)?;
                    info!("lua[{package}]: {line} >> {out}");
                }
                None => {
                    let out = run(rt, sim, line)?;
                    info!("lua[{package}]: {line} >> {out}");
                }
            }
        }
        Action::QuestStart { quest } => {
            let q = form(&rt.game, quest).filter(|q| rt.game.data.is_quest(*q)).ok_or_else(|| format!("no quest {quest:?}"))?;
            nvf_play::script::with_world(rt, sim, |rt| rt.game.start_quest(q));
        }
        Action::QuestStage { quest, stage } => {
            let q = form(&rt.game, quest).filter(|q| rt.game.data.is_quest(*q)).ok_or_else(|| format!("no quest {quest:?}"))?;
            let stage = i32::try_from(*stage).map_err(|_| "no such stage")?;
            if !nvf_play::script::with_world(rt, sim, |rt| rt.game.set_stage(q, stage)) {
                return Err(format!("{quest} stage {stage} not set (not defined, done, or held by its rule)"));
            }
        }
        Action::QuestParticipant { quest, session } => {
            let s = live(*session)?;
            let q = form(&rt.game, quest).filter(|q| rt.game.data.is_quest(*q)).ok_or_else(|| format!("no quest {quest:?}"))?;
            let actor = online_state.peers.stand_in(s).ok_or("the player has no body here")?;
            rt.game.add_online_participants(q, &[actor]);
        }
        Action::Window { session, window } => {
            // The factions' windows are the server's own (`factions`, §26.123).
            if window.id.starts_with(super::factions::WINDOW) || window.id == super::captures::WINDOW {
                return Err(format!("a window's id may not start with {:?} nor be {:?}: those are the server's own", super::factions::WINDOW, super::captures::WINDOW));
            }
            let s = live(*session)?;
            windows.insert((s, window.id.clone()), package.to_string());
            send_window(link, s, &repl::Window::Show(to_wire(window)));
        }
        Action::CloseWindow { session, id } => {
            let s = live(*session)?;
            windows.remove(&(s, id.clone()));
            link.send_to(s, repl::pack_window(&repl::Window::Close { id: id.clone() }));
        }
        Action::Journal { session, quests } => {
            let s = live(*session)?;
            let quests = quests
                .iter()
                .map(|q| {
                    let marks = q.marks.iter().filter_map(|at| journal_mark(online_state, rt, at).map_err(|e| info!("lua[{package}]: journal: the quest {:?} is not marked: {e}", q.id)).ok());
                    repl::JournalEntry { marks: marks.collect(), ..journal_to_wire(q) }
                })
                .collect();
            send_window(link, s, &repl::Window::Journal(quests));
        }
    }
    Ok(())
}

/// Take a tag's spawns from the world (`nvf.world.despawn`), alive or dead, as a script's
/// MarkForDelete would; how many were there to take.
fn despawn(sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, refs: &[u32]) -> usize {
    let mut gone = 0;
    for r in refs.iter().map(|r| FormId(*r)) {
        // Only what was made at run time: a tag never names a placed reference.
        if r < FormId::FIRST_DYNAMIC || sim.world.peek(r).is_none_or(|s| s.deleted()) {
            continue;
        }
        if sim.world.set_deleted(r, true).is_ok() {
            rt.game.extra.entry(r).or_default().marked_for_delete = true;
            gone += 1;
        }
    }
    gone
}

/// Send player `s` a window, in parts where it is longer than one item (§26.214).
pub(super) fn send_window(link: &nvf_net::net::Link, s: SessionId, w: &repl::Window) {
    for item in repl::pack_window_items(w) {
        link.send_to(s, item);
    }
}

/// A script's window as the wire carries it.
fn to_wire(w: &nvf_lua::Window) -> repl::WindowView {
    repl::WindowView { id: w.id.clone(), title: w.title.clone(), text: w.text.clone(), list: w.list.clone(), buttons: w.buttons.clone(), input: w.input.clone(), ..Default::default() }
}

/// A script's quest for the Pip-Boy as the wire carries it (§26.218).
fn journal_to_wire(q: &nvf_lua::JournalQuest) -> repl::JournalEntry {
    let state = match q.state {
        nvf_lua::JournalState::Running => repl::JournalState::Running,
        nvf_lua::JournalState::Completed => repl::JournalState::Completed,
        nvf_lua::JournalState::Failed => repl::JournalState::Failed,
    };
    repl::JournalEntry { id: q.id.clone(), name: q.name.clone(), text: q.text.clone(), state, objectives: q.objectives.clone(), marks: Vec::new() }
}

/// The place of an objective as the wire carries it (§26.277).
fn journal_mark(online_state: &OnlineState, rt: &nvf_play::script::Runtime, at: &nvf_lua::JournalAt) -> Result<repl::JournalMark, String> {
    let (target, reference) = match at {
        nvf_lua::JournalAt::Place(t @ Target::Reference(r)) => (t.clone(), self::reference(rt, r)?.0),
        nvf_lua::JournalAt::Place(t) => (t.clone(), 0),
        nvf_lua::JournalAt::Spawned(r, t) => (t.clone(), *r),
        nvf_lua::JournalAt::Npc(npc) => {
            let r = placed_npc(rt, npc)?;
            (Target::Reference(format!("{:08X}", r.0)), r.0)
        }
    };
    let (world, interior, pos, _) = spot_of(online_state, rt, &target)?;
    let indoors = world == 0;
    Ok(repl::JournalMark { space: if indoors { interior } else { world }, indoors, pos, reference })
}

/// The reference the plugins place of the NPC with Editor ID `npc`: the first in FormID
/// order. Looked for once a run: what is placed does not change.
fn placed_npc(rt: &nvf_play::script::Runtime, npc: &str) -> Result<FormId, String> {
    static FOUND: Mutex<BTreeMap<u32, Option<FormId>>> = Mutex::new(BTreeMap::new());
    let base = form(&rt.game, npc).ok_or_else(|| format!("no NPC {npc:?}"))?;
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    let at = *found.entry(base.0).or_insert_with(|| rt.game.world.placed.refs.iter().filter(|(_, p)| p.base == base && p.cell.is_some()).map(|(id, _)| *id).min());
    at.ok_or_else(|| format!("{npc} is placed nowhere"))
}

/// A console line on the server's game.
fn run(rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, line: &str) -> Result<String, String> {
    nvf_play::script::with_world(rt, sim, |rt| rt.game.run_console_line(line, fnv_game::game::RunCtx::default())).map(|r| r.value.unwrap_or_else(|| "ran".into()))
}

/// A player pressed a button of a script's window: for the package that showed it, when it
/// did (module notes).
#[allow(clippy::too_many_arguments)]
fn pressed(windows: &mut BTreeMap<(SessionId, String), String>, host: &mut nvf_lua::Host, w: Who, s: SessionId, id: String, button: String, selected: Option<u32>, input: Option<String>) {
    let Some(package) = windows.remove(&(s, id.clone())) else {
        info!("lua: {} pressed {button:?} on window {id:?}, which no script shows it: dropped", w.name);
        return;
    };
    host.window_closed(&package, s.key(), &id);
    host.emit(Event::Ui { who: w, package, window: id, button, selected, input });
}
