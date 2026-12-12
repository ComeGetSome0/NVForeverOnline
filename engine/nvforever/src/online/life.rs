//! A player's death and respawn on an online server (private fork,
//! docs/design/online-server.md §11.1, D5, phase P7). A player whose health runs out is
//! down (`online::downed`) until it respawns: nobody revives it (§26.111).
//!
//! - **Death** is the server's word (server authority, stage 2): a player dies when its
//!   stand-in's health (the truth, `online::holdings`) is gone. The server places a body
//!   where the stand-in stands, a container of its own world ([`BODY`], an empty duffle
//!   bag the data gives: no script, no contents, does not refill), moves everything the
//!   stand-in carries into it (the Pip-Boy, other non-playable items and quest items stay
//!   with it), and tells the client (`Life::Body`) with the spawn points' names, nearest
//!   where it fell first. The client dies if it has not (a god's test,
//!   `NVF_ONLINE_TEST_FORGE=god`) and takes the same items out of its own inventory. A
//!   client's `Life::Fell` is only a hint of where (logged when the server's character
//!   still lives). The body is a shared container like any other: whoever comes first
//!   takes from it. It goes after [`Settings::corpse_minutes`] with what is left, an
//!   empty one after [`EMPTY_AFTER`]; one a restart left standing (the database keeps it,
//!   `server::placed`) is counted from that start. It has no collision
//!   (`nvf_play::phys::set_walked_through`): players, NPCs and shots pass through it, and
//!   it is placed on the ground under a player who died in the air. Nobody revives a
//!   player on a server (`online::downed_body`).
//! - **Respawn** (§26.103). After the server's wait ([`Settings::respawn_seconds`], 120 by
//!   default, told with the body) the downed screen offers the nearest spawn point
//!   ([`nearest`]) and Activate comes back there (`Life::Respawn`); the server, which
//!   keeps the wait itself, answers with where (`Life::SpawnAt`) and the starting kit.
//!   With no spawn points, where the player fell: never the server's start place (§20).
//!   The player's level, perks, skills and quests are as they were; its stand-in is whole
//!   again (health and limbs), and only a player the server holds dead comes back.
//! - **Spawn points** are references of the load order: every one a plugin places whose
//!   own Editor ID, or its base's, starts with [`ESP_POINT`] (the owner's plugin, read by
//!   Editor ID, never by FormID; one initially disabled is left out), and the lines of
//!   `--spawn-points`.
//! - **First join.** A character new to the server (none kept under its name,
//!   `online::characters`) starts at the first-join list's point with the starting kit
//!   (`Life::SpawnAt` without a death); with no list, it stays where its game started
//!   (the server has no player to stand beside, online-server.md §20).
//! - **Settings** (the server's command line): `--spawn-points <file>` and `--first-join
//!   <file>` (one reference a line: an Editor ID or hex FormID, of an XMarker or any
//!   placed reference, then the name the downed screen shows for it, else its cell's or
//!   its own; `#` for comments), `--start-kit <file>` (`<form> <count>` a line),
//!   `--corpse-minutes <n>` (10 by default), `--respawn-seconds <n>` (120 by default).
//!
//! Not yet [design]: a body drawn as the character's corpse (a bag stands for it),
//! the time a body lay before a server restart. Log: `life: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Life};
use nvf_play::loading::TravelRequest;
use nvf_play::Travel;
use fnv_game::quest_targets::{DoorGraph, Place};
use std::sync::OnceLock;

/// A player's body: `NVDuffleBagContainerEmpty`, "Duffle Bag", a container with no
/// contents and no script that does not respawn [observed: FalloutNV.esm CONT 0x000FE2F6,
/// `fnvtool sim containers`] [design: the bag stands for the body until one is drawn].
pub const BODY: FormId = FormId(0x000F_E2F6);

/// A body with nothing in it goes after this long (seconds) [design: time to see it
/// is empty, or to put something back].
pub const EMPTY_AFTER: f32 = 60.0;

/// How often the server looks for bodies it does not count (seconds): those a restart
/// left standing.
const ADOPT_EVERY: f32 = 10.0;

/// A dead player can ask to come back after this long (seconds) when the server says
/// nothing else (`respawn-seconds`) [design: the owner's two minutes, 2026-12-11].
pub const RESPAWN_AFTER: u16 = 120;

/// A placed reference whose Editor ID (its own or its base's) starts with this is a spawn
/// point (any case) [design: the owner places them in a plugin of its own, as the bank's
/// terminals (`bank::ESP_TERMINAL`)].
pub const ESP_POINT: &str = "NVFRespawn";

