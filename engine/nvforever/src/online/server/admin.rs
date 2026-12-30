//! An online server's commands and its status (private fork, docs/design/online-server.md
//! §26): what its operator types, at its console or in the server window (`nvf-server`,
//! which starts it and writes to its console), and a line of its state every second for
//! the window to show.
//!
//! - **Commands**, one a line on the server's standard input; `help` lists them. A player
//!   is named by its number or the start of its name. A form (`give`, `spawn`) is an
//!   Editor ID or a hex FormID. Answers are `NVF-REPLY <text>` lines on standard output
//!   (and the log). A command a script line runs (`give`, `spawn`, `run`) runs with the
//!   player as the subject: `player` is its actor, and what it gives goes to its game
//!   (`fnv_game::online_fns::PlayerChange`).
//! - **Status**: `NVF-STATUS <json>` on standard output once a second: the uptime, the
//!   frame time, players (name, place, traffic), NPCs, the game's clock and memory.
//!   The public part of it (no places, traffic or roles; no hidden admin) goes to the
//!   server's HTTP port as `GET /status` ([`public_status`], §26.168), for the Discord bot.
//! - **Bots** (`bots <n>`): light network bots (`netbot.exe` beside the server, nvf-net's
//!   load-test client) join this server, each its own process, stopped with `bots stop`
//!   or when the server ends.
//! - **Restart** (`restart`, online-server.md §26.51): the world is kept in the database
//!   (as `save`; [`RESTART_SAVE_WAIT`] at most), then the server quits with
//!   [`RESTART_EXIT`] and tells its players it starts again, so they wait for it and join
//!   it again with no "ended" box. The server window starts it again on that exit code; a
//!   script around a console server may do the same.
//! - **An admin's character tools** (`xp`, `level`, `perk`, `unperk`, `perks`; §26.66):
//!   on the character the server holds (`characters::Kept::grant`), kept and audited,
//!   the player's game sent its whole character. An admin in the game types them in the
//!   chat (`/xp 500`, `/perk @Bob Toughness`; `@<player>` first names another player,
//!   else it is the admin's own): `online::chat` hands them here ([`from_chat`]), they
//!   run as the operator's and the answer goes to that admin's chat.
//! - **Teleport** (`tp <player> <where>`; in the chat `/tp`, `/goto`, `/bring`; §26.139):
//!   the place is worked out by `server::teleport`, the player's game told
//!   (`Life::SpawnAt` with no kit) and its arrival taken by the authority.
//! - **Points** (`point <player> <name>`; in the chat `/point <name>`, `/points`; §26.266):
//!   the place an admin stands at, kept for the quest editor (`server::quests::point`).
//! - **Test aid** `NVF_SERVER_TEST_COMMANDS="<seconds>:<command>;..."`: commands run as if
//!   typed, each that many seconds after the server started taking them (the smoke
//!   scenarios with netbots, `tools/smoke/scenarios.toml` `online-*`).
//!
//! Log: `admin: ...`.

use crate::online::OnlineState;
use nvf_net::net::PlayerId;
use bevy::prelude::*;
use fnv_sim::FormId;
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;

/// The prefix of an answer line (module notes).
pub const REPLY: &str = "NVF-REPLY";
/// The prefix of a status line.
pub const STATUS: &str = "NVF-STATUS";
/// Seconds between status lines.
const STATUS_EVERY: f32 = 1.0;
/// The exit code of a server that quits to start again (`restart`; `nvf-server` has the
/// same number) [design].
pub const RESTART_EXIT: u8 = 75;
/// The most seconds a `restart` waits for the world's save before it quits anyway.
const RESTART_SAVE_WAIT: f32 = 30.0;

/// The server's port and the most players it takes, for the status line (set as it
/// starts hosting).
static PORT: std::sync::OnceLock<(u16, usize)> = std::sync::OnceLock::new();

/// The server starts hosting on `port`, taking up to `max` players.
pub fn hosting(port: u16, max: usize) {
    let _ = PORT.set((port, max));
}

/// The server's cap of players (0 before it hosts).
pub(in crate::online) fn max_players() -> u32 {
    PORT.get().map_or(0, |p| p.1 as u32)
}

/// The test aid's variable (module notes).
const COMMANDS_ENV: &str = "NVF_SERVER_TEST_COMMANDS";

/// The test aid's commands, by the seconds after the start they run at (module notes);
/// a part without `<seconds>:` is left out.
fn scripted(text: &str) -> Vec<(f32, String)> {
    let mut out: Vec<(f32, String)> = text
        .split(';')
        .filter_map(|p| {
            let (at, line) = p.split_once(':')?;
            Some((at.trim().parse().ok()?, line.trim().to_string()))
        })
        .filter(|(_, l): &(f32, String)| !l.is_empty())
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// The commands' state (module notes).
#[derive(Resource, Default)]
pub struct Admin {
    /// The lines read from standard input (a thread reads them).
    lines: Option<Mutex<Receiver<String>>>,
    started: bool,
    /// The test aid's commands still to run, and when the commands began (seconds).
    script: Vec<(f32, String)>,
    began: f32,
    /// The frames since the last status line, and their time.
    frames: u32,
    frame_secs: f32,
    /// Their work: from the frame's first schedule to its last, without the runner's wait
    /// between frames ([`frame_began`], [`frame_ended`]); and when this frame began.
    work_secs: f64,
    began_at: Option<std::time::Instant>,
    last_status: f32,
    /// Each player's traffic at the last status line (sent, heard bytes).
    traffic: BTreeMap<u8, (u64, u64)>,
    /// The bots started (`bots`).
    bots: Vec<std::process::Child>,
    /// A `restart` asked: when, and the world's snapshots taken before it (it quits once
    /// one more is taken).
    restart: Option<(f32, u32)>,
    /// The game data `tp` reads places' names from (the server's `WorldData`).
    data: Option<super::teleport::Data>,
    /// Players `tp` sent somewhere this frame: their arrival there is right (§26.139).
    trips: Vec<(nvf_net::sessions::SessionId, nvf_net::net::Place, [f32; 3])>,
    /// A new build ready (§26.169, `server::update`): the countdown to its restart.
    update: Option<Countdown>,
}

/// A new build's countdown (`server::update`).
struct Countdown {
    /// The build's name; for quests with new dialogue (`server::quests`), who asked.
    id: String,
    quests: bool,
    /// When the server restarts for it (the commands' clock, seconds).
    at: f32,
    /// The warnings still to give, seconds before `at`, most first.
    left: Vec<u32>,
}

impl Countdown {
    fn new(id: String, quests: bool, now: f32) -> Countdown {
        let warn = super::update::warn_seconds();
        Countdown { id, quests, at: now + warn as f32, left: super::update::warnings(warn) }
    }

    /// What the server restarts for.
    fn what(&self) -> String {
        if self.quests {
            format!("the quests' new dialogue (asked by {})", self.id)
        } else {
            format!("build {}", self.id)
        }
    }
}

/// Tell every player a text of the server's (`server::lang`), in each one's language.
fn tell_all(online_state: &OnlineState, sessions: &crate::online::Sessions, key: &str, with: &[(&str, &dyn std::fmt::Display)]) {
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    for (id, _) in online_state.peers.slots() {
        if let Some(s) = sessions.session(id) {
            let l = online_state.langs.get(&s).map_or(super::lang::ENGLISH, String::as_str);
            link.send_to(s, nvf_net::repl::pack_notice(&super::lang::text(l, key, with)));
        }
    }
}

impl Drop for Admin {
    fn drop(&mut self) {
        stop_bots(&mut self.bots);
    }
}

fn stop_bots(bots: &mut Vec<std::process::Child>) {
    for mut b in bots.drain(..) {
        let _ = b.kill();
        let _ = b.wait();
    }
}

/// An answer to the operator (module notes), or to the admin whose chat command runs
/// ([`CAPTURE`]).
pub(in crate::online) fn reply(text: impl AsRef<str>) {
    for line in text.as_ref().lines() {
        let taken = CAPTURE.with(|c| c.borrow_mut().as_mut().map(|(_, v)| v.push(line.to_string())).is_some());
        if !taken {
            println!("{REPLY} {line}");
        }
        info!("admin: {line}");
    }
}

thread_local! {
    /// The admin (its account) whose chat command runs ([`admin`]), and its answers, kept
    /// for its chat.
    static CAPTURE: std::cell::RefCell<Option<(String, Vec<String>)>> = const { std::cell::RefCell::new(None) };
}

/// The commands an admin in the game may type in the chat (module notes), and their
/// arguments' least count without a player named.
const CHAT_COMMANDS: &[(&str, usize)] = &[("xp", 1), ("level", 1), ("perk", 1), ("unperk", 1), ("perks", 0), ("give", 1), ("tp", 1), ("goto", 1), ("bring", 1), ("point", 1), ("points", 0)];

/// Admins' chat commands not yet run: (session, its player's number, the line).
static FROM_CHAT: Mutex<Vec<(nvf_net::sessions::SessionId, u8, String)>> = Mutex::new(Vec::new());

/// The chat's admin command `words` (without its `/`) of `session` (an admin's, checked
/// by `online::chat`), its player number `slot`: `None` when it is none of
/// [`CHAT_COMMANDS`]; else it runs this frame and its answer goes to that chat.
pub(in crate::online) fn from_chat(session: nvf_net::sessions::SessionId, slot: u8, words: &str) -> Option<()> {
    let word = words.split_whitespace().next()?.to_ascii_lowercase();
    CHAT_COMMANDS.iter().any(|(w, _)| *w == word).then(|| FROM_CHAT.lock().unwrap_or_else(|e| e.into_inner()).push((session, slot, words.trim().to_string())))
}

/// An admin's chat line as the console's: `@<player>` first names the player, else it
/// is the admin's own (`slot`). `Err`: what to tell it. The teleports (§26.139): `/tp
/// @<player>` alone goes to that player, `/goto <player>` the same, `/bring <player>`
/// brings it to the admin.
fn chat_line(words: &str, slot: u8) -> Result<String, String> {
    let mut it = words.split_whitespace();
    let word = it.next().unwrap_or_default().to_ascii_lowercase();
    let rest: Vec<&str> = it.collect();
    match (word.as_str(), rest.as_slice()) {
        ("tp", [w]) if w.starts_with('@') && w.len() > 1 => return Ok(format!("tp {slot} {w}")),
        ("goto", [w]) => return Ok(format!("tp {slot} @{}", w.trim_start_matches('@'))),
        ("bring", [w]) => return Ok(format!("tp {} @{slot}", w.trim_start_matches('@'))),
        ("goto" | "bring", _) => return Err(format!("/{word} <player>")),
        ("points", _) => return Ok("points".into()),
        ("point", ["remove", _, ..]) => return Ok(format!("point {}", rest.join(" "))),
        // Its own place only: a name may be anything.
        ("point", [_, ..]) => return Ok(format!("point {slot} {}", rest.join(" "))),
        _ => {}
    }
    let (who, rest) = match rest.split_first() {
        Some((w, more)) if w.starts_with('@') && w.len() > 1 => (w[1..].to_string(), more),
        _ => (slot.to_string(), rest.as_slice()),
    };
    let least = CHAT_COMMANDS.iter().find(|(w, _)| *w == word).map_or(0, |c| c.1);
    if rest.len() < least {
        return Err(CHAT_HELP.into());
    }
    Ok(format!("{word} {who} {}", rest.join(" ")).trim().to_string())
}

/// What an admin's chat commands are (module notes).
pub(in crate::online) const CHAT_HELP: &str = "Commands: /god [on|off], /fly [on|off|<speed>], /hide [on|off], /xp [@player] <amount>, /level [@player] <level>, /perk [@player] <perk>, /unperk [@player] <perk>, /perks [@player], /give [@player] <item> [count], /tp [@player] <place|x y z>, /tp @<player>, /goto <player>, /bring <player>, /point <name>, /point remove <name>, /points";

/// The server's load order and a line for each plugin moved or left out, for `plugins`.
static LOAD_ORDER: std::sync::OnceLock<(Vec<String>, Vec<String>)> = std::sync::OnceLock::new();

/// The server opened `plugins` (load order); `notes`: those moved after their masters or
/// left out (online-server.md §26.19).
pub fn note_load_order(plugins: Vec<String>, notes: Vec<String>) {
    let _ = LOAD_ORDER.set((plugins, notes));
}

/// The commands, for `help`.
const HELP: &str = "commands:
  help                              this list
  status                            players, NPCs, frame time, memory
  players                           who is on the server, and where
  say <text>                        words on every player's screen
  tell <player> <text>              words on one player's screen
  kick <player>                     send a player away
  mute <player>                     nobody hears that player's voice chat (until unmute or a restart)
  unmute <player>                   that player is heard again
  voice                             the voice chat: on or off, its range, who is muted, packets passed on
  give <player> <item> [count]      an item into a player's inventory
  xp <player> <amount>              give a player XP on the server's character (below 0: take it, not under its level's)
  level <player> <level>            XP up to that level (its game levels up, the perks chosen there)
  perk <player> <perk>              one rank more of a perk or trait (Editor ID, FormID or its name)
  unperk <player> <perk>            take a perk away (every rank)
  perks <player>                    a player's level, XP and perks as the server holds them
  tp <player> <where>               teleport a player: @<player> (beside it), x y z (in its own place), a cell (Editor ID, FormID or name), a reference (Editor ID or FormID) or a map marker's name
  spawn <form> [count] [at <player>]  an NPC, a creature or an item beside a player (the first one without `at`)
  run [on <player>] <script line>   a console line on the server's game (`player` is the player)
  time                              the game's date and hour
  time <hour>                       set the hour (0 to 24)
  time +<hours>                     move the game's clock on: respawns, cell resets and timers run out
  respawn                           the world's respawn clocks: what comes back, and when
  respawn now <reference>|all       bring it back now, seen or not
  events                            the server's events (a dungeon's door): shut or open, and until when
  event open|close|reset <name>     open or shut an event now; reset: as if it never ran
  houses                            the players' houses: for sale or whose, and until when paid
  house info|evict|log <name>       a house's owner and guests; take it from its owner; its log
  house give <name> <player>        give a house for sale to a player in the world
  house paid <name> <days>          set its paid time to that many days from now (a check)
  factions                          the players' own factions: members and leader
  faction info|disband <name>       a faction's figures and members; end it
  captures                          the points the factions capture: whose, when their loot comes
  capture give <point> <faction>    a point to a faction without a capture
  capture free|loot <point>         make a point nobody's; its loot now
  capture reload                    read the points' file again
  vendors                           the merchants' rules: goods, caps, prices, the next restock
  restock <rule>|all                restock those merchants now
  rules reload                      read the files of loot, vendors, events, safe-zones and spawn-points again, after one was changed by hand
  net                               each player's queues (state, operations, bulk): items, KB, oldest wait; the limits
  cells                             which cells run, each player's and the start place's
  plugins                           the load order, and the plugins moved or left out
  bots <count> [seconds] [spacing]  light network bots join this server (netbot.exe)
  bots stop                         the bots leave
  save                              keep the world in the database now
  update                            a new build put on the server (nvfo-publish.exe): whether one waits
  update now|cancel                 restart for it now, or drop it (no restart)
  quests                            who may put quests on the server from nvf-editor.exe
  quests add|remove <name>          give an author a key of their own (into quest-authors.toml), or take it back
  points                            the places marked for quests, and where they are
  point <player> <name>             mark where that player stands for the quest editor, or move the mark there (/point <name> in the chat)
  point remove <name>               take a mark away
  quests restarts <name> on|off     whether that author may have the server restart for new dialogue (off at first)
  bank <player>                     a character's bank account: its balance and last lines (also a kept character's name, or #<id>)
  bank log <player> [N]             its journal's last N lines (10), from the database
  bank give|take <player> <caps> [reason]  put caps in or take them out of an account (kept, with the reason)
  bank freeze|unfreeze <player> [reason]   no deposits or withdrawals on an account, or again
  bank check                        each account's caps against its journal and the server's
  bank stats                        the bank's settings, accounts, caps and fees of the last day
  bank place <player> [base]        put a bank terminal down in front of a player (kept; base: [bank] terminal-base)
  bank remove <reference>|<player>  take a placed bank terminal away (a player: the nearest within 300 units)
  bank terminals                    the bank's terminals: where they stand and where from (esp, placed, config)
  bank plugin [--update]            write NVFOnlineBank.esp (NVFBankTerminal, NVFBankVault, NVFBanker bases) into the server's mods folder
  bank vault <player> <bank>        what a character keeps in its vault at a bank (NVFBankVault...)
  bank vault-place <player> [bank]  put a bank's vault down in front of a player (kept; bank: NVFBankVault...)
  bank vault-remove <reference>     take a placed vault away (what players keep there stays)
  bank vaults                       the placed vaults: where they stand
  bank bankers                      the bankers: their bank, where they stand, where from (esp, config, placed)
  bank banker <actor> [bank]        make an actor a banker (its number, Editor ID or @<player>: the nearest); bank: its cell's
  bank banker-remove <reference>    a banker bank banker named is none now
  lang reload                       read the server's page texts (server/lang/*.toml) again
  orphans                           the containers' rows no container has now (none is deleted)
  orphans clear confirm             delete those rows, the database copied beside it first
  suspects                          characters kept before whose progression the rules do not fit
  admins                            the admins (server.toml's admins and this run's)
  lua                               the server's Lua packages: on or off, time, memory, errors, commands
  lua reload [<package>|all]        read a package (or all) again without a restart; a broken one leaves the old running
  lua off <package>                 turn a package off until it is reloaded
  lua run <package> <code>          run a line of Lua in a package (its answer printed)
  admin <player> on|off             make a player an admin, or not, for this run
  god <player> [on|off]             godmode for an admin: no damage (without on/off: switch it)
  fly <player> [on|off|<speed>]     an admin flies through everything, x5 its run or <speed> (1 to 20); without on/off: switch it
  hide <player> [on|off]            an admin is invisible to the other players and to NPCs (without on/off: switch it)
  npc                               the NPCs' strength: health and damage multipliers
  npc health|damage <x>             change one now (0.1 to 10; 1: the game's own)
  npc schedule on|off|<hour>        NPCs' daily routine: on, off (10:00 all day) or held at an hour
  restart                           keep the world, then start the server again (the players wait for it)
  stop                              end the server";

/// What `fly`'s word asks (§26.154), the player now flying at `now` times its run or not:
/// `Some(None)` to walk, `Some(Some(x))` to fly at x; `None`: not a word it takes. No word
/// switches it ([`crate::online::roles::FLY_SPEED`]).
pub(in crate::online) fn fly_word(word: Option<&str>, now: Option<u8>) -> Option<Option<u8>> {
    use crate::online::roles::FLY_SPEED;
    match word.map(str::to_ascii_lowercase).as_deref() {
        None => Some(if now.is_some() { None } else { Some(FLY_SPEED) }),
        Some("on") => Some(Some(FLY_SPEED)),
        Some("off") => Some(None),
        Some(n) => n.parse::<f32>().ok().filter(|x| x.is_finite() && *x >= 1.0).map(|x| Some(x.round().min(255.0) as u8)),
    }
}

/// The notice on an admin's screen for its flying (§26.154).
pub(in crate::online) fn fly_notice(speed: Option<u8>) -> String {
    match speed {
        Some(x) => format!("Flying on (x{})", x.clamp(1, crate::online::roles::FLY_SPEED_MAX)),
        None => "Flying off".to_string(),
    }
}

/// The notice on an admin's screen for its invisibility (§26.154).
pub(in crate::online) fn hide_notice(on: bool) -> &'static str {
    if on {
        "Invisible: other players and NPCs do not see you"
    } else {
        "Visible again"
    }
}