/// The server takes a respawn asked this much before the wait is over (seconds): the
/// client counts from when it saw its death, a moment after the server did [design].
const WAIT_SLACK: f32 = 2.0;

/// The longest spawn point name offered (characters).
const NAME_MAX: usize = 48;

/// The server's settings (module notes), as the command line gave them.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// Spawn points and the first-join list as written (Editor IDs or hex FormIDs).
    pub spawn_points: Vec<String>,
    pub first_join: Vec<String>,
    /// The starting kit as written: (form, count).
    pub kit: Vec<(String, i32)>,
    pub corpse_minutes: f32,
    /// How long a dead player waits before it can come back (seconds).
    pub respawn_seconds: u16,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// The lines of a settings file: blank lines and `#` comments left out.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty())
}

/// Read the server's settings (main, at start). Errors name the file and the line.
pub fn set_settings(spawn_points: Option<&std::path::Path>, first_join: Option<&std::path::Path>, start_kit: Option<&std::path::Path>, corpse_minutes: f32, respawn_seconds: u16) -> Result<(), String> {
    let read = |p: &std::path::Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let list = |p: Option<&std::path::Path>| -> Result<Vec<String>, String> {
        match p {
            Some(p) => Ok(lines(&read(p)?).map(str::to_string).collect()),
            None => Ok(Vec::new()),
        }
    };
    let (spawn_points, first_join) = (list(spawn_points)?, list(first_join)?);
    let mut kit = Vec::new();
    if let Some(p) = start_kit {
        for l in lines(&read(p)?) {
            let mut w = l.split_whitespace();
            let (Some(form), count) = (w.next(), w.next().map(str::parse::<i32>)) else { continue };
            match count {
                None => kit.push((form.to_string(), 1)),
                Some(Ok(n)) if n > 0 => kit.push((form.to_string(), n)),
                _ => return Err(format!("{}: {l:?}: the count is not a whole number above 0", p.display())),
            }
        }
    }
    let _ = SETTINGS.set(Settings { spawn_points, first_join, kit, corpse_minutes, respawn_seconds });
    Ok(())
}

fn settings() -> Settings {
    SETTINGS.get().cloned().unwrap_or(Settings { corpse_minutes: 10.0, respawn_seconds: RESPAWN_AFTER, ..Default::default() })
}

/// Spawn points (with the names shown), the first-join list and the starting kit as
/// forms.
#[derive(Clone, Default)]
struct Resolved {
    spawns: Vec<FormId>,
    names: std::collections::BTreeMap<FormId, String>,
    first: Vec<FormId>,
    kit: Vec<(FormId, i32)>,
    /// The load order's doors, for the nearest point of a player that fell where none is.
    doors: std::sync::Arc<DoorGraph>,
}

/// The name shown for a plugin's spawn point: its Editor ID after [`ESP_POINT`], `_` as a
/// space (`NVFRespawnGoodsprings`: "Goodsprings"); none when nothing but digits follows.
fn point_name(edid: &str) -> Option<String> {
    let tail = edid.get(ESP_POINT.len()..)?.replace('_', " ");
    let tail = tail.trim();
    (!tail.is_empty() && !tail.chars().all(|c| c.is_ascii_digit())).then(|| tail.to_string())
}

/// A spawn point line: the reference, then its name if one is written.
fn point_line(l: &str) -> (&str, Option<&str>) {
    match l.split_once(char::is_whitespace) {
        Some((r, name)) if !name.trim().is_empty() => (r, Some(name.trim())),
        _ => (l, None),
    }
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Lives {
    /// The client: the server put this player somewhere this visit (a first join, a
    /// return to where it was, a respawn): the syncing screen waits for that trip
    /// (`online::syncing`).
    pub(super) placed: bool,
    /// The server: bodies (reference, its player's name, when made), and each dead
    /// player's spawn point, the nearest where it fell (by session: a new player in a
    /// slot is none of the last one's, stage 5).
    bodies: Vec<(FormId, String, f32)>,
    /// The server: when it last looked for bodies it does not count ([`ADOPT_EVERY`]).
    adopted_at: Option<f32>,
    order: std::collections::BTreeMap<nvf_net::sessions::SessionId, Vec<FormId>>,
    /// The server: where each dead player fell (cell, feet, heading), its place to come
    /// back to with no spawn point.
    fell_at: std::collections::BTreeMap<nvf_net::sessions::SessionId, (FormId, [f32; 3], f32)>,
    /// The server: the players' sessions it holds dead (stage 2), until they come back.
    dead: std::collections::BTreeSet<nvf_net::sessions::SessionId>,
    /// The server: when each dead player died (the wait before it comes back).
    died_at: std::collections::BTreeMap<nvf_net::sessions::SessionId, f32>,
    /// The client: the wait the server told with its body (seconds).
    wait: Option<u16>,
    resolved: Option<Resolved>,
    /// The client: its death was told, its things went to its body, it asked to come
    /// back; the spawn points offered and the one chosen.
    fell_told: bool,
    emptied: bool,
    asked: bool,
    points: Vec<String>,
    choice: usize,
    /// The client: a respawn's trip is asked for, and this player stays dead until its
    /// loading screen is up (frames waited): stood up first, it was seen to get up where it
    /// died and its state there went out before the trip (§26.68).
    revive: Option<u32>,
}

/// Frames a respawn waits for its loading screen before the player gets up all the same
/// (a trip the screen ignores) [design: well past `nvf_play::loading`'s frame or two].
const REVIVE_WAIT_FRAMES: u32 = 30;

impl Lives {
    /// The client asks to come back (`online::downed_body`, Activate pressed).
    pub(super) fn ask_respawn(&mut self) -> bool {
        !std::mem::replace(&mut self.asked, true)
    }

    /// The client's next spawn point (Jump on the downed screen).
    pub(super) fn next_point(&mut self) {
        if !self.points.is_empty() {
            self.choice = (self.choice + 1) % self.points.len();
        }
    }

    /// The client: how long this player waits before it can come back (seconds): the
    /// server's word once its body is told, [`RESPAWN_AFTER`] until then.
    pub(super) fn wait(&self) -> f32 {
        f32::from(self.wait.unwrap_or(RESPAWN_AFTER))
    }

    /// The server: whether it holds `session`'s player dead (until it comes back).
    pub(super) fn holds_dead(&self, session: nvf_net::sessions::SessionId) -> bool {
        self.dead.contains(&session)
    }

    /// What the downed screen offers: the chosen point's name, its place in the list
    /// and the list's length.
    pub(super) fn offered(&self) -> (Option<String>, usize, usize) {
        (self.points.get(self.choice).cloned(), self.choice, self.points.len())
    }
}

/// A spawn point's place: (cell, feet, heading).
fn point_at(world: &fnv_sim::World<'_>, r: FormId) -> Option<(FormId, [f32; 3], f32)> {
    world.placed.get(r).and_then(|p| Some((p.cell?, p.pos, p.rot[2])))
}

/// The spawn point of `spawns` nearest where a player fell (`cell`, `pos`):
///
/// - the nearest one in the same place (the same worldspace, or the same interior cell);
/// - with none there, the way out through the load doors, the fewest doors first: the
///   nearest one of the first place that has any, measured from where its door lets out
///   (a player that fell in a building comes back at the point nearest its door outdoors);
/// - with no place the doors lead to that has one (or nowhere known), the list's first.
///
/// `None` only with no spawn points at all [design].
fn nearest(world: &fnv_sim::World<'_>, doors: &DoorGraph, spawns: &[FormId], fell: Option<(FormId, [f32; 3])>) -> Option<FormId> {
    let mut by_place: std::collections::BTreeMap<Place, Vec<(FormId, [f32; 3])>> = Default::default();
    for r in spawns {
        if let Some((cell, pos, _)) = point_at(world, *r) {
            by_place.entry(Place::of_cell(world.placed, cell)).or_default().push((*r, pos));
        }
    }
    let first = spawns.iter().copied().find(|r| point_at(world, *r).is_some());
    let Some((cell, pos)) = fell else { return first };
    let start = Place::of_cell(world.placed, cell);
    let mut seen = std::collections::BTreeSet::from([start]);
    let mut frontier = std::collections::VecDeque::from([(start, pos)]);
    while let Some((place, from)) = frontier.pop_front() {
        if let Some(here) = by_place.get(&place) {
            let far = |p: &[f32; 3]| (0..3).map(|k| (p[k] - from[k]).powi(2)).sum::<f32>();
            return here.iter().min_by(|a, b| far(&a.1).total_cmp(&far(&b.1))).map(|(r, _)| *r);
        }
        for &(door, next) in doors.edges.get(&place).into_iter().flatten() {
            // Where the door lets out, in `next`.
            let Some(out) = world.placed.get(door).and_then(|d| d.teleport).map(|t| t.pos) else { continue };
            if seen.insert(next) {
                frontier.push_back((next, out));
            }
        }
    }
    first
}

/// Whether a dead player keeps `item` rather than leave it in its body: the Pip-Boy and
/// other non-playable items, and quest items.
fn left_with_player(world: &fnv_sim::World<'_>, item: FormId) -> bool {
    world.effective_non_playable_biped(item) || world.is_quest_item(item)
}

/// A [`Life::SpawnAt`] for `point` (or the server's own place), with `kit`.
/// Where `point` is, else where the player fell (`fell`): never the server's start place
/// (online-server.md §20: no player context, no place).
fn spawn_at(world: &fnv_sim::World<'_>, point: Option<FormId>, fell: Option<(FormId, [f32; 3], f32)>, kit: &[(FormId, i32)]) -> Option<(Life, FormId)> {
    let (cell, pos, yaw) = match point {
        Some(r) => point_at(world, r)?,
        None => fell?,
    };
    let (w, interior) = match world.placed.world_of(cell) {
        Some(w) => (w.0, 0),
        None => (0, cell.0),
    };
    Some((Life::SpawnAt { world: w, interior, pos, yaw, kit: kit.iter().map(|(f, n)| (f.0, *n)).collect() }, cell))
}

/// The server sends player `id` where `m` says: its arrival there is right (`authority`).
fn expect(authority: &mut super::authority::Authority, session: Option<nvf_net::sessions::SessionId>, m: &Life, now: f32) {
    if let (Some(s), Life::SpawnAt { world, interior, pos, .. }) = (session, m) {
        let place = if *interior != 0 { nvf_net::net::Place::Interior(*interior) } else { nvf_net::net::Place::Exterior(*world) };
        authority.expect(s, place, *pos, now);
    }
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn lives_server(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>, loc: Option<Res<nvf_play::Location>>,
) {
    let vet = &mut *vet;
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref() else {
        chars.life = Lives::default();
        online_state.repl.life_in.clear();
        return;
    };
    // A world or its scripts loading: the asks wait in their queue.
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let heard = std::mem::take(&mut online_state.repl.life_in);
    let now = time.elapsed_secs();
    let set = settings();
    let st = &mut chars.life;
    if st.resolved.is_none() {
        let find = |name: &str| fnv_game::functions::console::form(&rt.game, name).map_err(|e| warn!("life: {name:?} is no form of this load order ({e}): left out"));
        let mut names = std::collections::BTreeMap::new();
        let mut placed = |list: &[String]| -> Vec<FormId> {
            list.iter()
                .filter_map(|l| {
                    let (r, name) = point_line(l);
                    let r = find(r).ok().filter(|r| sim.world.placed.get(*r).is_some())?;
                    // Shown as written, else as its cell is named (an interior), else
                    // as the reference is.
                    let cell = sim.world.placed.get(r).and_then(|p| p.cell);
                    let shown = name.map(str::to_string).or_else(|| cell.and_then(|c| sim.name(c)).map(str::to_string)).unwrap_or_else(|| sim.ref_name(None, r.0).unwrap_or("?").to_string());
                    // The first line that names a reference names it.
                    names.entry(r).or_insert(shown);
                    Some(r)
                })
                .collect()
        };
        let (mut spawns, first) = (placed(&set.spawn_points), placed(&set.first_join));
        // A plugin's: every reference whose Editor ID, or its base's, starts with
        // `NVFRespawn` ([`ESP_POINT`]), by Editor ID, never by FormID.
        let prefix = ESP_POINT.to_ascii_lowercase();
        let named = |e: Option<&String>| e.is_some_and(|e| e.to_ascii_lowercase().starts_with(&prefix));
        let bases: std::collections::BTreeSet<FormId> = rt.game.data.edids.iter().filter(|(e, _)| e.starts_with(&prefix)).map(|(_, id)| *id).collect();
        let mut plugin = 0;
        for (r, p) in &sim.world.placed.refs {
            if !(named(p.edid.as_ref()) || bases.contains(&p.base)) || p.cell.is_none() || p.initially_disabled() || spawns.contains(r) {
                continue;
            }
            let shown = p.edid.as_deref().filter(|_| named(p.edid.as_ref())).and_then(point_name).or_else(|| p.cell.and_then(|c| sim.name(c)).map(str::to_string)).unwrap_or_else(|| "the nearest spawn point".to_string());
            info!("life: spawn point {r} {} ({shown:?}) of a plugin, in {:#010X}", p.edid.as_deref().unwrap_or("-"), p.cell.map_or(0, |c| c.0));
            names.entry(*r).or_insert(shown);
            spawns.push(*r);
            plugin += 1;
        }
        let r = Resolved { spawns, names, first, kit: set.kit.iter().filter_map(|(n, c)| find(n).ok().map(|f| (f, *c))).collect(), doors: std::sync::Arc::new(DoorGraph::build(sim.world.placed)) };
        info!("life: {} spawn points ({plugin} of plugins by {ESP_POINT}*, {} listed), {} first-join points (of {}), a starting kit of {} stacks, bodies go after {} minutes, a dead player waits {} s", r.spawns.len(), set.spawn_points.len(), r.first.len(), set.first_join.len(), r.kit.len(), set.corpse_minutes, set.respawn_seconds);
        st.resolved = Some(r);
    }
    let res = st.resolved.clone().unwrap_or_default();
    let name = |id: nvf_net::sessions::SessionId| online_state.peers.of(id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {}", id.slot()));
    // Characters new here start at the first-join list's point.
    for id in chars.characters.take_new_here() {
        let Some(first) = res.first.first().copied() else { continue };
        if let Some((m, cell)) = spawn_at(&sim.world, Some(first), None, &res.kit) {
            info!("life: {} is new here: it starts at {} ({cell}) with {} stacks", name(id), res.names.get(&first).map_or("?", String::as_str), res.kit.len());
            // The kit is the server's gift: on the player's character, one operation
            // (`server::ops`), kept at once.
            let kit: Vec<(u32, i32)> = res.kit.iter().map(|(f, n)| (f.0, *n)).collect();
            let actors = super::server::ops::Live::actors_of(&online_state.peers, &sessions);
            super::server::ops::give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (id, sessions.live(id)), "kit", &kit);
            expect(&mut vet.authority, sessions.if_live(id), &m, now);
            link.send_to(id, repl::pack_life(&m));
        }
    }
    // Characters that came back go back where they were.
    for (id, cell, pos, yaw) in chars.characters.take_returning() {
        let (w, interior) = match sim.world.placed.world_of(cell) {
            Some(w) => (w.0, 0),
            None => (0, cell.0),
        };
        info!("life: {} comes back where it was: {cell} at ({:.0}, {:.0}, {:.0})", name(id), pos[0], pos[1], pos[2]);
        let m = Life::SpawnAt { world: w, interior, pos, yaw, kit: Vec::new() };
        expect(&mut vet.authority, sessions.if_live(id), &m, now);
        link.send_to(id, repl::pack_life(&m));
    }
    // Deaths are the server's word (module notes): a stand-in out of health.
    // Held while its session is open (closing or not), as its stand-in is.
    st.dead.retain(|s| sessions.get(*s).is_some());
    let mut died = Vec::new();
    for (session, (actor, _)) in online_state.peers.stand_ins(&sessions) {
        let id = session;
        let Some(r) = actor.filter(|_| !st.dead.contains(&session) && chars.characters.on_stand_in(id)) else { continue };
        if sim.world.peek(r).is_none() {
            continue;
        }
        let (health, _) = nvf_play::script::with_world(rt, sim, |rt| rt.game.health_now_and_full(r));
        if health <= 0.0 {
            died.push((id, session, r));
        }
    }
    for (id, session, r) in died {
        st.dead.insert(session);
        rt.game.extra.entry(r).or_default().dead = true;
        let Some((cell, pos, yaw)) = sim.world.peek(r).map(|s| (s.cell.map_or(0, |c| c.0), s.pos, s.rot[2])) else { continue };
        if cell != 0 {
            st.fell_at.insert(session, (FormId(cell), pos, yaw));
        }
        st.died_at.insert(session, now);
        // Only the nearest is offered (the owner's rule, §26.103).
        let order: Vec<FormId> = nearest(&sim.world, &res.doors, &res.spawns, (cell != 0).then_some((FormId(cell), pos))).into_iter().collect();
        let points: Vec<String> = order.iter().take(repl::POINTS_MAX).map(|r| res.names.get(r).map_or("?", String::as_str).chars().take(NAME_MAX).collect()).collect();
        st.order.insert(session, order);
        // The body has no collision and does not fall: on the ground under a player who
        // died in the air, where the server's collision is loaded.
        let lies = match (phys.as_deref_mut(), loc.as_deref().map(super::place_of)) {
            (Some(phys), Some(here)) if cell != 0 => {
                let place = match sim.world.placed.world_of(FormId(cell)) {
                    Some(w) => nvf_net::net::Place::Exterior(w.0),
                    None => nvf_net::net::Place::Interior(cell),
                };
                let drop = super::space_for(phys, here, place).and_then(|space| super::authority::floor_below(phys, space, pos));
                [pos[0], pos[1], pos[2] - drop.unwrap_or(0.0)]
            }
            _ => pos,
        };
        let body = match sim.world.place(BODY, (cell != 0).then_some(FormId(cell)), lies, [0.0, 0.0, yaw], 1) {
            Ok(body) => body,
            Err(e) => {
                warn!("life: {} died in {cell:#010X}, but no body can be placed there: {e:?}", name(id));
                continue;
            }
        };
        if let Ok(s) = sim.world.get(body) {
            s.inventory.get_or_insert_with(fnv_sim::Inventory::new);
        }
        // What the character carried goes to the body (the server's own move): one
        // operation (`server::ops`), both sides at once, the units as they were, kept in the
        // database as one.
        let mut carried: std::collections::BTreeMap<u32, i64> = std::collections::BTreeMap::new();
        let mut live = super::server::ops::Live { world: &mut sim.world, kept: &mut chars.characters, actors: super::server::ops::Live::actors_of(&online_state.peers, &sessions) };
        use super::server::ops::Holdings;
        let held: Vec<(FormId, i32)> = live.inventory(super::server::ops::Holder::Player(id)).map(|i| i.free_iter().collect()).unwrap_or_default();
        for (item, n) in held {
            if !left_with_player(live.world, item) {
                carried.insert(item.0, i64::from(n));
            }
        }
        let mut plan = fnv_game::online::ops::Plan::new();
        plan.moving(super::server::ops::Holder::Player(id), super::server::ops::Holder::Container(body), &carried);
        if !plan.is_empty() {
            let cmd = super::server::ops::Command::new("died", &name(id), format!("in {cell:#010X}, body {body}, {} stacks", carried.len()), plan);
            if let super::server::ops::Outcome::Refused(why) = persist.ops.execute(&mut live, cmd) {
                warn!("life: {}'s things did not go to its body: {why}", name(id));
            }
        }
        st.bodies.push((body, name(id), now));
        info!("life: {} died in {cell:#010X} at {pos:?} (the server's word): its body is {body}, {} stacks in it; it can come back in {} s at {}", name(id), carried.len(), set.respawn_seconds, points.first().map_or("where it fell (no spawn points)", String::as_str));
        super::scripting::emit(nvf_lua::Event::Death { who: super::scripting::who(online_state, &sessions, id), killer: None });
        if let Some(store) = chars.characters.store() {
            store.audit("died", &name(id), &format!("in {cell:#010X} at {:.0} {:.0} {:.0}, body {body}, {} stacks", pos[0], pos[1], pos[2], carried.len()));
        }
        // Its character as it died goes to the database soon (§26.54).
        chars.characters.save_soon(id);
        link.send_to(id, repl::pack_life(&Life::Body { container: body.0, points, wait: set.respawn_seconds }));
    }
    for (id, m) in heard {
        // The session it is held dead in, if any.
        let dead = sessions.if_live(id).filter(|s| st.dead.contains(s));
        match m {
            // Only a hint of where (module notes): the server says when a player dies.
            Life::Fell { cell, pos, yaw } => {
                if cell != 0 && dead.is_none() {
                    info!("life: {} says it fell in {cell:#010X} at {pos:?}; the server's character lives: the server decides", name(id));
                }
                let _ = yaw;
            }
            // On the operations' path (`server::ops::Act`, §26.45): its session, then its
            // checks (held dead, somewhere to go), then applied (whole again, the kit as an
            // operation of its own), then its answer.
            Life::Respawn { .. } => {
                let act = match persist.ops.begin(sessions.if_live(id), "respawn") {
                    Ok(a) => a,
                    Err(why) => {
                        warn!("life: {} asks to come back: {why}", name(id));
                        continue;
                    }
                };
                let Some(dead) = dead else {
                    warn!("life: {} asks to come back, and the server does not hold it dead: not taken", name(id));
                    persist.ops.refuse(act);
                    continue;
                };
                // The wait is the server's to keep (`respawn-seconds`).
                let waited = st.died_at.get(&dead).map_or(f32::MAX, |t| now - t);
                if waited + WAIT_SLACK < f32::from(set.respawn_seconds) {
                    warn!("life: {} asks to come back {waited:.0} s after it died, and the wait is {} s: not taken", name(id), set.respawn_seconds);
                    persist.ops.refuse(act);
                    continue;
                }
                // The nearest where it fell, as offered.
                let point = match st.order.get(&dead) {
                    Some(o) => o.first().copied(),
                    None => nearest(&sim.world, &res.doors, &res.spawns, None),
                };
                let Some((m, cell)) = spawn_at(&sim.world, point, st.fell_at.get(&dead).copied(), &res.kit) else {
                    warn!("life: {} asks to come back, and there is no spawn point and no place it fell: nowhere to send it", name(id));
                    persist.ops.refuse(act);
                    continue;
                };
                let what = point.map_or_else(|| "where it fell (no spawn points)".to_string(), |r| res.names.get(&r).cloned().unwrap_or_default());
                info!("life: {} comes back at {what} ({cell}) with {} stacks", name(id), res.kit.len());
                super::scripting::emit(nvf_lua::Event::Respawn { who: super::scripting::who(online_state, &sessions, dead) });
                // Whole again (stage 2).
                st.dead.remove(&dead);
                st.died_at.remove(&dead);
                st.order.remove(&dead);
                if let Some(a) = online_state.peers.stand_in(id) {
                    super::holdings::heal_whole(&mut rt.game, a);
                }
                let kit: Vec<(u32, i32)> = res.kit.iter().map(|(f, n)| (f.0, *n)).collect();
                let actors = super::server::ops::Live::actors_of(&online_state.peers, &sessions);
                super::server::ops::give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (id, sessions.live(id)), "kit", &kit);
                if let Some(store) = chars.characters.store() {
                    store.audit("respawn", &name(id), &format!("at {what} ({cell})"));
                }
                expect(&mut vet.authority, sessions.if_live(id), &m, now);
                link.send_to(id, repl::pack_life(&m));
                persist.ops.done(act);
            }
            _ => {}
        }
    }
    // Bodies the server does not count: a restart left them standing (the database keeps
    // them, `server::placed`). Counted from now.
    if st.adopted_at.is_none_or(|t| now - t >= ADOPT_EVERY) {
        st.adopted_at = Some(now);
        let found: Vec<FormId> = sim.world.created().filter(|(id, s)| s.base == BODY && !s.deleted() && !st.bodies.iter().any(|(b, ..)| b == id)).map(|(id, _)| id).collect();
        for body in found {
            info!("life: body {body} stood before this start: it goes after {} minutes from now", set.corpse_minutes);
            st.bodies.push((body, "a player of an earlier run".to_string(), now));
        }
    }
    // Bodies that lay their time go, with what is left in them; an empty one sooner.
    let keep = set.corpse_minutes * 60.0;
    let stacks = |world: &fnv_sim::World<'_>, body: FormId| world.peek(body).and_then(|s| s.inventory.as_ref()).map_or(0, |i| i.len());
    let (old, young): (Vec<_>, Vec<_>) = std::mem::take(&mut st.bodies).into_iter().partition(|(body, _, made)| now - made >= keep || (now - made >= EMPTY_AFTER && stacks(&sim.world, *body) == 0));
    st.bodies = young;
    for (body, who, made) in old {
        let left = stacks(&sim.world, body);
        let _ = sim.world.set_deleted(body, true);
        info!("life: {who}'s body {body} goes after {:.1} minutes ({} at most), {left} stacks left in it", (now - made) / 60.0, set.corpse_minutes);
    }
}

/// A player's game, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn lives_client(
    mut online_state: ResMut<OnlineState>, mut pres: ResMut<crate::online::ClientPresentation>, mut chars: ResMut<crate::online::ServerCharacters>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut travel: MessageWriter<TravelRequest>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    play: Option<Res<State<nvf_play::PlayState>>>,
) {
    let pres = &mut *pres;
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.life_in);
    let Some(link) = online_state.link.as_ref() else {
        chars.life = Lives::default();
        return;
    };
    // Only once the server was heard (its rules and world on their way).
    if !online_state.server_heard() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let st = &mut chars.life;
    // A respawn gets up once its loading screen is up (`revive`): no state of it alive
    // where it died goes out (`online::send` sends none behind the screen until it
    // arrived), and the others see it come up where it respawned.
    if let Some(n) = st.revive {
        let loading = play.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Loading);
        if loading || n >= REVIVE_WAIT_FRAMES || play.is_none() {
            st.revive = None;
            if rt.game.is_dead(FormId::PLAYER_REF) {
                rt.game.resurrect(FormId::PLAYER_REF, false);
            }
            info!("life: this player gets up {}", if loading { "behind the respawn's loading screen" } else { "(no loading screen came)" });
        } else {
            st.revive = Some(n + 1);
        }
    }
    let dead = rt.game.is_dead(FormId::PLAYER_REF);
    if dead && !st.fell_told {
        st.fell_told = true;
        if let Some(s) = sim.world.peek(FormId::PLAYER_REF) {
            let cell = s.cell.map_or(0, |c| c.0);
            info!("life: this player died: the server is told where");
            link.send_reliable(None, repl::pack_life(&Life::Fell { cell, pos: s.pos, yaw: s.rot[2] }));
        }
    }
    if st.asked {
        st.asked = false;
        let choice = u8::try_from(st.choice).unwrap_or(0);
        info!("life: this player asks to come back at {}", st.points.get(st.choice).map_or("the server's place", String::as_str));
        link.send_reliable(None, repl::pack_life(&Life::Respawn { choice }));
    }
    for (_, m) in heard {
        match m {
            // The server says this player died (stage 2): it dies here if it has not (a
            // god's test), and what it carried is in its body: the server moved it.
            Life::Body { container, points, wait } if !st.emptied => {
                st.emptied = true;
                st.wait = Some(wait);
                st.points = points;
                st.choice = 0;
                if !dead {
                    info!("life: the server says this player died: it dies here too");
                    let _ = rt.game.kill(FormId::PLAYER_REF, None);
                    st.fell_told = true;
                }
                let carried: Vec<(FormId, i32)> = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.iter().collect()).unwrap_or_default();
                let mut moved = 0;
                for (item, n) in carried {
                    if left_with_player(&sim.world, item) {
                        continue;
                    }
                    let n = sim.world.remove_item(FormId::PLAYER_REF, item, n).unwrap_or(0);
                    if n > 0 {
                        moved += 1;
                        chars.characters.excuse(item.0, n);
                    }
                }
                info!("life: this player's things ({moved} stacks) are in its body {container:#010X}; it can come back in {wait} s at {}", st.points.first().map_or("where it fell", String::as_str));
            }
            Life::SpawnAt { world, interior, pos, yaw, kit } => {
                if dead {
                    st.revive = Some(0);
                }
                for (item, n) in &kit {
                    let _ = sim.world.add_item(FormId::PLAYER_REF, FormId(*item), *n);
                }
                travel.write(TravelRequest(Travel { world: (world != 0).then_some(world), interior: (interior != 0).then_some(interior), feet: pos, heading_deg: yaw.to_degrees(), pitch_deg: None }));
                st.placed = true;
                info!("life: this player {} ({}) with {} stacks of the starting kit", if dead { "comes back" } else { "starts" }, if interior != 0 { format!("interior {interior:#010X}") } else { format!("worldspace {world:#010X}") }, kit.len());
                if let (true, Some(c)) = (dead, corner.as_deref_mut()) {
                    c.push("You respawned".into());
                }
                pres.downed_at = None;
                pres.told_respawn = false;
                st.fell_told = false;
                st.emptied = false;
                st.points.clear();
                st.choice = 0;
            }
            _ => {}
        }
    }
}