/// The player `who` names: its number, or the start of its name (one only).
pub(super) fn player_named(online_state: &OnlineState, who: &str) -> Result<u8, String> {
    if let Ok(id) = who.parse::<u8>() {
        return online_state.peers.slot(id).is_some().then_some(id).ok_or_else(|| format!("no player {id}"));
    }
    let low = who.to_lowercase();
    let found: Vec<u8> = online_state.peers.slots().filter(|(_, p)| p.name.to_lowercase().starts_with(&low)).map(|(id, _)| id).collect();
    match found.as_slice() {
        [id] => Ok(*id),
        [] => Err(format!("no player named {who:?}")),
        _ => Err(format!("{who:?} names {} players: give more of the name or the number", found.len())),
    }
}

/// A form `name` names: a hex FormID (`0x` or eight digits) or an Editor ID.
fn form_named(game: &fnv_game::Game<'_>, name: &str) -> Option<FormId> {
    let hex = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")).or((name.len() == 8).then_some(name));
    if let Some(id) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
        return Some(FormId(id));
    }
    game.data.by_edid(name)
}

/// A perk (or trait) `text` names: its Editor ID, a hex FormID, or its name in the game
/// (any case; the start of one name, when only one starts so).
fn perk_named(game: &fnv_game::Game<'_>, text: &str) -> Result<FormId, String> {
    if let Some(f) = form_named(game, text).filter(|f| game.data.perks.contains_key(f)) {
        return Ok(f);
    }
    let low = text.to_lowercase();
    let mut by_name: Vec<(FormId, &str)> = game.data.perks.iter().filter(|(_, d)| d.name.to_lowercase() == low).map(|(f, d)| (*f, d.name.as_str())).collect();
    if by_name.is_empty() {
        by_name = game.data.perks.iter().filter(|(_, d)| !d.name.is_empty() && d.name.to_lowercase().starts_with(&low)).map(|(f, d)| (*f, d.name.as_str())).collect();
    }
    by_name.sort();
    match by_name.as_slice() {
        [(f, _)] => Ok(*f),
        [] => Err(format!("no perk {text:?}")),
        many => {
            let names: Vec<&str> = many.iter().take(6).map(|(_, n)| *n).collect();
            Err(format!("{text:?} names {} perks ({}{}): give its Editor ID", many.len(), names.join(", "), if many.len() > 6 { ", ..." } else { "" }))
        }
    }
}

/// What [`admin`] reads of what runs where ([`Active`]).
type Running<'w> = (
    Option<Res<'w, crate::world::Streamer>>,
    Option<Res<'w, nvf_play::phys::PhysState>>,
    Option<Res<'w, crate::world::WorldData>>,
    Option<Res<'w, nvf_play::Location>>,
    Option<Res<'w, nvf_play::player::Player>>,
);

/// Each frame on a server (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn admin(
    time: Res<Time<Real>>,
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, mut sessions: ResMut<crate::online::Sessions>,
    mut admin: ResMut<Admin>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut exit: MessageWriter<AppExit>,
    (streamer, phys, world, loc, player): Running,
    mut vet: ResMut<crate::online::ServerChecks>,
) {
    let chars = &mut *chars;
    // Added by the server only (`online::server`).
    let start = start_place(sim.as_deref(), loc.as_deref(), player.as_deref());
    let active = Active { streamer: streamer.as_deref(), phys: phys.as_deref(), world: world.as_ref().map(|w| w.world), start };
    let admin = &mut *admin;
    admin.data = world.as_ref().map(|w| (w.lo, w.schema, w.index));
    if !admin.started {
        admin.started = true;
        let (tx, rx) = channel();
        admin.lines = Some(Mutex::new(rx));
        std::thread::Builder::new()
            .name("admin-stdin".into())
            .spawn(move || {
                let mut line = String::new();
                while matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
                    if tx.send(std::mem::take(&mut line)).is_err() {
                        break;
                    }
                }
            })
            .ok();
        info!("admin: the server takes commands on its console (help lists them) and writes its status every {STATUS_EVERY} s");
        admin.script = nvf_play::online_aid(COMMANDS_ENV).map(|t| scripted(&t)).unwrap_or_default();
        admin.began = time.elapsed_secs();
        if !admin.script.is_empty() {
            info!("admin: {} commands from {COMMANDS_ENV} (a test aid)", admin.script.len());
        }
    }
    let now = time.elapsed_secs();
    admin.frames += 1;
    admin.frame_secs += time.delta_secs();
    let mut lines: Vec<String> = admin.lines.as_ref().and_then(|l| l.lock().ok()).map(|l| l.try_iter().collect()).unwrap_or_default();
    let due = admin.script.iter().take_while(|(at, _)| now - admin.began >= *at).count();
    lines.extend(admin.script.drain(..due).map(|(_, l)| l));
    let online_state = &mut *online_state;
    // Admins' chat commands (module notes): as the operator's, answered in their chat.
    let chat: Vec<_> = std::mem::take(&mut *FROM_CHAT.lock().unwrap_or_else(|e| e.into_inner()));
    for (session, slot, words) in chat {
        if !sessions.live(session) || !crate::online::roles::is_admin(&sessions, session) {
            continue;
        }
        let who = sessions.name(session).unwrap_or_default().to_string();
        CAPTURE.with(|c| *c.borrow_mut() = Some((who.clone(), Vec::new())));
        match chat_line(&words, slot) {
            Ok(line) => {
                info!("admin: {who} in the chat > {line}");
                if let Err(e) = command(&line, online_state, chars, &mut sessions, &mut persist, admin, sim.as_deref_mut(), script.as_deref_mut()) {
                    reply(format!("error: {e}"));
                }
            }
            Err(e) => reply(e),
        }
        let answer = CAPTURE.with(|c| c.borrow_mut().take()).map(|c| c.1).unwrap_or_default();
        if let Some(link) = online_state.link.as_ref() {
            for l in answer {
                link.send_to(session, nvf_net::repl::pack_chat(&nvf_net::repl::Chat::Line { channel: nvf_net::repl::chat_channel::GLOBAL, from: "Server".into(), text: l }));
            }
        }
    }
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        info!("admin: > {line}");
        if line.eq_ignore_ascii_case("cells") {
            for l in cells_report(online_state, sim.as_deref(), script.as_deref(), &active) {
                reply(l);
            }
            continue;
        }
        match command(line, online_state, chars, &mut sessions, &mut persist, admin, sim.as_deref_mut(), script.as_deref_mut()) {
            Ok(Some(Stop { restart: false })) => {
                reply("the server stops");
                super::scripting::stopping(false);
                stop_bots(&mut admin.bots);
                exit.write(AppExit::Success);
            }
            Ok(Some(Stop { restart: true })) if admin.restart.is_none() => {
                super::scripting::stopping(true);
                persist.snapshot.now = true;
                admin.restart = Some((now, persist.snapshot.taken));
                reply("the server restarts: the world is kept first, then the players are told to wait for it");
            }
            Ok(Some(Stop { restart: true })) => reply("the server is restarting already"),
            Ok(None) => {}
            Err(e) => reply(format!("error: {e}")),
        }
    }
    // A new build ready (§26.169): the players warned, then a restart, as `restart`.
    if let Some(id) = super::update::take_ready() {
        reply(format!("update: build {id} is ready: the server restarts in {} (update now / update cancel)", super::update::time_text(super::update::warn_seconds())));
        admin.update = Some(Countdown::new(id, false, now));
    }
    // New dialogue from a quests' author who may ask for it (§26.264): the same, unless the
    // server restarts already.
    if let Some(who) = super::quests::take_restart().filter(|_| admin.update.is_none() && admin.restart.is_none()) {
        let c = Countdown::new(who, true, now);
        reply(format!("quests: the server restarts for {} in {} (update now / update cancel)", c.what(), super::update::time_text(super::update::warn_seconds())));
        admin.update = Some(c);
    }
    if let Some(c) = admin.update.as_mut() {
        let remaining = (c.at - now).max(0.0);
        if remaining > 0.0 && !online_state.peers.is_empty() {
            if c.left.iter().any(|&t| remaining <= t as f32) {
                c.left.retain(|&t| (t as f32) < remaining);
                let secs = remaining.ceil() as u32;
                let (key, n) = if secs >= 60 { ("update.soon-min", secs.div_ceil(60)) } else { ("update.soon-sec", secs) };
                tell_all(online_state, &sessions, key, &[("n", &n)]);
                info!("update: the players are told the server restarts in {}", super::update::time_text(secs));
            }
        } else {
            let (what, quests) = (c.what(), c.quests);
            admin.update = None;
            if admin.restart.is_none() {
                info!("update: {what}: the server restarts for it now");
                super::scripting::stopping(true);
                persist.snapshot.now = true;
                admin.restart = Some((now, persist.snapshot.taken));
                reply(format!("update: {what}: the world is kept, then the server restarts{}", if quests { "" } else { " and the window puts the new files in place" }));
            }
        }
    }
    // The players `tp` sent: their arrival is the server's own (§26.139).
    for (session, place, feet) in admin.trips.drain(..) {
        vet.authority.expect(session, place, feet, now);
    }
    // A restart quits once the world is kept (module notes).
    if let Some((asked, before)) = admin.restart {
        let kept = persist.snapshot.taken > before && !persist.snapshot.holding();
        if kept || now - asked >= RESTART_SAVE_WAIT {
            if !kept {
                warn!("admin: the world's save did not come in {RESTART_SAVE_WAIT} s: the server restarts without it");
            }
            info!("admin: the server restarts (exit code {RESTART_EXIT})");
            admin.restart = None;
            online_state.restarting = true;
            stop_bots(&mut admin.bots);
            exit.write(AppExit::from_code(RESTART_EXIT));
        }
    }
    // The bots that ended by themselves.
    admin.bots.retain_mut(|b| !matches!(b.try_wait(), Ok(Some(_))));
    if now - admin.last_status >= STATUS_EVERY {
        let secs = (now - admin.last_status).max(1e-3);
        admin.last_status = now;
        let status = status(online_state, &sessions, admin, sim.as_deref(), script.as_deref(), now, secs, &active);
        println!("{STATUS} {status}");
        super::content_http::set_status(public_status(&status).to_string());
        admin.frames = 0;
        admin.frame_secs = 0.0;
        admin.work_secs = 0.0;
    }
}

/// A frame begins (`First`): its work is timed from here ([`Admin::work_secs`]).
pub(super) fn frame_began(mut admin: ResMut<Admin>) {
    admin.began_at = Some(std::time::Instant::now());
}

/// A frame's work ends (`Last`). `frame_ms` in the status line is the time between frames
/// (`Time::delta`): at a set tick rate the runner sleeps out the rest of each frame, so it
/// says the tick (33.3 ms at 30), not the work, until the work is longer. `work_ms` is the
/// work alone (online-server.md §26.60).
pub(super) fn frame_ended(mut admin: ResMut<Admin>) {
    if let Some(t) = admin.began_at.take() {
        admin.work_secs += t.elapsed().as_secs_f64();
    }
}

/// `stop` or `restart` asked (the server's exit is written by [`admin`]).
struct Stop {
    restart: bool,
}