impl Lives {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, session: nvf_net::sessions::SessionId) {
        self.order.remove(&session);
        self.fell_at.remove(&session);
        self.dead.remove(&session);
        self.died_at.remove(&session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_files_leave_out_comments_and_read_counts() {
        let got: Vec<&str> = lines("# spawns\nGSSpawnMarker\n\n  0x0010AC56  # the locker\n").collect();
        assert_eq!(got, ["GSSpawnMarker", "0x0010AC56"]);
    }

    #[test]
    fn a_spawn_point_line_may_name_it() {
        assert_eq!(point_line("0x00107583 Goodsprings mailbox"), ("0x00107583", Some("Goodsprings mailbox")));
        assert_eq!(point_line("GSSpawnMarker"), ("GSSpawnMarker", None));
    }

    #[test]
    fn a_plugins_point_is_named_by_its_editor_id() {
        assert_eq!(point_name("NVFRespawnGoodsprings"), Some("Goodsprings".into()));
        assert_eq!(point_name("nvfrespawn_Camp_McCarran"), Some("Camp McCarran".into()));
        assert_eq!(point_name("NVFRespawn"), None);
        assert_eq!(point_name("NVFRespawn03"), None);
    }

    #[test]
    fn a_dead_player_waits_two_minutes_until_the_server_says() {
        assert_eq!(Lives::default().wait(), 120.0);
        assert_eq!(Lives { wait: Some(30), ..Default::default() }.wait(), 30.0);
    }

    #[test]
    fn the_next_point_goes_round_and_none_offers_nothing() {
        let mut l = Lives { points: vec!["A".into(), "B".into()], ..Default::default() };
        assert_eq!(l.offered(), (Some("A".into()), 0, 2));
        l.next_point();
        l.next_point();
        l.next_point();
        assert_eq!(l.offered(), (Some("B".into()), 1, 2));
        let mut none = Lives::default();
        none.next_point();
        assert_eq!(none.offered(), (None, 0, 0));
    }
}