/// Run one command line (module notes).
#[allow(clippy::too_many_arguments)]
fn command(line: &str, online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, sessions: &mut crate::online::Sessions, persist: &mut crate::online::PersistenceQueue, admin: &mut Admin, sim: Option<&mut nvf_play::sim::SimState>, script: Option<&mut nvf_play::script::ScriptState>) -> Result<Option<Stop>, String> {
    let (word, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, r)| (w, r.trim()));
    let args: Vec<&str> = rest.split_whitespace().collect();
    let link = || online_state.link.as_ref().filter(|l| l.is_host()).ok_or("the server is not hosting yet");
    match word.to_ascii_lowercase().as_str() {
        "help" | "?" => {
            reply(HELP);
            for (name, admin_only, help) in super::scripting::commands() {
                reply(format!("  {name:<33} {help}{} (a script's)", if admin_only { "" } else { "; players too, /" }));
            }
        }
        "lua" => super::scripting::console(line),
        "status" => {
            reply(format!("{} of {} players, {} bots started", online_state.peers.len(), PORT.get().map_or(0, |p| p.1), admin.bots.len()));
            reply(format!("script cells loaded {}; memory {} MB", script.as_ref().and_then(|s| s.rt.as_ref()).map_or(0, |rt| rt.game.loaded_cells.len()), crate::online::areas::private_mb().unwrap_or(0)));
        }
        "plugins" => {
            let (list, notes) = LOAD_ORDER.get().ok_or("the plugins are not open yet")?;
            for (i, p) in list.iter().enumerate() {
                reply(format!("{i:>3}  {p}"));
            }
            for n in notes {
                reply(n.clone());
            }
        }
        "net" => {
            let l = link()?;
            let limits = l.limits();
            reply(format!(
                "limits: state {} items / {} KB, operations {} / {} KB, bulk {} / {} KB; ticks that left packets waiting: {}",
                limits.state.items, limits.state.bytes / 1024, limits.ops.items, limits.ops.bytes / 1024, limits.bulk.items, limits.bulk.bytes / 1024, l.deferred_ticks()
            ));
            let queues = l.queues();
            if queues.is_empty() {
                reply("nobody is on the server");
            }
            for q in queues {
                let name = online_state.peers.slot(q.id).map_or("", |p| p.name.as_str());
                let [s, o, b] = q.lanes;
                reply(format!(
                    "{:>3}  {}  state {} / {} KB ({} ms)  operations {} / {} KB ({} ms)  bulk {} / {} KB ({} ms){}",
                    q.id, if name.is_empty() { "(not logged in)" } else { name }, s.items, s.bytes / 1024, s.oldest_ms, o.items, o.bytes / 1024, o.oldest_ms, b.items, b.bytes / 1024, b.oldest_ms, if q.doomed { "  (being sent away: a queue ran over)" } else { "" }
                ));
            }
        }
        "players" => {
            if online_state.peers.is_empty() {
                reply("nobody is on the server");
            }
            for (id, p) in &online_state.peers {
                let at = p.samples.back().map(|(_, s)| place_text(s, script.as_deref())).unwrap_or_else(|| "nowhere yet".into());
                reply(format!("{id:>3}  {}  {at}{}", if p.name.is_empty() { "(not logged in)" } else { p.name.as_str() }, if p.lost { "  (lost)" } else { "" }));
            }
        }
        "suspects" => {
            let list = &chars.characters.suspects;
            if list.is_empty() {
                reply("no suspect characters found this run (each is checked at its first load)");
            }
            for (name, lines) in list {
                reply(format!("{name}: {}", lines.join("; ")));
            }
        }
        "admins" => {
            let list = crate::online::roles::admins();
            reply(if list.is_empty() { "no admins (admins in server.toml, or admin <player> on)".to_string() } else { format!("admins: {}", list.join(", ")) });
        }
        "admin" if args.len() == 2 => {
            let on = match args[1].to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("admin <player> on|off".into()),
            };
            let id = player_named(online_state, args[0])?;
            let account = sessions.account_in(id).ok_or("the player is not logged in")?.to_string();
            crate::online::roles::set_admin(&account, on);
            reply(format!("{account} is {} an admin (this run)", if on { "now" } else { "no longer" }));
        }
        "god" if (1..=2).contains(&args.len()) => {
            let id = player_named(online_state, args[0])?;
            let account = sessions.account_in(id).ok_or("the player is not logged in")?.to_string();
            let on = match args.get(1).map(|a| a.to_ascii_lowercase()) {
                None => !crate::online::roles::is_god_name(&account),
                Some(a) if a == "on" => true,
                Some(a) if a == "off" => false,
                Some(_) => return Err("god <player> [on|off]".into()),
            };
            crate::online::roles::set_god(&account, on)?;
            link()?.send_reliable(Some(id), nvf_net::repl::pack_notice(if on { "Godmode on" } else { "Godmode off" }));
            reply(format!("godmode {} for {account}", if on { "on" } else { "off" }));
        }
        "fly" if (1..=2).contains(&args.len()) => {
            let id = player_named(online_state, args[0])?;
            let account = sessions.account_in(id).ok_or("the player is not logged in")?.to_string();
            let speed = fly_word(args.get(1).copied(), crate::online::roles::fly_speed_name(&account)).ok_or("fly <player> [on|off|<speed>]")?;
            crate::online::roles::set_fly(&account, speed)?;
            link()?.send_reliable(Some(id), nvf_net::repl::pack_notice(&fly_notice(speed)));
            reply(match speed {
                Some(x) => format!("{account} flies (x{x} its run)", x = x.clamp(1, crate::online::roles::FLY_SPEED_MAX)),
                None => format!("{account} walks again"),
            });
        }
        "hide" if (1..=2).contains(&args.len()) => {
            let id = player_named(online_state, args[0])?;
            let account = sessions.account_in(id).ok_or("the player is not logged in")?.to_string();
            let on = match args.get(1).map(|a| a.to_ascii_lowercase()) {
                None => !crate::online::roles::is_hidden_name(&account),
                Some(a) if a == "on" => true,
                Some(a) if a == "off" => false,
                Some(_) => return Err("hide <player> [on|off]".into()),
            };
            crate::online::roles::set_hidden(&account, on)?;
            link()?.send_reliable(Some(id), nvf_net::repl::pack_notice(hide_notice(on)));
            reply(format!("{account} is {} the other players", if on { "invisible to" } else { "seen again by" }));
        }
        "npc" if args.is_empty() => {
            let (health, damage) = crate::online::npc_strength();
            reply(format!("NPCs' health x{health}, NPCs' damage to players x{damage} (npc health|damage <x> changes one); daily routine {} (npc schedule on|off|<hour>)", crate::online::npc_schedule_text()));
        }
        "npc" if args.len() == 2 && args[0].eq_ignore_ascii_case("schedule") => {
            crate::online::set_npc_schedule(crate::online::parse_npc_schedule(args[1])?);
            reply(format!("NPCs' daily routine {} (each takes it within some 10 s; server.toml's npc-schedule keeps it over a restart)", crate::online::npc_schedule_text()));
        }
        "npc" if args.len() == 2 => {
            let m = args[1].parse::<f64>().ok().filter(|m| m.is_finite()).ok_or("npc health|damage <x>: x is a number from 0.1 to 10")?;
            let m = crate::online::npc_strength_clamp(m);
            match args[0].to_ascii_lowercase().as_str() {
                "health" => crate::online::set_npc_strength(Some(m), None),
                "damage" => crate::online::set_npc_strength(None, Some(m)),
                _ => return Err("npc health|damage <x>, npc schedule on|off|<hour>".into()),
            }
            let (health, damage) = crate::online::npc_strength();
            reply(format!("NPCs' health x{health}, NPCs' damage to players x{damage} (from now on)"));
        }
        "say" if !rest.is_empty() => {
            let link = link()?;
            for (id, _) in online_state.peers.slots() {
                link.send_reliable(Some(id), nvf_net::repl::pack_notice(&format!("Server: {rest}")));
            }
            reply(format!("said to {} players: {rest}", online_state.peers.len()));
        }
        "tell" if args.len() >= 2 => {
            let id = player_named(online_state, args[0])?;
            let text = rest[args[0].len()..].trim();
            link()?.send_reliable(Some(id), nvf_net::repl::pack_notice(&format!("Server: {text}")));
            reply(format!("said to {}: {text}", online_state.peers[&PlayerId::from(id)].name));
        }
        "kick" if args.len() == 1 => {
            let id = player_named(online_state, args[0])?;
            let name = online_state.peers[&PlayerId::from(id)].name.clone();
            link()?;
            // Its session ends (`sessions::kick`): from now nothing of it is taken, nobody
            // is its admin, and a new player in its slot is another session.
            let session = sessions.session(id).ok_or_else(|| format!("{name} is leaving already"))?;
            if crate::online::server::sessions::kick(online_state, sessions, session, "by the server's operator") {
                reply(format!("{name} (player {id}) was sent away"));
            } else {
                return Err(format!("{name} is not connected"));
            }
        }
        "mute" | "unmute" if args.len() == 1 => {
            let id = player_named(online_state, args[0])?;
            let name = online_state.peers[&PlayerId::from(id)].name.clone();
            let mute = word.eq_ignore_ascii_case("mute");
            if crate::online::server::voice::set_muted(&name, mute) {
                info!("voice: {name} {} by the server's operator", if mute { "muted" } else { "unmuted" });
                reply(format!("{name}: {}", if mute { "muted, nobody hears its voice" } else { "heard again" }));
            } else {
                reply(format!("{name} was {} already", if mute { "muted" } else { "not muted" }));
            }
        }
        "voice" => {
            let (on, range) = crate::online::server::voice::server_voice();
            reply(format!("voice chat {} (heard out to {range} units)", if on { "on" } else { "off" }));
            let muted = crate::online::server::voice::MUTED.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect::<Vec<_>>();
            reply(format!("muted: {}", if muted.is_empty() { "nobody".to_string() } else { muted.join(", ") }));
            let (passed, dropped) = link()?.voice_counts();
            reply(format!("voice packets passed on {passed}, dropped {dropped} (off, muted, too many)"));
        }
        "give" if (2..=3).contains(&args.len()) => {
            let id = player_named(online_state, args[0])?;
            let count: i32 = args.get(2).map_or(Ok(1), |c| c.parse().map_err(|_| format!("not a count: {c}")))?;
            online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?;
            let (sim, rt) = game(sim, script)?;
            let item = form_named(&rt.game, args[1]).ok_or_else(|| format!("no form {:?}", args[1]))?;
            // On the player's character, the server's truth, as one operation
            // (`server::ops`, §26.45: kept in the database at once); its game is told.
            let session = sessions.session(id).ok_or("the player is leaving")?;
            gm_give(online_state, chars, &mut *persist, sessions, sim, session, item, count, "gm give")?;
            reply(format!("gave {count} x {} to {}", rt.game.data.name(item), online_state.peers[&PlayerId::from(id)].name));
        }
        "xp" | "level" | "perk" | "unperk" if args.len() >= 2 => {
            let id = player_named(online_state, args[0])?;
            let session = sessions.session(id).ok_or("the player is leaving")?;
            let name = online_state.peers[&PlayerId::from(id)].name.clone();
            let actor = online_state.peers.stand_in(session);
            let (sim, rt) = game(sim, script)?;
            let what = rest[args[0].len()..].trim();
            use crate::online::server::characters::Grant;
            let grant = match word.to_ascii_lowercase().as_str() {
                "xp" if args.len() == 2 => Grant::Xp(what.parse::<f64>().ok().filter(|n| n.is_finite() && n.abs() < 1e9).ok_or_else(|| format!("not an amount of XP: {what}"))?),
                "level" if args.len() == 2 => Grant::Level(what.parse().map_err(|_| format!("not a level: {what}"))?),
                "perk" => Grant::Perk(perk_named(&rt.game, what)?),
                "unperk" => Grant::Unperk(perk_named(&rt.game, what)?),
                w => return Err(format!("{w} <player> {}", if w == "xp" { "<amount>" } else { "<level>" })),
            };
            let by = CAPTURE.with(|c| c.borrow().as_ref().map(|(w, _)| format!("admin {w} in the chat"))).unwrap_or_else(|| "the server's operator".into());
            let done = chars.characters.grant(session, actor, rt, sim, grant, &by)?;
            reply(format!("{name}: {done}"));
        }
        "perks" if args.len() == 1 => {
            let id = player_named(online_state, args[0])?;
            let session = sessions.session(id).ok_or("the player is leaving")?;
            let name = online_state.peers[&PlayerId::from(id)].name.clone();
            let c = chars.characters.progression_of(session).ok_or("its character is not known here yet")?;
            let (level, xp) = (c.level, c.xp);
            let (_, rt) = game(sim, script)?;
            let list: Vec<String> = c
                .perks
                .iter()
                .map(|(p, r)| {
                    let d = rt.game.data.perks.get(p);
                    let n = d.map_or_else(|| p.to_string(), |d| d.name.clone());
                    let max = d.map_or(1, |d| d.ranks.max(1));
                    if max > 1 { format!("{n} {r}/{max}") } else { n }
                })
                .collect();
            reply(format!("{name}: level {}, {xp} XP; {} perk(s): {}", level.map_or("?".into(), |l| l.to_string()), list.len(), if list.is_empty() { "none".into() } else { list.join(", ") }));
        }
        "tp" if args.len() >= 2 => {
            let id = player_named(online_state, args[0])?;
            let name = online_state.peers[&PlayerId::from(id)].name.clone();
            let session = sessions.session(id).ok_or_else(|| format!("{name} is leaving"))?;
            // A dead player's game would come back to life there: the respawn's work.
            if chars.life.holds_dead(session) {
                return Err(format!("{name} is dead: it comes back by its respawn"));
            }
            let sim = sim.ok_or("the world is not loaded yet")?;
            let to = rest[args[0].len()..].trim();
            let trip = super::teleport::destination(online_state, sim, admin.data, id, to)?;
            let link = link()?;
            link.send_to(session, nvf_net::repl::pack_life(&nvf_net::repl::Life::SpawnAt { world: trip.world, interior: trip.interior, pos: trip.feet, yaw: trip.yaw, kit: Vec::new() }));
            link.send_to(session, nvf_net::repl::pack_notice("An admin moved you"));
            admin.trips.push((session, trip.place(), trip.feet));
            let by = CAPTURE.with(|c| c.borrow().as_ref().map(|(w, _)| format!("admin {w}"))).unwrap_or_else(|| "the server's operator".into());
            info!("admin: {name} teleported to {} ({:.0}, {:.0}, {:.0}) by {by}", trip.what, trip.feet[0], trip.feet[1], trip.feet[2]);
            reply(format!("{name} goes to {}", trip.what));
        }
        "spawn" if !args.is_empty() => {
            let (form, more) = (args[0], &args[1..]);
            let (count, more) = match more.first().and_then(|c| c.parse::<u32>().ok()) {
                Some(n) => (n.clamp(1, 50), &more[1..]),
                None => (1, more),
            };
            let id = match more {
                [] => online_state.peers.slots().next().map(|(id, _)| id).ok_or("nobody is on the server to spawn beside")?,
                ["at", who] => player_named(online_state, who)?,
                _ => return Err("spawn <form> [count] [at <player>]".into()),
            };
            let actor = online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?;
            let (sim, rt) = game(sim, script)?;
            let base = form_named(&rt.game, form).ok_or_else(|| format!("no form {form:?}"))?;
            let made = run_as(rt, sim, actor, &format!("player.PlaceAtMe {base} {count}"))?;
            reply(format!("spawned {count} x {} beside {}: {made}", rt.game.data.name(base), online_state.peers[&PlayerId::from(id)].name));
        }
        "run" if !args.is_empty() => {
            let (actor, line) = match args.as_slice() {
                ["on", who, ..] => {
                    let id = player_named(online_state, who)?;
                    let skip = rest.find(who).map_or(0, |i| i + who.len());
                    (Some(online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?), rest[skip..].trim())
                }
                _ => (None, rest),
            };
            let (sim, rt) = game(sim, script)?;
            let ran = match actor {
                Some(a) => run_as(rt, sim, a, line)?,
                None => nvf_play::script::with_world(rt, sim, |rt| rt.game.run_console_line(line, fnv_game::game::RunCtx::default())).map(|r| r.value.unwrap_or_else(|| "ran".into()))?,
            };
            reply(format!("{line} >> {ran}"));
        }
        "time" if args.is_empty() => {
            let sim = sim.ok_or("no world yet")?;
            reply(clock_text(&sim.world)?);
        }
        "time" if args.len() == 1 && args[0].starts_with('+') => {
            let hours: f64 = args[0][1..].parse().ok().filter(|h: &f64| *h > 0.0 && *h <= 24.0 * 365.0).ok_or("time +<hours>, more than 0 and at most a year")?;
            let sim = sim.ok_or("no world yet")?;
            // The players' games take the server's clock (`take_clock`).
            sim.world.advance_hours(hours).map_err(|e| format!("{e:?}"))?;
            reply(format!("the clock moved on {hours} h: {}", clock_text(&sim.world)?));
        }
        "respawn" if args.is_empty() => {
            let players = crate::online::respawn::players(online_state);
            let (sim, rt) = game(sim, script)?;
            let lines = nvf_play::script::with_world(rt, sim, |rt| respawn_lines(&rt.game, &players));
            for l in lines {
                reply(l);
            }
        }
        "respawn" if args.len() == 2 && args[0].eq_ignore_ascii_case("now") => {
            let (sim, rt) = game(sim, script)?;
            let which = if args[1].eq_ignore_ascii_case("all") { None } else { Some(form_named(&rt.game, args[1]).ok_or_else(|| format!("no reference {:?}", args[1]))?) };
            let n = nvf_play::script::with_world(rt, sim, |rt| {
                let game = &mut rt.game;
                let hours = crate::online::respawn::hours(game);
                let due: Vec<(FormId, fnv_sim::respawn_clocks::ClockKind)> = game.respawn_pending(hours).into_iter().filter(|p| which.is_none_or(|w| w == p.reference)).map(|p| (p.reference, p.kind)).collect();
                let mut n = 0;
                for (r, kind) in due {
                    if let Some(done) = game.respawn_object(r, kind) {
                        crate::online::respawn::after_reset(chars, game, &done, "the operator's respawn now");
                        n += 1;
                    }
                }
                n
            });
            reply(format!("{n} objects back as authored"));
        }
        "events" if args.is_empty() => {
            for l in crate::online::events::shown() {
                reply(l);
            }
        }
        "houses" if args.is_empty() => {
            for l in crate::online::housing::shown() {
                reply(l);
            }
        }
        "house" if args.len() >= 2 => crate::online::housing::ask(rest)?,
        "house" => reply(crate::online::housing::USAGE),
        "factions" if args.is_empty() => {
            for l in crate::online::factions::shown_list() {
                reply(l);
            }
        }
        "faction" if args.len() >= 2 => crate::online::factions::ask(rest)?,
        "faction" => reply(crate::online::factions::USAGE),
        "captures" if args.is_empty() => {
            for l in crate::online::captures::shown() {
                reply(l);
            }
        }
        "capture" if !args.is_empty() => crate::online::captures::ask(rest)?,
        "capture" => reply(crate::online::captures::USAGE),
        "vendors" if args.is_empty() => {
            for l in crate::online::vendors::shown() {
                reply(l);
            }
        }
        "restock" if args.len() == 1 => {
            reply(crate::online::vendors::ask(args[0])?);
        }
        "event" if args.len() == 2 && matches!(args[0].to_ascii_lowercase().as_str(), "open" | "close" | "reset") => {
            use crate::online::events::Ask;
            let what = match args[0].to_ascii_lowercase().as_str() {
                "open" => Ask::Open,
                "close" => Ask::Close,
                _ => Ask::Reset,
            };
            reply(crate::online::events::ask(args[1], what)?);
        }
        "time" if args.len() == 1 => {
            let hour: f32 = args[0].parse().ok().filter(|h| (0.0..=24.0).contains(h)).ok_or("time <hour>, 0 to 24")?;
            let sim = sim.ok_or("no world yet")?;
            let (id, _) = sim.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR).ok_or("no GameHour in the plugins")?;
            sim.world.set_global(id, hour).map_err(|e| format!("{e:?}"))?;
            reply(format!("the hour is {hour}"));
        }
        "bots" if args.first() == Some(&"stop") => {
            let n = admin.bots.len();
            stop_bots(&mut admin.bots);
            reply(format!("{n} bot processes stopped"));
        }
        "bots" if !args.is_empty() => {
            let count: u32 = args[0].parse().ok().filter(|n| (1..=200).contains(n)).ok_or("bots <count 1 to 200> [seconds] [spacing]")?;
            let secs: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(600);
            let spacing: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2048);
            let port = PORT.get().map(|p| p.0).ok_or("the server is not hosting yet")?;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(if cfg!(windows) { "netbot.exe" } else { "netbot" });
            if !exe.is_file() {
                return Err(format!("{} is not there", exe.display()));
            }
            // The bots' own test aids (`NVF_NETBOT_*`) are this server's environment's; they
            // log in with this server's password for them (`keys::netbot_password`). Bots
            // playing an action script (`NVF_NETBOT_SCRIPT`, a test aid) have their lines
            // in this server's log, one a step (online-server.md §26.49).
            let scripted = std::env::var_os("NVF_NETBOT_SCRIPT").is_some();
            let mut child = std::process::Command::new(&exe)
                .args([format!("localhost:{port}"), count.to_string(), secs.to_string(), spacing.to_string()])
                .env("NVF_NETBOT_PASSWORD", crate::online::server::keys::netbot_password())
                .stdin(std::process::Stdio::null())
                .stdout(if scripted { std::process::Stdio::piped() } else { std::process::Stdio::null() })
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("{} did not start: {e}", exe.display()))?;
            if let Some(out) = child.stdout.take() {
                std::thread::spawn(move || {
                    use std::io::BufRead;
                    for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                        info!("{line}");
                    }
                });
            }
            admin.bots.push(child);
            reply(format!("{count} bots join for {secs} s, {spacing} units apart"));
        }
        "bank" if !args.is_empty() => {
            use crate::online::server::bank;
            // The account named: a player on the server first (its number, the start of
            // its name), else the bank's own names (`bank::Banks::account_named`).
            let who = match args[0].to_ascii_lowercase().as_str() {
                "log" | "give" | "take" | "freeze" | "unfreeze" | "vault" => args.get(1).copied(),
                "check" | "stats" | "place" | "remove" | "terminals" | "plugin" | "vault-place" | "vault-remove" | "vaults" | "banker" | "bankers" | "banker-remove" => None,
                _ => Some(args[0]),
            };
            let online = who.and_then(|w| player_named(online_state, w).ok()).and_then(|id| sessions.session(id)).and_then(|s| chars.characters.public_of(s).map(|a| (s, a)));
            let actors = crate::online::server::ops::Live::actors_of(&online_state.peers, sessions);
            match args[0].to_ascii_lowercase().as_str() {
                "plugin" => {
                    reply(bank_plugin(args.get(1).is_some_and(|a| a.eq_ignore_ascii_case("--update") || a.eq_ignore_ascii_case("update")))?);
                    return Ok(None);
                }
                "place" | "remove" | "terminals" | "vault-place" | "vault-remove" | "vaults" | "banker" | "bankers" | "banker-remove" => {
                    let (sim, rt) = game(sim, script)?;
                    for l in bank_terminals(&args, online_state, chars, sim, rt)? {
                        reply(l);
                    }
                    return Ok(None);
                }
                _ => {}
            }
            let world = sim.map(|s| &mut s.world);
            for l in bank::command(&args, bank::Console { ops: &mut persist.ops, kept: &mut chars.characters, world, actors, online })? {
                reply(l);
            }
        }
        "lang" if args.first().is_some_and(|a| a.eq_ignore_ascii_case("reload")) => {
            for line in super::lang::reload() {
                reply(line);
            }
        }
        "save" => {
            persist.snapshot.now = true;
            reply("the world is kept in the database now");
        }
        "orphans" if args.is_empty() => reply(orphans_text(&online_state.stash.orphans)),
        "orphans" if args.first().is_some_and(|a| a.eq_ignore_ascii_case("clear")) => {
            if args.len() != 2 || args[1] != ORPHANS_WORD {
                // Without the word it only shows them (nothing deleted).
                reply(format!("{}
  nothing deleted (the word was not given)", orphans_text(&online_state.stash.orphans)));
                return Ok(None);
            }
            reply(clear_orphans(online_state, chars, persist, sim.as_deref())?);
        }
        "update" if args.is_empty() => reply(match (&admin.update, super::update::on()) {
            (Some(c), _) => format!("{} waits: the server restarts for it (update now / update cancel)", c.what()),
            (None, true) => format!("no new build waits; one may be put here (update-key set, players warned {} s before)", super::update::warn_seconds()),
            (None, false) => "updates are off (server.toml update-key)".to_string(),
        }),
        "update" if args.first().is_some_and(|a| a.eq_ignore_ascii_case("now")) => match admin.update.as_mut() {
            Some(c) => {
                c.at = f32::NEG_INFINITY;
                c.left.clear();
                reply(format!("{}: the server restarts for it now", c.what()));
            }
            None => reply("no new build waits"),
        },
        "update" if args.first().is_some_and(|a| a.eq_ignore_ascii_case("cancel")) => match admin.update.take() {
            Some(c) => {
                tell_all(online_state, sessions, "update.cancelled", &[]);
                if c.quests {
                    reply(format!("no restart: {} waits for the server's next start", c.what()));
                } else {
                    super::update::cancel();
                    reply(format!("build {} dropped: no restart (the files sent stay for the next publish)", c.id));
                }
            }
            None => reply("no new build waits"),
        },
        "quests" => reply(super::quests::console(rest)?),
        "rules" if rest.eq_ignore_ascii_case("reload") => reply(super::rules::reload(&nvf_quests::rows::SORTS.into())?),
        "points" => reply(super::quests::points()?),
        "point" if args.len() >= 2 && args[0].eq_ignore_ascii_case("remove") => reply(super::quests::point_remove(rest[args[0].len()..].trim())?),
        "point" if args.len() >= 2 => {
            let id = player_named(online_state, args[0])?;
            let st = online_state.peers[&PlayerId::from(id)].samples.back().map(|(_, s)| *s).ok_or("the player is not in the world yet")?;
            let (_, rt) = game(sim, script)?;
            let at = FormId(match st.place {
                nvf_net::net::Place::Exterior(w) => w,
                nvf_net::net::Place::Interior(c) => c,
            });
            let cell = rt.game.data.edid_of.get(&at).cloned().ok_or("this place has no Editor ID, so a quest cannot name it")?;
            let by = CAPTURE.with(|c| c.borrow().as_ref().map(|(w, _)| w.clone())).unwrap_or_default();
            reply(super::quests::point(rest[args[0].len()..].trim(), cell, rt.game.data.name(at), st.feet, st.yaw.to_degrees(), by)?);
        }
        "stop" | "quit" | "exit" => return Ok(Some(Stop { restart: false })),
        "restart" => return Ok(Some(Stop { restart: true })),
        w if super::scripting::command(w).is_some() => super::scripting::console(line),
        _ => return Err(format!("{line:?}: not a command, or not its arguments (help lists them)")),
    }
    Ok(None)
}

/// The plugin of the bank's own bases (§26.83): `bank plugin` writes it into the server's
/// home `mods` folder (never the game's), made from the server's FalloutNV.esm.
pub(in crate::online) const BANK_PLUGIN: &str = "NVFOnlineBank.esp";

/// `bank plugin` (§26.83): writes [`BANK_PLUGIN`], a terminal `NVFBankTerminal` (a copy
/// of the game's unlocked desk terminal without its menu items, its own name) and a
/// vault `NVFBankVault` (a copy of the game's empty safe without contents or script), for
/// the owner to place in the GECK. A file already there is not written over.
/// The game's NPC the plugin's banker is copied from: a cashier [observed: FalloutNV.esm,
/// `fnvtool esm inventory`, 0x00158616 "Cashier"].
const BANKER_FROM: &str = "VFSAtomicWranglerCashier";

fn bank_plugin(update: bool) -> Result<String, String> {
    use fnv_esm::edit::{write_bases, NewBase, NewPlugin};
    let master = crate::online::server::plugins::path_of(0).ok_or("no plugins loaded")?;
    if !master.file_name().is_some_and(|n| n.eq_ignore_ascii_case("FalloutNV.esm")) {
        return Err(format!("the first plugin is {}, not FalloutNV.esm", master.display()));
    }
    let dir = fnv_install::EngineHome::user().map(|h| h.mods()).ok_or("no home folder")?;
    // `--update`: a new file beside the one there (§26.105): its bases keep their numbers
    // (the terminal 800, the vault 801), the banker is 802; swapped in by the owner.
    let out = if update { dir.join(BANK_PLUGIN.replace(".esp", ".new.esp")) } else { dir.join(BANK_PLUGIN) };
    if out.exists() {
        return Err(if update {
            format!("{} is there already: move it away to make it again", out.display())
        } else {
            format!("{} is there already (made before, maybe edited in the GECK): `bank plugin --update` writes {} beside it, with the banker's base too", out.display(), BANK_PLUGIN.replace(".esp", ".new.esp"))
        });
    }
    let source = fnv_esm::plugin::Plugin::open(master).map_err(|e| format!("{}: {e}", master.display()))?;
    let bases = [
        NewBase { sig: *b"TERM", from_edid: crate::online::server::bank::TERMINAL_BASE.into(), edid: crate::online::server::bank::ESP_TERMINAL.into(), name: Some("Bank Terminal".into()), drop: vec![*b"SCRI", *b"PNAM"], drop_from: Some(*b"ITXT") },
        NewBase { sig: *b"CONT", from_edid: "LootSafeEmpty".into(), edid: crate::online::server::bank::ESP_VAULT.into(), name: Some("Bank Vault".into()), drop: vec![*b"SCRI", *b"CNTO", *b"COED"], drop_from: None },
        // A banker (§26.105): a copy of a cashier of the game (its look, voice, clothes),
        // without its factions (SNAM), packages (PKID) and script; its conversation is
        // none of its own (lines name their speakers, not this record).
        NewBase { sig: *b"NPC_", from_edid: BANKER_FROM.into(), edid: crate::online::server::bank::ESP_BANKER.into(), name: Some("Banker".into()), drop: vec![*b"SCRI", *b"SNAM", *b"PKID"], drop_from: None },
    ];
    let name = out.file_name().and_then(|n| n.to_str()).unwrap_or(BANK_PLUGIN).to_string();
    let plugin = NewPlugin { name, author: Some("NVForever".into()), description: Some("NVForever online: the bank's terminal, vault and banker bases".into()) };
    let (bytes, ids) = write_bases(&source, &plugin, &bases)?;
    fnv_install::guard_write(&out, None).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&out, &bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    info!("bank: wrote {} ({} bytes): NVFBankTerminal {:08X}, NVFBankVault {:08X}, NVFBanker {:08X}", out.display(), bytes.len(), ids[0], ids[1], ids[2]);
    Ok(if update {
        format!("wrote {} ({} bytes): the bases NVFBankTerminal, NVFBankVault (their numbers as before) and NVFBanker; stop the server, put it in place of {BANK_PLUGIN} (a plugin of yours that has it as a master keeps its references)", out.display(), bytes.len())
    } else {
        format!("wrote {} ({} bytes): the bases NVFBankTerminal, NVFBankVault and NVFBanker, to place in the GECK", out.display(), bytes.len())
    })
}

/// `bank place`, `bank remove` and `bank terminals` (§26.59): a terminal put down is a
/// run-time reference of the world, kept by `placed` (a terminal's row), and named among
/// the bank's (`Banks::placed`, the database's meta `bank-terminals`).
fn bank_terminals(args: &[&str], online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime) -> Result<Vec<String>, String> {
    use crate::online::server::bank;
    let banks = &mut chars.characters.banks;
    let at = |sim: &nvf_play::sim::SimState, r: FormId| sim.world.peek(r).map(|s| (s.cell, s.pos, s.rot)).or_else(|| sim.world.placed.get(r).map(|p| (p.cell, p.pos, p.rot)));
    match (args[0].to_ascii_lowercase().as_str(), args.len()) {
        ("terminals", 1) => {
            let refs = online_state.terminals.refs().to_vec();
            let mut out = vec![format!("{} bank terminals ({} placed by bank place, {} of plugins)", refs.len(), banks.placed.len(), refs.iter().filter(|r| online_state.terminals.source(**r) == "esp").count())];
            for r in refs {
                let where_ = at(sim, FormId(r)).map_or("not in the world".to_string(), |(c, p, _)| format!("in {} at ({:.0}, {:.0}, {:.0})", c.map_or("?".to_string(), |c| sim.ref_name(None, c.0).map_or(format!("{c}"), str::to_string)), p[0], p[1], p[2]));
                out.push(format!("  {r:08X} {} ({})", where_, online_state.terminals.source(r)));
            }
            Ok(out)
        }
        ("place", 2..=3) => {
            let id = player_named(online_state, args[1])?;
            let actor = online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?;
            let settings = bank::settings();
            let base_name = args.get(2).copied().unwrap_or(settings.terminal_base.as_str());
            if base_name.is_empty() {
                return Err("bank place <player> <base>: no base given and [bank] terminal-base is empty".into());
            }
            let base = form_named(&rt.game, base_name).ok_or_else(|| format!("no form {base_name:?}"))?;
            if sim.forms.sig(base) != Some(*b"TERM") {
                return Err(format!("{base_name:?} is not a terminal (TERM)"));
            }
            let (cell, pos, rot) = at(sim, actor).ok_or("the player's body is not in the world")?;
            let yaw = rot[2];
            let pos = [pos[0] + 120.0 * yaw.sin(), pos[1] + 120.0 * yaw.cos(), pos[2]];
            let made = sim.world.place(base, cell, pos, [0.0, 0.0, yaw + std::f32::consts::PI], 1).map_err(|e| format!("{e:?}"))?;
            banks.placed.insert(made.0);
            banks.rev += 1;
            if let Some(store) = chars.characters.store() {
                store.set_meta(bank::META_TERMINALS, chars.characters.banks.placed_meta());
                store.audit("bank place", "admin", &format!("{:08X} ({}) at ({:.0}, {:.0}, {:.0})", made.0, rt.game.data.name(base), pos[0], pos[1], pos[2]));
            }
            info!("bank: a terminal {} placed: {made} in front of {}", rt.game.data.name(base), online_state.peers[&PlayerId::from(id)].name);
            Ok(vec![format!("a bank terminal ({}) placed: {:08X}, in front of {}", rt.game.data.name(base), made.0, online_state.peers[&PlayerId::from(id)].name)])
        }
        ("remove", 2) => {
            let r = match u32::from_str_radix(args[1].trim_start_matches("0x").trim_start_matches("0X"), 16).ok().filter(|r| banks.placed.contains(r)) {
                Some(r) => r,
                None => {
                    let id = player_named(online_state, args[1]).map_err(|_| format!("{:?}: not a placed bank terminal's number nor a player", args[1]))?;
                    let actor = online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?;
                    let (cell, p, _) = at(sim, actor).ok_or("the player's body is not in the world")?;
                    let near = |r: &u32| at(sim, FormId(*r)).filter(|(c, q, _)| *c == cell && (0..3).map(|i| (p[i] - q[i]).powi(2)).sum::<f32>() <= 300.0f32.powi(2));
                    banks.placed.iter().copied().filter(|r| near(r).is_some()).min_by(|a, b| {
                        let d = |r: u32| at(sim, FormId(r)).map_or(f32::MAX, |(_, q, _)| (0..3).map(|i| (p[i] - q[i]).powi(2)).sum::<f32>());
                        d(*a).total_cmp(&d(*b))
                    }).ok_or("no placed bank terminal within 300 units of the player")?
                }
            };
            let _ = sim.world.set_deleted(FormId(r), true);
            banks.placed.remove(&r);
            banks.rev += 1;
            if let Some(store) = chars.characters.store() {
                store.set_meta(bank::META_TERMINALS, chars.characters.banks.placed_meta());
                store.audit("bank remove", "admin", &format!("{r:08X}"));
            }
            info!("bank: the terminal {r:08X} taken away");
            Ok(vec![format!("the bank terminal {r:08X} is taken away")])
        }
        ("bankers", 1) => {
            let list = &online_state.terminals.bankers;
            let mut out = vec![format!("{} bankers ({} of plugins, {} of [bank] bankers, {} by bank banker)", list.len(), list.values().filter(|b| b.source == "esp").count(), list.values().filter(|b| b.source == "config").count(), list.values().filter(|b| b.source == "placed").count())];
            for (r, b) in list {
                let where_ = at(sim, FormId(*r)).map_or("not in the world".to_string(), |(c, p, _)| format!("in {} at ({:.0}, {:.0}, {:.0})", c.map_or("?".to_string(), |c| sim.ref_name(None, c.0).map_or(format!("{c}"), str::to_string)), p[0], p[1], p[2]));
                let state = if rt.game.is_dead(FormId(*r)) { ", dead (the bank is closed until it respawns)" } else { "" };
                out.push(format!("  {r:08X} {} at {} \"{}\" {where_} ({}){state}", sim.ref_name(None, *r).unwrap_or("?"), b.bank, b.shown, b.source));
            }
            let vaults = &chars.characters.banks.cell_vaults;
            if !vaults.is_empty() {
                out.push(format!("vaults of the bankers' cells: {}", vaults.iter().map(|(r, b)| format!("{r:08X} {b}")).collect::<Vec<_>>().join(", ")));
            }
            Ok(out)
        }
        ("banker", 2..=3) => {
            // The actor: a reference's number, an Editor ID (a reference's, or a base's
            // with one reference), or `@<player>`: the actor nearest that player.
            let who = args[1];
            let r = if let Some(p) = who.strip_prefix('@') {
                let id = player_named(online_state, p)?;
                let actor = online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?;
                let (cell, pos, _) = at(sim, actor).ok_or("the player's body is not in the world")?;
                sim.world
                    .placed
                    .by_cell
                    .get(&cell.ok_or("the player is in no cell")?)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|r| *r != actor && matches!(sim.forms.sig(sim.world.placed.get(*r).map_or(FormId(0), |p| p.base)).as_ref(), Some(b"NPC_" | b"CREA")))
                    .chain(sim.world.created().filter(|(r, s)| *r != actor && !s.deleted() && matches!(sim.forms.sig(s.base).as_ref(), Some(b"NPC_" | b"CREA")) && !rt.game.is_online_actor(*r)).map(|(r, _)| r))
                    .filter_map(|r| at(sim, r).filter(|(c, ..)| *c == cell).map(|(_, p, _)| (r, (0..3).map(|i| (p[i] - pos[i]).powi(2)).sum::<f32>())))
                    .filter(|(_, d)| *d <= 300.0f32.powi(2))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(r, _)| r)
                    .ok_or_else(|| format!("no actor within 300 units of {p}"))?
            } else if let Some(r) = u32::from_str_radix(who.trim_start_matches("0x").trim_start_matches("0X"), 16).ok().filter(|_| who.len() >= 6) {
                FormId(r)
            } else {
                let refs: Vec<FormId> = sim.world.placed.refs.iter().filter(|(_, p)| p.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(who))).map(|(r, _)| *r).collect();
                let refs = if refs.is_empty() {
                    let base = rt.game.data.by_edid(who).ok_or_else(|| format!("no form {who:?}"))?;
                    sim.world.placed.refs.iter().filter(|(_, p)| p.base == base).map(|(r, _)| *r).collect()
                } else {
                    refs
                };
                match refs.as_slice() {
                    [one] => *one,
                    [] => return Err(format!("{who:?}: no reference of it in the world")),
                    many => return Err(format!("{who:?} has {} references: name one by its number, or every one with [bank] bankers = [\"{who}\"]", many.len())),
                }
            };
            if !matches!(sim.forms.sig(sim.base_of(r.0).unwrap_or(FormId(0))).as_ref(), Some(b"NPC_" | b"CREA")) {
                return Err(format!("{r} is not an actor"));
            }
            let bank_id = match args.get(2) {
                Some(b) if b.to_ascii_lowercase().starts_with(&bank::ESP_VAULT.to_ascii_lowercase()) => b.to_string(),
                Some(b) => return Err(format!("a bank's name starts with {} (NVFBankVaultPrimm), got {b:?}", bank::ESP_VAULT)),
                None => {
                    let cell = at(sim, r).and_then(|(c, ..)| c).ok_or("the actor is in no cell")?;
                    bank::bank_of_cell(rt.game.data.edid_of.get(&cell).ok_or("its cell has no Editor ID: name the bank (bank banker <actor> NVFBankVault...)")?)
                }
            };
            banks.placed_bankers.insert(r.0, bank_id.clone());
            banks.rev += 1;
            if let Some(store) = chars.characters.store() {
                store.set_meta(bank::META_BANKERS, chars.characters.banks.bankers_meta());
                store.audit("bank banker", "admin", &format!("{:08X} {bank_id}", r.0));
            }
            let name = sim.ref_name(None, r.0).unwrap_or("?").to_string();
            info!("bank: {name} ({:08X}) is a banker of {bank_id}", r.0);
            let mut out = vec![format!("{name} ({:08X}) is a banker of {bank_id}: a talk with it opens the bank (its own talk in a player's game: /bank beside it)", r.0)];
            if r.0 >> 24 == 0xFF {
                out.push("note: an actor made at run time (spawn) may not be there after a restart; a plugin's or the world's own actor is".into());
            }
            Ok(out)
        }
        ("banker-remove", 2) => {
            let r = u32::from_str_radix(args[1].trim_start_matches("0x").trim_start_matches("0X"), 16).ok().filter(|r| banks.placed_bankers.contains_key(r)).ok_or_else(|| format!("{:?}: not a banker bank banker named (bank bankers lists them; a plugin's or [bank] bankers' stay)", args[1]))?;
            banks.placed_bankers.remove(&r);
            banks.rev += 1;
            if let Some(store) = chars.characters.store() {
                store.set_meta(bank::META_BANKERS, chars.characters.banks.bankers_meta());
                store.audit("bank banker-remove", "admin", &format!("{r:08X}"));
            }
            Ok(vec![format!("{r:08X} is no banker now")])
        }
        ("vaults", 1) => {
            let mut out = vec![format!("{} vaults placed by bank vault-place (a plugin's NVFBankVault containers are vaults too)", banks.placed_vaults.len())];
            for (r, b) in &banks.placed_vaults {
                let where_ = at(sim, FormId(*r)).map_or("not in the world".to_string(), |(c, p, _)| format!("in {} at ({:.0}, {:.0}, {:.0})", c.map_or("?".to_string(), |c| sim.ref_name(None, c.0).map_or(format!("{c}"), str::to_string)), p[0], p[1], p[2]));
                out.push(format!("  {r:08X} {b} {where_}"));
            }
            Ok(out)
        }
        ("vault-place", 2..=3) => {
            let id = player_named(online_state, args[1])?;
            let actor = online_state.peers[&PlayerId::from(id)].actor.ok_or("the player has no body here yet")?;
            let settings = bank::settings();
            let bank_id = args.get(2).map_or_else(|| bank::ESP_VAULT.to_string(), |b| b.to_string());
            if !bank_id.to_ascii_lowercase().starts_with(&bank::ESP_VAULT.to_ascii_lowercase()) {
                return Err(format!("a bank's name starts with {} (NVFBankVaultPrimm), got {bank_id:?}", bank::ESP_VAULT));
            }
            // The plugin's vault base when loaded, else the setting's.
            let base = form_named(&rt.game, bank::ESP_VAULT).filter(|b| sim.forms.sig(*b) == Some(*b"CONT")).or_else(|| form_named(&rt.game, &settings.vault_base)).ok_or_else(|| format!("no form {:?}", settings.vault_base))?;
            if sim.forms.sig(base) != Some(*b"CONT") {
                return Err(format!("{:?} is not a container (CONT)", settings.vault_base));
            }
            let (cell, pos, rot) = at(sim, actor).ok_or("the player's body is not in the world")?;
            let yaw = rot[2];
            let pos = [pos[0] + 100.0 * yaw.sin(), pos[1] + 100.0 * yaw.cos(), pos[2]];
            let made = sim.world.place(base, cell, pos, [0.0, 0.0, yaw + std::f32::consts::PI], 1).map_err(|e| format!("{e:?}"))?;
            // Empty: what it shows is each player's own vault.
            if let Ok(inv) = sim.world.inventory_mut(made) {
                *inv = fnv_sim::Inventory::new();
            }
            banks.placed_vaults.insert(made.0, bank_id.clone());
            if let Some(store) = chars.characters.store() {
                store.set_meta(bank::META_VAULTS, chars.characters.banks.vaults_meta());
                store.audit("bank vault-place", "admin", &format!("{:08X} {bank_id} at ({:.0}, {:.0}, {:.0})", made.0, pos[0], pos[1], pos[2]));
            }
            let name = online_state.peers[&PlayerId::from(id)].name.clone();
            info!("bank: a vault {bank_id} placed: {made} in front of {name}");
            if let Some(link) = online_state.link.as_ref() {
                link.send_reliable(None, nvf_net::repl::pack_notice(&format!("Server: a bank vault {bank_id} placed: {:08X}", made.0)));
            }
            Ok(vec![format!("a bank vault {bank_id} ({}) placed: {:08X}, in front of {name}", rt.game.data.name(base), made.0)])
        }
        ("vault-remove", 2) => {
            let r = u32::from_str_radix(args[1].trim_start_matches("0x").trim_start_matches("0X"), 16).ok().filter(|r| banks.placed_vaults.contains_key(r)).ok_or_else(|| format!("{:?}: not a placed vault's number (bank vaults lists them)", args[1]))?;
            let _ = sim.world.set_deleted(FormId(r), true);
            banks.placed_vaults.remove(&r);
            if let Some(store) = chars.characters.store() {
                store.set_meta(bank::META_VAULTS, chars.characters.banks.vaults_meta());
                store.audit("bank vault-remove", "admin", &format!("{r:08X}"));
            }
            info!("bank: the vault {r:08X} taken away (the players' vaults at its bank are kept)");
            Ok(vec![format!("the vault {r:08X} is taken away; what players keep in that bank's vaults stays")])
        }
        _ => Err(bank::USAGE.into()),
    }
}

/// The game's date and hour, in words.
/// The word `orphans clear` must be given to delete (module notes).
const ORPHANS_WORD: &str = "confirm";

/// The containers' rows no container has now, as `orphans` shows them.
fn orphans_text(orphans: &[String]) -> String {
    if orphans.is_empty() {
        return "orphans: no containers' rows name a run-time number no container has now".into();
    }
    format!(
        "orphans: {} containers' rows name a run-time number no container had at start (kept, not used): {}
  `orphans clear {ORPHANS_WORD}` deletes them, the database copied beside it first",
        orphans.len(),
        orphans.join(" ")
    )
}

/// `orphans clear`: the rows of the orphans whose number still names no reference in the
/// world (nor a placed container kept) are deleted, after the whole database is copied to
/// `<database>.bak-orphans-<seconds>` (`nvf_store::Store::forget_owners_after_backup`);
/// those whose number the world has now are kept. What was done, or why nothing was.
fn clear_orphans(online_state: &mut OnlineState, chars: &crate::online::ServerCharacters, persist: &crate::online::PersistenceQueue, sim: Option<&nvf_play::sim::SimState>) -> Result<String, String> {
    let sim = sim.ok_or("the server's world is not running yet")?;
    let store = chars.characters.store().ok_or("the server keeps no database")?;
    let path = crate::online::server::characters::store_path().ok_or("the database's file is not known")?;
    let still = |name: &String| {
        name.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()).is_some_and(|c| FormId(c).is_dynamic() && !persist.placed.is_kept(c) && sim.world.peek(FormId(c)).is_none())
    };
    let (gone, kept): (Vec<String>, Vec<String>) = online_state.stash.orphans.iter().cloned().partition(still);
    if gone.is_empty() {
        return Ok(format!("orphans: none to delete ({} kept: the world has their numbers now)", kept.len()));
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = path.file_name().map_or_else(|| "server.sqlite3".into(), |n| n.to_string_lossy().into_owned());
    let bak = path.with_file_name(format!("{name}.bak-orphans-{secs}"));
    let answer = store.forget_owners_after_backup(bak.clone(), nvf_store::OWNER_CONTAINER, gone.clone(), "operator").recv_timeout(std::time::Duration::from_secs(120));
    let rows = match answer {
        Ok(Ok(rows)) => rows,
        Ok(Err(e)) => return Err(format!("orphans: nothing deleted: {e}")),
        Err(e) => return Err(format!("orphans: no answer from the database's thread ({e}); see its log")),
    };
    info!("orphans: {rows} rows of {} containers deleted ({}); the database before: {}", gone.len(), gone.join(" "), bak.display());
    let left = kept.len();
    online_state.stash.orphans = kept;
    Ok(format!("orphans: {rows} rows of {} containers deleted; the database before them: {}{}", gone.len(), bak.display(), if left > 0 { format!("; {left} kept (the world has their numbers now)") } else { String::new() }))
}

fn clock_text(world: &fnv_sim::World<'_>) -> Result<String, String> {
    let c = world.calendar().map_err(|e| format!("{e:?}"))?;
    Ok(format!("day {} of month {} of year {}, {:02}:{:02} (GameDaysPassed {:.3})", c.day, c.month + 1.0, c.year, c.hour as u32, (c.hour.fract() * 60.0) as u32, c.days_passed))
}

/// The most clocks `respawn` lists.
const RESPAWN_LINES: usize = 60;

/// `respawn`'s lines: each running clock, the soonest first, and what holds it.
fn respawn_lines(game: &fnv_game::Game<'_>, players: &[(nvf_net::net::Place, [f32; 3])]) -> Vec<String> {
    let hours = crate::online::respawn::hours(game);
    let mut pending = game.respawn_pending(hours);
    pending.sort_by(|a, b| a.left.total_cmp(&b.left));
    let mut out = vec![format!(
        "{} respawn clocks (actors {:.0} h, containers {:.0} h, locks {:.0} h, taken items {:.0} h, actors without Respawn {:.0} h, bodies that stay dead {:.0} h)",
        pending.len(),
        hours.died,
        hours.opened,
        hours.unlocked,
        hours.taken,
        hours.unique,
        hours.corpse
    )];
    let placed = game.world.placed;
    let distance = crate::online::respawn::see_distance();
    for p in pending.iter().take(RESPAWN_LINES) {
        let name = game.data.name(placed.get(p.reference).map_or(p.reference, |x| x.base));
        let cell = placed.get(p.reference).and_then(|x| x.cell).map_or_else(|| "?".into(), |c| game.data.name(c));
        let state = if p.left > 0.0 {
            format!("{:.1} h left", p.left)
        } else if let Some(w) = game.respawn_waits(p.reference, p.kind) {
            format!("due, waits: {}", w.word())
        } else if crate::online::respawn::waits_unseen(p.kind) && game.respawn_places(p.reference, p.kind).into_iter().any(|(c, pos)| crate::online::respawn::seen(placed, players, c, pos, distance)) {
            "due, waits: a player sees it".into()
        } else {
            "due".into()
        };
        out.push(format!("  {} {name} ({cell}): {} {:.1} h ago, {state}", p.reference, p.kind.word(), p.hours));
    }
    if pending.len() > RESPAWN_LINES {
        out.push(format!("  and {} more", pending.len() - RESPAWN_LINES));
    }
    let (n, oldest) = crate::online::respawn::litter_summary();
    out.push(format!("{n} dropped items lying (the oldest {oldest:.0} min); they go after {} min unseen", crate::online::respawn::dropped_minutes()));
    let (n, oldest) = crate::online::respawn::piles_summary();
    out.push(format!("{n} ash piles lying (the oldest {oldest:.0} min); they go after {} min (0: with their NPC), emptied ones after 1", crate::online::respawn::ash_minutes()));
    out
}

/// The server's world and game, for a command that needs them.
fn game<'a>(sim: Option<&'a mut nvf_play::sim::SimState>, script: Option<&'a mut nvf_play::script::ScriptState>) -> Result<(&'a mut nvf_play::sim::SimState, &'a mut nvf_play::script::Runtime), String> {
    let sim = sim.ok_or("no world yet")?;
    let rt = script.and_then(|s| s.rt.as_mut()).ok_or("the game's scripts are not running")?;
    Ok((sim, rt))
}

/// Run a console line with `actor` (a player's) as the subject (module notes).
pub(in crate::online) fn run_as(rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, actor: FormId, line: &str) -> Result<String, String> {
    nvf_play::script::with_world(rt, sim, |rt| rt.game.with_subject(actor, |g| g.run_console_line(line, fnv_game::game::RunCtx { self_ref: Some(actor), ..Default::default() }))).map(|r| r.value.unwrap_or_else(|| "ran".into()))
}

/// Where a player's state puts it, in words: the worldspace and cell or the interior.
fn place_text(s: &nvf_net::net::PlayerState, script: Option<&nvf_play::script::ScriptState>) -> String {
    let name = |id: u32| script.and_then(|s| s.rt.as_ref()).map_or_else(|| format!("{id:08X}"), |rt| rt.game.data.name(FormId(id)));
    match s.place {
        nvf_net::net::Place::Interior(c) => format!("{} ({:.0}, {:.0}, {:.0})", name(c), s.feet[0], s.feet[1], s.feet[2]),
        nvf_net::net::Place::Exterior(w) => {
            let (x, y) = fnv_world::cell_of(s.feet[0], s.feet[1]);
            format!("{} cell ({x}, {y})", name(w))
        }
    }
}

/// The living NPCs and creatures placed in the cells loaded for the scripts (those a
/// script or a spawn made are not counted).
fn npcs_loaded(sim: Option<&nvf_play::sim::SimState>, rt: Option<&nvf_play::script::Runtime>) -> usize {
    let (Some(sim), Some(rt)) = (sim, rt) else { return 0 };
    rt.game
        .loaded_cells
        .iter()
        .flat_map(|c| sim.refs.by_cell.get(c).into_iter().flatten())
        .filter(|&&id| {
            let base = sim.world.peek(id).map_or_else(|| sim.refs.get(id).map(|p| p.base), |s| (!s.deleted()).then_some(s.base));
            base.and_then(|b| rt.game.data.sig(b)).is_some_and(|s| &s == b"NPC_" || &s == b"CREA") && !rt.game.extra.get(&id).is_some_and(|e| e.dead)
        })
        .count()
}

/// What runs where: the drawn squares, the physics cells and the scripts' cells
/// (`cells`, the status line).
pub struct Active<'a> {
    streamer: Option<&'a crate::world::Streamer>,
    phys: Option<&'a nvf_play::phys::PhysState>,
    /// The worldspace the drawn squares are in.
    world: Option<u32>,
    /// The server's start place ([`start_place`]).
    start: Option<Spot>,
}

/// Whether a place runs: its cell for the scripts, its square drawn, its physics cell.
#[derive(Clone, Copy, Default)]
struct Runs {
    scripts: bool,
    drawn: bool,
    physics: bool,
}

impl Runs {
    fn any(self) -> bool {
        self.scripts || self.drawn || self.physics
    }

    fn text(self) -> String {
        let yes = |b: bool| if b { "yes" } else { "no" };
        format!("scripts {}, drawn {}, physics {}", yes(self.scripts), yes(self.drawn), yes(self.physics))
    }
}

/// A place: its cell (for the scripts), and outdoors its worldspace and grid square.
#[derive(Clone, Copy)]
struct Spot {
    cell: Option<FormId>,
    outdoors: Option<(u32, (i32, i32))>,
    interior: Option<u32>,
}

impl Active<'_> {
    fn of(&self, at: Spot, rt: Option<&nvf_play::script::Runtime>) -> Runs {
        let scripts = at.cell.is_some_and(|c| rt.is_some_and(|rt| rt.game.loaded_cells.contains(&c)));
        let drawn = match (at.outdoors, at.interior) {
            (Some((w, sq)), _) => self.world == Some(w) && self.streamer.is_some_and(|s| s.interior.is_none() && s.loaded.contains_key(&sq)),
            (None, Some(c)) => self.streamer.is_some_and(|s| s.interior == Some(c) || s.extra_interiors.contains_key(&c)),
            _ => false,
        };
        let physics = self.phys.is_some_and(|p| match (at.outdoors, at.interior) {
            (Some((w, sq)), _) if Some(w) == self.world => p.cells.contains_key(&nvf_play::phys::cells::PhysCell::Exterior(sq.0, sq.1)),
            (Some((w, sq)), _) => p.cells.contains_key(&nvf_play::phys::cells::PhysCell::World(w, sq.0, sq.1)),
            (None, Some(c)) => p.cells.contains_key(&nvf_play::phys::cells::PhysCell::Interior(c)),
            _ => false,
        });
        Runs { scripts, drawn, physics }
    }
}

/// The server's start place (online-server.md §20): where the engine's player place
/// (`Location`, `Player`) was put to start the world, which is no player's.
/// The server gives player `id` `count` of `item` (the `give` command, a game master's
/// spawn, `online::gm`): an item only, one operation on its character (`server::ops`),
/// its game told the server's count.
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn gm_give(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, id: nvf_net::sessions::SessionId, item: FormId, count: i32, kind: &'static str) -> Result<(), String> {
    use crate::online::server::ops::{give_player, Outcome};
    if sim.forms.item(item).is_none() {
        return Err(format!("{item} is not an item"));
    }
    if count <= 0 {
        return Err(format!("not a count: {count}"));
    }
    let actors = crate::online::server::ops::Live::actors_of(&online_state.peers, sessions);
    match give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (id, false), kind, &[(item.0, count)]) {
        Outcome::Done(_) | Outcome::Repeat(_) => {
            chars.characters.recount(id, item.0);
            Ok(())
        }
        Outcome::Refused(why) => Err(why.to_string()),
    }
}

fn start_place(sim: Option<&nvf_play::sim::SimState>, loc: Option<&nvf_play::Location>, player: Option<&nvf_play::player::Player>) -> Option<Spot> {
    let (loc, player) = (loc?, player?);
    Some(match loc.interior {
        Some(c) => Spot { cell: Some(FormId(c)), outdoors: None, interior: Some(c) },
        None => {
            let sq = fnv_world::cell_of(player.feet[0], player.feet[1]);
            let cell = sim.and_then(|sim| sim.world.placed.world_grid.get(&FormId(loc.world)).and_then(|g| g.get(&sq)).copied());
            Spot { cell, outdoors: Some((loc.world, sq)), interior: None }
        }
    })
}

/// A player's place from its state.
fn player_spot(sim: Option<&nvf_play::sim::SimState>, s: &nvf_net::net::PlayerState) -> Spot {
    match s.place {
        nvf_net::net::Place::Interior(c) => Spot { cell: Some(FormId(c)), outdoors: None, interior: Some(c) },
        nvf_net::net::Place::Exterior(w) => {
            let sq = fnv_world::cell_of(s.feet[0], s.feet[1]);
            let cell = sim.and_then(|sim| sim.world.placed.world_grid.get(&FormId(w)).and_then(|g| g.get(&sq)).copied());
            Spot { cell, outdoors: Some((w, sq)), interior: None }
        }
    }
}

/// The `cells` command's lines (module notes).
fn cells_report(online_state: &OnlineState, sim: Option<&nvf_play::sim::SimState>, script: Option<&nvf_play::script::ScriptState>, active: &Active) -> Vec<String> {
    let rt = script.and_then(|s| s.rt.as_ref());
    let name = |c: Option<FormId>| c.map_or_else(|| "no cell".to_string(), |c| rt.map_or_else(|| c.to_string(), |rt| rt.game.data.name(c)));
    // The living NPCs and creatures placed round a place: its 3 x 3 squares outdoors, its
    // cell inside.
    let npcs_round = |spot: Spot| -> usize {
        let (Some(sim), Some(rt)) = (sim, rt) else { return 0 };
        let cells: Vec<FormId> = match spot.outdoors {
            Some((w, (x, y))) => (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (x + dx, y + dy))).filter_map(|sq| sim.world.placed.world_grid.get(&FormId(w)).and_then(|g| g.get(&sq)).copied()).collect(),
            None => spot.cell.into_iter().collect(),
        };
        cells
            .iter()
            .flat_map(|c| sim.refs.by_cell.get(c).into_iter().flatten())
            .filter(|&&id| sim.refs.get(id).and_then(|p| rt.game.data.sig(p.base)).is_some_and(|s| &s == b"NPC_" || &s == b"CREA") && !rt.game.extra.get(&id).is_some_and(|e| e.dead))
            .count()
    };
    let mut out = vec![format!(
        "running: {} script cells, {} drawn squares, {} physics cells",
        rt.map_or(0, |rt| rt.game.loaded_cells.len()),
        active.streamer.map_or(0, |s| s.loaded.len()),
        active.phys.map_or(0, |p| p.cells.len())
    )];
    for (id, p) in &online_state.peers {
        let Some((_, s)) = p.samples.back() else { continue };
        let spot = player_spot(sim, s);
        out.push(format!("player {id} {}: {} {:?}: {}; {} NPCs placed round it (3 x 3)", p.name, name(spot.cell), spot.outdoors.map(|o| o.1), active.of(spot, rt).text(), npcs_round(spot)));
    }
    match active.start {
        Some(sp) => {
            let runs = active.of(sp, rt);
            let near = online_state.peers.values().filter_map(|p| p.samples.back()).any(|(_, s)| {
                let ps = player_spot(sim, s);
                ps.cell == sp.cell || matches!((ps.outdoors, sp.outdoors), (Some((w1, a)), Some((w2, b))) if w1 == w2 && (a.0 - b.0).abs().max((a.1 - b.1).abs()) <= 2)
            });
            let why = match (runs.any(), near) {
                (false, _) => "idle".to_string(),
                (true, true) => "runs: a player is near it".to_string(),
                (true, false) => "RUNS WITH NO PLAYER NEAR IT".to_string(),
            };
            out.push(format!("start place {} {:?}: {}; {why}", name(sp.cell), sp.outdoors.map(|o| o.1), runs.text()));
        }
        None => out.push("start place: none".into()),
    }
    out
}

/// `x` to one decimal (the status line's numbers).
fn tenth(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// The status line's JSON (module notes).
#[allow(clippy::too_many_arguments)]
fn status(online_state: &OnlineState, sessions: &crate::online::Sessions, admin: &mut Admin, sim: Option<&nvf_play::sim::SimState>, script: Option<&nvf_play::script::ScriptState>, now: f32, secs: f32, active: &Active) -> serde_json::Value {
    let traffic: BTreeMap<u8, (u64, u64)> = online_state.link.as_ref().map(|l| l.traffic().into_iter().map(|t| (t.id, (t.sent, t.heard))).collect()).unwrap_or_default();
    // Each player's queues (online-server.md §26.52): items and bytes waiting per lane.
    let queues: BTreeMap<u8, nvf_net::net::Queues> = online_state.link.as_ref().map(|l| l.queues().into_iter().map(|q| (q.id, q)).collect()).unwrap_or_default();
    let (mut q_items, mut q_bytes) = (0usize, 0usize);
    let mut players = Vec::new();
    let (mut up, mut down) = (0u64, 0u64);
    for (id, p) in online_state.peers.slots() {
        let (sent, heard) = traffic.get(&id).copied().unwrap_or_default();
        let (was_sent, was_heard) = admin.traffic.get(&id).copied().unwrap_or((sent, heard));
        let (out, inb) = (sent.saturating_sub(was_sent), heard.saturating_sub(was_heard));
        up += out;
        down += inb;
        let state = p.samples.back().map(|(_, s)| s);
        let q = queues.get(&id).copied().unwrap_or_default();
        let [qs, qo, qb] = q.lanes;
        q_items += qs.items + qo.items + qb.items;
        q_bytes += qs.bytes + qo.bytes + qb.bytes;
        players.push(serde_json::json!({
            "id": id,
            // Its character's public id (§26.57), once its character is loaded.
            "pid": sessions.session(id).and_then(|s| sessions.public(s)),
            "name": if p.name.is_empty() { "(not logged in)" } else { p.name.as_str() },
            "place": state.map(|s| place_text(s, script)),
            "feet": state.map(|s| [s.feet[0].round(), s.feet[1].round(), s.feet[2].round()]),
            "actor": p.actor.map(|a| format!("{:08X}", a.0)),
            "lost": p.lost,
            "admin": sessions.session(id).is_some_and(|s| crate::online::roles::is_admin(sessions, s)),
            "god": sessions.session(id).is_some_and(|s| crate::online::roles::is_god(sessions, s)),
            "fly": sessions.session(id).and_then(|s| crate::online::roles::fly_speed(sessions, s)),
            "hidden": sessions.session(id).is_some_and(|s| crate::online::roles::is_hidden(sessions, s)),
            "session": sessions.session(id).and_then(|s| sessions.phase(s)).map(|p| p.word()),
            "kbs_out": tenth(out as f64 / 1024.0 / f64::from(secs)),
            "kbs_in": tenth(inb as f64 / 1024.0 / f64::from(secs)),
            "queue": { "state": [qs.items, qs.bytes], "ops": [qo.items, qo.bytes], "bulk": [qb.items, qb.bytes], "oldest_ms": qs.oldest_ms.max(qo.oldest_ms).max(qb.oldest_ms) },
        }));
    }
    admin.traffic = traffic;
    let rt = script.and_then(|s| s.rt.as_ref());
    let global = |edid: &str| sim.and_then(|s| s.world.forms.global_by_edid(edid).and_then(|(id, _)| s.world.global(id).ok()));
    let (port, max) = PORT.get().copied().unwrap_or((0, 0));
    serde_json::json!({
        "uptime": f64::from(now).round(),
        "frame_ms": if admin.frames > 0 { tenth(f64::from(admin.frame_secs) / f64::from(admin.frames) * 1000.0) } else { 0.0 },
        "work_ms": if admin.frames > 0 { tenth(admin.work_secs / f64::from(admin.frames) * 1000.0) } else { 0.0 },
        "fps": (f64::from(admin.frames) / f64::from(secs)).round(),
        "port": port,
        "max_players": max,
        "players": players,
        "npcs": npcs_loaded(sim, rt),
        "script_cells": rt.map_or(0, |rt| rt.game.loaded_cells.len()),
        "hour": global(fnv_sim::clock::GAME_HOUR).map(|h| (f64::from(h) * 100.0).round() / 100.0),
        "days": global(fnv_sim::clock::GAME_DAYS_PASSED).map(|d| f64::from(d).floor()),
        "memory_mb": crate::online::areas::private_mb(),
        "kbs_out": tenth(up as f64 / 1024.0 / f64::from(secs)),
        "kbs_in": tenth(down as f64 / 1024.0 / f64::from(secs)),
        "queued_items": q_items,
        "queued_kb": q_bytes / 1024,
        "bots": admin.bots.len(),
        "lua_ms": super::scripting::status_ms().map(|(most, avg)| serde_json::json!({ "most": tenth(most * 10.0) / 10.0, "avg": tenth(avg * 10.0) / 10.0 })),
        "predict": crate::online::predict::predicting(),
        "drawn_squares": active.streamer.map_or(0, |s| s.loaded.len()),
        "physics_cells": active.phys.map_or(0, |p| p.cells.len()),
        "start_place_active": active.start.is_some_and(|sp| active.of(sp, script.and_then(|s| s.rt.as_ref())).any()),
    })
}

/// What anyone may see of the status line (module notes, §26.168): the players in the
/// game by name (not one still logging in, not a hidden admin), how many, the cap, the
/// uptime and the game's clock. Nothing else of `full` goes out.
fn public_status(full: &serde_json::Value) -> serde_json::Value {
    let names: Vec<&str> = full["players"]
        .as_array()
        .map(|ps| {
            ps.iter()
                .filter(|p| !p["hidden"].as_bool().unwrap_or(false) && p["session"].as_str() == Some("playing"))
                .filter_map(|p| p["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    serde_json::json!({
        "online": names.len(),
        "max_players": full["max_players"],
        "players": names,
        "uptime": full["uptime"],
        "hour": full["hour"],
        "days": full["days"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The public status keeps only the players in the game, not a hidden admin, and
    /// none of the admin's fields.
    #[test]
    fn the_public_status_shows_only_who_plays() {
        let full = serde_json::json!({
            "uptime": 3600.0, "max_players": 40, "hour": 14.5, "days": 12.0, "port": 47960, "memory_mb": 900,
            "players": [
                { "name": "Bob", "session": "playing", "hidden": false, "feet": [1.0, 2.0, 3.0], "admin": false },
                { "name": "Ann", "session": "playing", "hidden": true, "admin": true },
                { "name": "(not logged in)", "session": "connected", "hidden": false },
                { "name": "Cid", "session": "synchronizing", "hidden": false },
            ],
        });
        let p = public_status(&full);
        assert_eq!(p, serde_json::json!({ "online": 1, "max_players": 40, "players": ["Bob"], "uptime": 3600.0, "hour": 14.5, "days": 12.0 }));
    }

    /// The test aid's commands, in time order; a part with no time is left out.
    #[test]
    fn scripted_commands_run_in_time_order() {
        let s = scripted("30:stop; 5:bots 3 20 ;oops;12: players ;7:");
        assert_eq!(s, vec![(5.0, "bots 3 20".to_string()), (12.0, "players".to_string()), (30.0, "stop".to_string())]);
    }

    #[test]
    fn the_help_names_every_command_the_parser_takes() {
        for word in ["help", "status", "players", "say", "tell", "kick", "mute", "unmute", "voice", "give", "tp", "spawn", "run", "time", "cells", "plugins", "bots", "save", "bank", "lang", "orphans", "suspects", "npc", "net", "lua", "restart", "update", "quests", "rules", "points", "point", "stop"] {
            assert!(HELP.lines().any(|l| l.trim_start().starts_with(word)), "{word} is not in the help");
        }
    }
}
