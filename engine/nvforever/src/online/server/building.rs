//! What a house's owner builds inside it (private fork, docs/design/online-server.md
//! §26.130; the owner, 2026-12-12: "building in one's own property: furniture,
//! containers", and 2026-12-13: go). Stages B0 and B1 of the building plan: the server's
//! side, the chat's `/build`, and what a player's game asks from its placing mode
//! (nvf-play `online::build`, §26.131: the catalogue told to each game, a thing built or
//! taken away where the player aims, [`PLACE_REACH`]); the catalogue's window and
//! furniture that works are later stages.
//!
//! **The catalogue** is a file of its own (server.toml's `building`, `--building <file>`;
//! the template `tools/online/server/housing/building.toml`), TOML, one `[name]` table a thing to build:
//!
//! - `base`: the base object it is (an Editor ID, a load-order FormID, or
//!   `plugin.esp:<its FormID in the plugin>`): a static, a piece of furniture, a
//!   container, a light, an activator or a movable static ([`KINDS`]); nothing else is
//!   built (no actor, no item).
//! - `price` (caps, taken when it is built) and `name` (what the players read; empty: the
//!   table's name).
//! - The table `[building]` is the rules: `max-objects` a house holds (60),
//!   `max-containers` of them (6), `turn-step` in degrees every heading is brought to
//!   (15), `remove-refund` percent of the price given back for a thing taken away (50).
//!
//! **Who and where**: the house's owner (and an admin), standing in the house's cell
//! (`housing::home`); houses are interior cells, so nothing is built outside.
//!
//! **A built thing** is a reference the world makes at run time (`fnv_sim::World::place`),
//! as a bank's terminal is: every player's game draws it and gives it its collision
//! (nvf-play `dropped`), and `placed` keeps its row in the database (its number, base,
//! cell and pose), so it stands after a restart or a fall. Which references are built is
//! kept here ([`BUILT`]) and in the database's meta ([`META_BUILT`]), written at each
//! change. A container built is emptied of what its base holds, and is a container of the
//! house from then on: the house's rule of who takes applies (`housing::take_rule`), and
//! its things go to the lost and found with the house's other containers' when the house
//! is lost or sold; then everything built there is taken away ([`strip`]), nothing given
//! back for it [design].
//!
//! **Where it stands**: [`AHEAD`] units in front of the player, on the height of its
//! feet, facing the player, its heading brought to the turn step; not within
//! [`DOOR_CLEAR`] units of a door inside the house (the way out stays free) nor within
//! [`PLAYER_CLEAR`] of another player.
//!
//! **The house's own things** (§26.140; the owner, 2026-12-14: the things that were in
//! the building at first taken away too): a player's game names one of them (the
//! selecting mode, nvf-play `online::build`), the owner standing within [`PLACE_REACH`];
//! what `nvf_play::online::build::hideable` allows (furniture, a container emptied,
//! clutter; not a wall, a door out, a quest's or a scripted thing) is switched off
//! (`World::set_enabled`, so every game stops drawing it and its collision) and kept
//! here ([`HIDDEN`]) and in the database's meta ([`META_HIDDEN`]); at a start it is
//! switched off again whatever the world's snapshot holds. At most `max-hidden` a house
//! (100). Nothing is paid or given back for it [design]. `/build restore` shows them all
//! again; so does the house's having no owner any more (`housing`: the next owner gets
//! the house as the plugins made it) [design].
//!
//! The chat's `/build`: nothing or `list` (the catalogue), `info` (how much is built),
//! `<name> [degrees]` (build it, turned by so much), `remove` (the built thing nearest,
//! within [`REACH`]: taken away, a part of its price back; a container must be empty),
//! `turn [degrees]` and `move` (the nearest turned by so much, or brought in front of the
//! player; a container must be empty: it is made anew under a new number), `restore`
//! (the house's own things hidden shown again).
//!
//! Log: `building: ...`.

use super::ops::{Live, Outcome};
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net::Place;
use nvf_net::repl;
use nvf_net::sessions::{Phase, SessionId};
use std::collections::BTreeSet;
use std::fmt::Display;
use std::sync::{OnceLock, RwLock};

/// The base kinds built [design: what stands still and is no item].
pub const KINDS: [&[u8; 4]; 6] = [b"STAT", b"FURN", b"CONT", b"LIGH", b"ACTI", b"MSTT"];
/// How far in front of the player a thing is built (units) [design].
pub const AHEAD: f32 = 120.0;
/// How near a door inside the house nothing is built (units) [design].
pub const DOOR_CLEAR: f32 = 100.0;
/// How near another player nothing is built (units) [design].
pub const PLAYER_CLEAR: f32 = 50.0;
/// How far the built thing a command means may be (units) [design].
pub const REACH: f32 = 250.0;
/// How far from the player a thing is built where it aims (`repl::House::Place`; units)
/// [design: across a room, not through the house].
pub const PLACE_REACH: f32 = 600.0;
/// Bottle caps [observed: FalloutNV.esm Caps001].
const CAPS: u32 = 0x0F;
/// The database's meta that names the built references (hexadecimal, comma-separated).
pub(in crate::online) const META_BUILT: &str = "built";
/// The database's meta that names the houses' own references their owners hid (§26.140;
/// hexadecimal, comma-separated).
pub(in crate::online) const META_HIDDEN: &str = "build-hidden";

/// `[building]` of the catalogue's file.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub max_objects: usize,
    pub max_containers: usize,
    /// Degrees.
    pub turn_step: f32,
    /// Percent of the price given back for a thing taken away.
    pub remove_refund: i64,
    /// Of the house's own things, how many its owner may hide (§26.140).
    pub max_hidden: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { max_objects: 60, max_containers: 6, turn_step: 15.0, remove_refund: 50, max_hidden: 100 }
    }
}

/// One thing to build as the file gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Def {
    pub name: String,
    pub base: String,
    pub title: Option<String>,
    pub price: i64,
    /// Where it is listed in a player's placing mode, its levels parted by `>`
    /// ("Furniture > Beds"; empty: [`OTHER`]).
    pub category: Option<String>,
}

/// The category of a thing whose file names none.
pub const OTHER: &str = "Other";

/// The catalogue's file read (module notes; TOML: `crate::server_config::read_toml`); an
/// error names its table and key.
pub fn parse(text: &str) -> Result<(Settings, Vec<Def>), String> {
    let mut set = Settings::default();
    let mut defs: Vec<Def> = Vec::new();
    for s in crate::server_config::read_toml(text)? {
        let name = s.name.trim();
        if name.is_empty() {
            return Err("a key before the first [name]".into());
        }
        if name.eq_ignore_ascii_case("building") {
            for (key, val) in &s.keys {
                let key = key.replace('_', "-");
                let v = val.one(&key).map_err(|e| format!("[building] {key}: {e}"))?.trim();
                let whole = |least: i64, most: i64| v.parse::<i64>().ok().filter(|n| (least..=most).contains(n)).ok_or_else(|| format!("[building] {key} is a whole number from {least} to {most}, not {v:?}"));
                match key.as_str() {
                    "max-objects" => set.max_objects = whole(0, 500)? as usize,
                    "max-containers" => set.max_containers = whole(0, 100)? as usize,
                    "turn-step" => set.turn_step = whole(1, 90)? as f32,
                    "remove-refund" => set.remove_refund = whole(0, 100)?,
                    "max-hidden" => set.max_hidden = whole(0, 1000)? as usize,
                    _ => return Err(format!("[building]: unknown key {key:?}")),
                }
            }
            continue;
        }
        if name.contains(char::is_whitespace) || ["list", "info", "remove", "turn", "move", "restore"].iter().any(|w| name.eq_ignore_ascii_case(w)) {
            return Err(format!("[{name}]: a thing's name is one word, and none of /build's own (list, info, remove, turn, move, restore)"));
        }
        if defs.iter().any(|d| d.name.eq_ignore_ascii_case(name)) {
            return Err(format!("a thing to build needs a name of its own: [{name}]"));
        }
        let mut d = Def { name: name.to_string(), base: String::new(), title: None, price: 0, category: None };
        for (key, val) in &s.keys {
            let at = |e: String| format!("[{name}] {key}: {e}");
            let v = val.one(key).map_err(at)?.trim();
            match key.as_str() {
                "base" => d.base = v.to_string(),
                "name" => d.title = (!v.is_empty()).then(|| v.to_string()),
                "category" => d.category = (!v.is_empty()).then(|| v.split('>').map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" > ")).filter(|c| !c.is_empty()),
                "price" => d.price = v.parse::<i64>().ok().filter(|n| (0..=i64::from(i32::MAX)).contains(n)).ok_or_else(|| at(format!("caps, a whole number of 0 or more, not {v:?}")))?,
                _ => return Err(format!("[{name}]: unknown key {key:?}")),
            }
        }
        if d.base.is_empty() {
            return Err(format!("[{name}]: no base"));
        }
        defs.push(d);
    }
    Ok((set, defs))
}

static FILE: OnceLock<(Settings, Vec<Def>)> = OnceLock::new();

/// Read the catalogue's file (main, at start). No file: nothing is built.
pub fn set_file(path: Option<&std::path::Path>) -> Result<usize, String> {
    let read = match path {
        Some(p) => parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| format!("{}: {e}", p.display()))?,
        None => (Settings::default(), Vec::new()),
    };
    let n = read.1.len();
    let _ = FILE.set(read);
    Ok(n)
}

/// The references the players built (module notes).
static BUILT: RwLock<BTreeSet<u32>> = RwLock::new(BTreeSet::new());

fn built() -> BTreeSet<u32> {
    BUILT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether reference `r` is one a player built (`placed` keeps its row).
pub(in crate::online) fn is_built(r: u32) -> bool {
    BUILT.read().unwrap_or_else(|e| e.into_inner()).contains(&r)
}

/// The houses' own references their owners hid (module notes).
static HIDDEN: RwLock<BTreeSet<u32>> = RwLock::new(BTreeSet::new());

fn hidden() -> BTreeSet<u32> {
    HIDDEN.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// [`META_HIDDEN`]'s value now.
pub(in crate::online) fn hidden_meta() -> String {
    hidden().iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(",")
}

/// The hidden references of `cell` (the plugins placed them there).
fn hidden_in(world: &fnv_sim::World<'_>, cell: FormId) -> Vec<FormId> {
    hidden().into_iter().map(FormId).filter(|r| world.placed.get(*r).is_some_and(|p| p.cell == Some(cell))).collect()
}

/// Everything hidden in `cell` shown again (a house with no owner any more, `housing`; the
/// house is as the plugins made it for the next owner [design]). How many. The caller
/// keeps [`META_HIDDEN`].
pub(in crate::online) fn unhide(world: &mut fnv_sim::World<'_>, cell: FormId) -> usize {
    let mut back = 0;
    for r in hidden_in(world, cell) {
        if world.set_enabled(r, true).is_ok() {
            back += 1;
        }
        HIDDEN.write().unwrap_or_else(|e| e.into_inner()).remove(&r.0);
    }
    back
}

/// [`META_BUILT`]'s value now.
pub(in crate::online) fn meta() -> String {
    built().iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(",")
}

/// A meta's value as the references it names.
fn parse_meta(v: &str) -> BTreeSet<u32> {
    v.split(',').filter_map(|r| u32::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok()).collect()
}

/// The built references as the database kept them (`characters`, as it opens the
/// database, before `placed` brings the world to its rows); how many.
pub(in crate::online) fn load(s: &nvf_store::Store) -> Result<usize, nvf_store::Error> {
    let set = s.meta(META_BUILT)?.map(|v| parse_meta(&v)).unwrap_or_default();
    let n = set.len();
    *BUILT.write().unwrap_or_else(|e| e.into_inner()) = set;
    *HIDDEN.write().unwrap_or_else(|e| e.into_inner()) = s.meta(META_HIDDEN)?.map(|v| parse_meta(&v)).unwrap_or_default();
    Ok(n)
}

/// A built reference stands under a new number (`placed::restore`'s `moved`); whether it
/// was one.
pub(in crate::online) fn renumber(old: u32, new: u32) -> bool {
    let mut b = BUILT.write().unwrap_or_else(|e| e.into_inner());
    let was = b.remove(&old);
    if was {
        b.insert(new);
    }
    was
}

/// The built references standing in `cell`.
pub(in crate::online) fn built_in(world: &fnv_sim::World<'_>, cell: FormId) -> Vec<FormId> {
    built().into_iter().map(FormId).filter(|r| world.peek(*r).is_some_and(|s| !s.deleted() && s.cell == Some(cell))).collect()
}

/// Whether reference `r` holds nothing (or is no container).
fn empty(world: &mut fnv_sim::World<'_>, r: FormId) -> bool {
    if world.peek(r).is_none_or(|s| world.forms.sig(s.base).as_ref() != Some(b"CONT")) {
        return true;
    }
    world.inventory_mut(r).map_or(true, |inv| inv.iter().all(|(_, n)| n <= 0))
}

/// Everything built in `cell` taken away (a house with no owner any more; `housing`),
/// but a container that still holds things (its move to the lost and found was refused):
/// it stays until it is empty. How many went. The caller keeps [`META_BUILT`].
pub(in crate::online) fn strip(world: &mut fnv_sim::World<'_>, cell: FormId) -> usize {
    let mut gone = 0;
    for r in built_in(world, cell) {
        if !empty(world, r) {
            warn!("building: the built container {r} still holds things: it stays in the house");
            continue;
        }
        if world.set_deleted(r, true).is_ok() {
            BUILT.write().unwrap_or_else(|e| e.into_inner()).remove(&r.0);
            gone += 1;
        }
    }
    gone
}

/// `yaw` (radians) brought to the nearest multiple of `step` degrees, in 0..2π.
pub fn snap(yaw: f32, step: f32) -> f32 {
    let step = step.max(1.0).to_radians();
    ((yaw / step).round() * step).rem_euclid(std::f32::consts::TAU)
}

/// Where a thing is built by a player at `feet` facing `yaw` (compass: 0 north, π/2
/// east), turned by `turn` degrees more: its position and heading (module notes).
pub fn spot(feet: [f32; 3], yaw: f32, turn: f32, step: f32) -> ([f32; 3], f32) {
    ([feet[0] + AHEAD * yaw.sin(), feet[1] + AHEAD * yaw.cos(), feet[2]], snap(yaw + std::f32::consts::PI + turn.to_radians(), step))
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// Why nothing is built at `pos` (a text's key), if so: a door inside the house or
/// another player is too near.
pub fn blocked(pos: [f32; 3], exits: &[[f32; 3]], others: &[[f32; 3]]) -> Option<&'static str> {
    if exits.iter().any(|d| dist(*d, pos) < DOOR_CLEAR) {
        return Some("door-near");
    }
    if others.iter().any(|p| dist(*p, pos) < PLAYER_CLEAR) {
        return Some("player-near");
    }
    None
}

/// A thing of the catalogue found in the load order.
#[derive(Clone, Debug)]
struct Item {
    name: String,
    title: String,
    category: String,
    base: FormId,
    price: i64,
    container: bool,
}

/// The building's state (each frame on a server).
#[derive(Resource, Default)]
pub struct Building {
    /// `/build <words>` heard in the chat, by sender.
    pub(in crate::online) lines: Vec<(SessionId, String)>,
    /// The catalogue found in the load order, once the world is there.
    items: Option<Vec<Item>>,
    /// The players told the catalogue (`repl::House::Catalog`, §26.131).
    told: BTreeSet<SessionId>,
    /// The houses' cells each player was last told it builds in (`repl::House::Mine`,
    /// §26.136).
    mine: std::collections::BTreeMap<SessionId, Vec<u32>>,
}

impl Building {
    /// A stream started again (`server::retell`): the catalogue and the cells `s` builds in
    /// are told again.
    pub(super) fn tell_again(&mut self, s: SessionId) {
        self.told.remove(&s);
        self.mine.remove(&s);
    }
}

/// A player who asks, as a round sees it.
struct Asker {
    s: SessionId,
    public: u32,
    name: String,
    cell: Option<FormId>,
    feet: [f32; 3],
    yaw: f32,
    admin: bool,
}

/// The catalogue found (module notes); a thing whose base is not there or not of a kind
/// built is left out, with a line in the log.
fn find(game: &fnv_game::Game<'_>, defs: &[Def]) -> Vec<Item> {
    let mut out = Vec::new();
    for d in defs {
        match super::events::form(game, &d.base) {
            Ok(base) => match game.world.forms.sig(base) {
                Some(sig) if KINDS.contains(&&sig) => out.push(Item { name: d.name.clone(), title: d.title.clone().unwrap_or_else(|| d.name.clone()), category: d.category.clone().unwrap_or_else(|| OTHER.to_string()), base, price: d.price, container: &sig == b"CONT" }),
                sig => error!("building: [{}]: {} ({base}) is {}, not a thing to build (a static, furniture, a container, a light, an activator); left out", d.name, d.base, sig.map_or("no base object".to_string(), |s: [u8; 4]| String::from_utf8_lossy(&s).into_owned())),
            },
            Err(e) => error!("building: [{}]: {e}; left out", d.name),
        }
    }
    out
}

/// The built thing nearest `feet` in `cell`, within [`REACH`].
fn nearest(world: &fnv_sim::World<'_>, cell: FormId, feet: [f32; 3]) -> Option<FormId> {
    built_in(world, cell).into_iter().filter_map(|r| world.peek(r).map(|s| (r, dist(s.pos, feet)))).filter(|(_, d)| *d <= REACH).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(r, _)| r)
}

/// Each frame on a server: the chat's `/build` (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn building_server(
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut building: ResMut<Building>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
) {
    // What a player's game asks where it aims (§26.131) is a line of `/build`'s own.
    for (s, m) in std::mem::take(&mut online_state.repl.build_in) {
        match m {
            repl::House::Place { item, pos, yaw } => building.lines.push((s, format!("@place {item} {} {} {} {yaw}", pos[0], pos[1], pos[2]))),
            repl::House::Remove { reference } => building.lines.push((s, format!("remove {reference:08X}"))),
            _ => {}
        }
    }
    let online_state = &*online_state;
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let say = |to: SessionId, key: &str, with: &[(&str, &dyn Display)]| {
        let l = online_state.langs.get(&to).map_or(super::lang::ENGLISH, String::as_str);
        link.send_to(to, repl::pack_notice(&super::lang::text(l, &format!("build.{key}"), with)));
    };
    // Help in the asker's chat, not a notice (§26.138): the usage and the list of things.
    let help = |to: SessionId, key: &str, with: &[(&str, &dyn Display)]| {
        let l = online_state.langs.get(&to).map_or(super::lang::ENGLISH, String::as_str);
        crate::online::chat::help(link, to, &super::lang::text(l, &format!("build.{key}"), with));
    };
    let Some((set, defs)) = FILE.get().filter(|f| !f.1.is_empty()) else {
        for (s, _) in std::mem::take(&mut building.lines) {
            say(s, "off", &[]);
        }
        return;
    };
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    // After the database's rows are on the world (`placed::restore`).
    if !persist.placed.started {
        return;
    }
    let chars = &mut *chars;
    let keep = |chars: &crate::online::ServerCharacters| {
        if let Some(s) = chars.characters.store() {
            s.set_meta(META_BUILT, meta());
            s.set_meta(META_HIDDEN, hidden_meta());
        }
    };
    if building.items.is_none() {
        let items = nvf_play::script::with_world(rt, sim, |rt| find(&rt.game, defs));
        // The set brought to the world: a number with no reference standing is dropped.
        let was = built();
        let there: BTreeSet<u32> = was.iter().copied().filter(|r| sim.world.peek(FormId(*r)).is_some_and(|s| !s.deleted())).collect();
        if there != was {
            info!("building: {} built references of the database's are not in the world: forgotten", was.len() - there.len());
            *BUILT.write().unwrap_or_else(|e| e.into_inner()) = there.clone();
            keep(chars);
        }
        // The houses' own things their owners hid stay hidden, whatever the world's
        // snapshot kept (§26.140); a number the plugins place no longer is dropped.
        let hid = hidden();
        let known: BTreeSet<u32> = hid.iter().copied().filter(|r| sim.world.placed.get(FormId(*r)).is_some()).collect();
        for r in &known {
            let _ = sim.world.set_enabled(FormId(*r), false);
        }
        if known != hid {
            info!("building: {} hidden references are no longer in the plugins: forgotten", hid.len() - known.len());
            *HIDDEN.write().unwrap_or_else(|e| e.into_inner()) = known.clone();
            keep(chars);
        }
        info!("building: {} of {} things to build found; {} built things stand, {} of the houses' own hidden; at most {} a house, {} of them containers", items.len(), defs.len(), there.len(), known.len(), set.max_objects, set.max_containers);
        building.items = Some(items);
    }
    // The catalogue to each player's game, once a session (§26.131).
    let Building { lines, items, told, mine } = &mut *building;
    let items = items.as_deref().unwrap_or_default();
    told.retain(|s| sessions.live(*s));
    mine.retain(|s, _| sessions.live(*s));
    // The houses' cells each player builds in, told when they change (§26.136): its game
    // draws the preview green there and red elsewhere.
    for e in sessions.iter().filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing)) {
        let Some(public) = chars.characters.public_of(e.id) else { continue };
        let mut cells = super::housing::homes_of(public, super::roles::is_admin(&sessions, e.id));
        cells.truncate(repl::BUILD_CELLS_MAX);
        if mine.get(&e.id) != Some(&cells) {
            link.send_to(e.id, repl::pack_house(&repl::House::Mine { cells: cells.clone() }));
            mine.insert(e.id, cells);
        }
    }
    for e in sessions.iter().filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing)) {
        if !told.insert(e.id) {
            continue;
        }
        for (n, chunk) in items.chunks(repl::BUILD_ITEMS_MAX).enumerate() {
            let part = chunk.iter().map(|i| repl::BuildItem { base: i.base.0, price: i.price.clamp(0, i64::from(u32::MAX)) as u32, name: i.title.clone(), category: i.category.clone() }).collect();
            link.send_to(e.id, repl::pack_house(&repl::House::Catalog { first: (n * repl::BUILD_ITEMS_MAX) as u16, total: items.len() as u16, step: set.turn_step as u8, items: part }));
        }
    }
    let lines = std::mem::take(lines);
    if lines.is_empty() {
        return;
    }
    let players: Vec<Asker> = sessions
        .iter()
        .filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing))
        .filter_map(|e| {
            let p = online_state.peers.of(e.id)?;
            let &(_, st) = p.samples.back()?;
            let cell = match st.place {
                Place::Interior(c) => Some(FormId(c)),
                _ => None,
            };
            Some(Asker { s: e.id, public: chars.characters.public_of(e.id)?, name: p.name.clone(), cell, feet: st.feet, yaw: st.yaw, admin: super::roles::is_admin(&sessions, e.id) })
        })
        .collect();
    for (s, words) in lines {
        let Some(p) = players.iter().find(|p| p.s == s) else { continue };
        let args: Vec<&str> = words.split_whitespace().collect();
        let word = args.first().map(|w| w.to_ascii_lowercase()).unwrap_or_default();
        if word.is_empty() || word == "list" {
            if items.is_empty() {
                say(s, "off", &[]);
            }
            // A chat line holds 200 bytes: a few things a line.
            for chunk in items.chunks(5) {
                let list = chunk.iter().map(|i| format!("{} {}", i.name, i.price)).collect::<Vec<_>>().join(", ");
                help(s, "list", &[("items", &list)]);
            }
            continue;
        }
        // In one's own house (an admin: in any house with an owner).
        let Some((cell, exits, title)) = p.cell.and_then(|c| super::housing::home(c).filter(|h| h.0 == p.public || p.admin).map(|h| (c, h.1, h.2))) else {
            say(s, "not-home", &[]);
            continue;
        };
        let there = built_in(&sim.world, cell);
        let boxes = there.iter().filter(|r| sim.world.peek(**r).is_some_and(|st| sim.world.forms.sig(st.base).as_ref() == Some(b"CONT"))).count();
        let item_of = |world: &fnv_sim::World<'_>, r: FormId| world.peek(r).and_then(|st| items.iter().find(|i| i.base == st.base));
        let others: Vec<[f32; 3]> = players.iter().filter(|o| o.s != s && o.cell == Some(cell)).map(|o| o.feet).collect();
        let turn_of = |i: usize| args.get(i).map(|t| t.trim_end_matches('°').parse::<f32>().ok().filter(|t| t.is_finite() && t.abs() <= 360.0));
        match word.as_str() {
            "info" => say(s, "info", &[("name", &title), ("objects", &there.len()), ("max", &set.max_objects), ("containers", &boxes), ("max-containers", &set.max_containers), ("hidden", &hidden_in(&sim.world, cell).len())]),
            "restore" => {
                let back = unhide(&mut sim.world, cell);
                if back == 0 {
                    say(s, "none-hidden", &[]);
                    continue;
                }
                keep(chars);
                if let Some(st) = chars.characters.store() {
                    st.audit("build restore", &p.name, &format!("{back} of the house's own shown again in {title}"));
                }
                info!("building: {} showed {back} of the house's own things again in {title}", p.name);
                say(s, "restored", &[("count", &back)]);
            }
            "remove" => {
                // The one named (a player's game names what it aims at, §26.131), else the nearest.
                let asked = args.get(1).and_then(|h| u32::from_str_radix(h, 16).ok()).map(FormId);
                // One of the house's own (the plugins placed it): hidden (§26.140).
                if let Some(r) = asked.filter(|r| !r.is_dynamic() && !there.contains(r)) {
                    let fit = sim.world.placed.get(r).filter(|pl| pl.cell == Some(cell)).map(|pl| (pl.base, pl.pos, pl.teleport.is_some() || pl.enable_parent.is_some() || pl.in_persistent_group));
                    let Some((base, at, fixed)) = fit.filter(|_| sim.world.is_enabled(r).unwrap_or(false) && sim.world.peek(r).is_none_or(|st| !st.deleted())) else {
                        say(s, "none-near", &[]);
                        continue;
                    };
                    if dist(sim.world.peek(r).map_or(at, |st| st.pos), p.feet) > PLACE_REACH {
                        say(s, "too-far", &[]);
                        continue;
                    }
                    let scripted = sim.world.forms.get(base).is_some_and(|f| f.script.is_some());
                    let sig = sim.world.forms.sig(base).unwrap_or(*b"NONE");
                    let model = nvf_play::script::with_world(rt, sim, |rt| fnv_game::nif_blocks::model_of(&rt.game, base));
                    let what = nvf_play::online::build::thing_name(sim.world.forms, base, model.as_deref());
                    if !nvf_play::online::build::hideable(sig, model.as_deref(), scripted, fixed) {
                        say(s, "cannot-hide", &[("item", &what)]);
                        continue;
                    }
                    if hidden_in(&sim.world, cell).len() >= set.max_hidden {
                        say(s, "full-hidden", &[("max", &set.max_hidden)]);
                        continue;
                    }
                    if !empty(&mut sim.world, r) {
                        say(s, "not-empty", &[]);
                        continue;
                    }
                    if sim.world.set_enabled(r, false).is_err() {
                        continue;
                    }
                    HIDDEN.write().unwrap_or_else(|e| e.into_inner()).insert(r.0);
                    keep(chars);
                    if let Some(st) = chars.characters.store() {
                        st.audit("build hide", &p.name, &format!("{:08X} ({what}) in {title}", r.0));
                    }
                    info!("building: {} hid {what} ({r}), the house's own, in {title}", p.name);
                    say(s, "hidden", &[("item", &what)]);
                    continue;
                }
                let named = asked.filter(|r| there.contains(r));
                let Some(r) = named.or_else(|| nearest(&sim.world, cell, p.feet)) else {
                    say(s, "none-near", &[]);
                    continue;
                };
                if !empty(&mut sim.world, r) {
                    say(s, "not-empty", &[]);
                    continue;
                }
                let (what, price) = item_of(&sim.world, r).map_or(("?".to_string(), 0), |i| (i.title.clone(), i.price));
                if sim.world.set_deleted(r, true).is_err() {
                    continue;
                }
                BUILT.write().unwrap_or_else(|e| e.into_inner()).remove(&r.0);
                keep(chars);
                let back = price * set.remove_refund / 100;
                if let Some(n) = i32::try_from(back).ok().filter(|n| *n > 0) {
                    let actors = Live::actors_of(&online_state.peers, &sessions);
                    if matches!(super::ops::give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (s, false), "build-refund", &[(CAPS, n)]), Outcome::Done(_)) {
                        chars.characters.recount(s, CAPS);
                    }
                }
                if let Some(st) = chars.characters.store() {
                    st.audit("build remove", &p.name, &format!("{:08X} ({what}) in {title}; {back} caps back", r.0));
                }
                info!("building: {} took away {what} ({r}) in {title}; {back} caps back", p.name);
                say(s, "removed", &[("item", &what), ("caps", &back)]);
            }
            "turn" | "move" => {
                let Some(turn) = turn_of(1).unwrap_or(Some(if word == "turn" { set.turn_step } else { 0.0 })) else {
                    help(s, "usage", &[]);
                    continue;
                };
                let Some(r) = nearest(&sim.world, cell, p.feet) else {
                    say(s, "none-near", &[]);
                    continue;
                };
                if !empty(&mut sim.world, r) {
                    say(s, "not-empty", &[]);
                    continue;
                }
                let Some((base, old_pos, old_yaw)) = sim.world.peek(r).map(|st| (st.base, st.pos, st.rot[2])) else { continue };
                let (pos, yaw) = if word == "turn" { (old_pos, snap(old_yaw + turn.to_radians(), set.turn_step)) } else { spot(p.feet, p.yaw, turn, set.turn_step) };
                if let Some(why) = blocked(pos, &exits, &others) {
                    say(s, why, &[]);
                    continue;
                }
                // Made anew at its new pose, under a new number (module notes).
                let Ok(made) = sim.world.place(base, Some(cell), pos, [0.0, 0.0, yaw], 1) else { continue };
                let _ = sim.world.remove_all_items(made);
                let _ = sim.world.set_deleted(r, true);
                {
                    let mut b = BUILT.write().unwrap_or_else(|e| e.into_inner());
                    b.remove(&r.0);
                    b.insert(made.0);
                }
                keep(chars);
                let what = item_of(&sim.world, made).map_or("?".to_string(), |i| i.title.clone());
                info!("building: {} {} {what} in {title}: {r} is {made} at ({:.0}, {:.0}, {:.0}) heading {:.0}", p.name, if word == "turn" { "turned" } else { "moved" }, pos[0], pos[1], pos[2], yaw.to_degrees());
                say(s, if word == "turn" { "turned" } else { "moved" }, &[("item", &what), ("degrees", &(yaw.to_degrees().round() as i32))]);
            }
            _ => {
                // Where the player's game aims (`@place <number> <x> <y> <z> <heading>`,
                // §26.131), or by name in front of the player.
                let (item, pos, yaw) = if word == "@place" {
                    let n: Vec<f32> = args[1..].iter().filter_map(|a| a.parse::<f32>().ok().filter(|v| v.is_finite())).collect();
                    let (Some(item), true) = (args.get(1).and_then(|i| i.parse::<usize>().ok()).and_then(|i| items.get(i)), n.len() == 5 && args.len() == 6) else {
                        help(s, "usage", &[]);
                        continue;
                    };
                    let pos = [n[1], n[2], n[3]];
                    if dist(pos, p.feet) > PLACE_REACH {
                        say(s, "too-far", &[]);
                        continue;
                    }
                    (item, pos, snap(n[4], set.turn_step))
                } else {
                    let Some(item) = items.iter().find(|i| i.name.eq_ignore_ascii_case(&word)) else {
                        say(s, "unknown", &[("item", &word)]);
                        continue;
                    };
                    let Some(turn) = turn_of(1).unwrap_or(Some(0.0)) else {
                        help(s, "usage", &[]);
                        continue;
                    };
                    let (pos, yaw) = spot(p.feet, p.yaw, turn, set.turn_step);
                    (item, pos, yaw)
                };
                if there.len() >= set.max_objects {
                    say(s, "full", &[("max", &set.max_objects)]);
                    continue;
                }
                if item.container && boxes >= set.max_containers {
                    say(s, "full-containers", &[("max", &set.max_containers)]);
                    continue;
                }
                if let Some(why) = blocked(pos, &exits, &others) {
                    say(s, why, &[]);
                    continue;
                }
                // The price first, as one operation; nothing is built for one who lacks it.
                if let Some(n) = i32::try_from(item.price).ok().filter(|n| *n > 0) {
                    let actors = Live::actors_of(&online_state.peers, &sessions);
                    if !matches!(super::ops::take_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, s, "build", &[(CAPS, n)]), Outcome::Done(_)) {
                        say(s, "no-caps", &[("item", &item.title), ("price", &item.price)]);
                        continue;
                    }
                    chars.characters.recount(s, CAPS);
                }
                let made = match sim.world.place(item.base, Some(cell), pos, [0.0, 0.0, yaw], 1) {
                    Ok(made) => made,
                    Err(e) => {
                        error!("building: {} could not be built for {}: {e:?}; its price is given back", item.name, p.name);
                        if let Some(n) = i32::try_from(item.price).ok().filter(|n| *n > 0) {
                            let actors = Live::actors_of(&online_state.peers, &sessions);
                            let _ = super::ops::give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (s, false), "build-refund", &[(CAPS, n)]);
                            chars.characters.recount(s, CAPS);
                        }
                        continue;
                    }
                };
                // A container starts empty, whatever its base holds (module notes).
                let _ = sim.world.remove_all_items(made);
                BUILT.write().unwrap_or_else(|e| e.into_inner()).insert(made.0);
                keep(chars);
                if let Some(st) = chars.characters.store() {
                    st.audit("build", &p.name, &format!("{:08X} ({}) in {title} at ({:.0}, {:.0}, {:.0}) for {} caps", made.0, item.name, pos[0], pos[1], pos[2], item.price));
                }
                info!("building: {} built {} ({made}) in {title} at ({:.0}, {:.0}, {:.0}) heading {:.0} for {} caps; {} of {} there", p.name, item.name, pos[0], pos[1], pos[2], yaw.to_degrees(), item.price, there.len() + 1, set.max_objects);
                say(s, "built", &[("item", &item.title), ("price", &item.price), ("objects", &(there.len() + 1)), ("max", &set.max_objects)]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_catalogue_reads_its_rules_and_things() {
        let (set, defs) = parse("[building]\nmax_objects = 10\nturn-step = 45\n\n[bed]\nbase = 'SomeBed'\nname = 'A bed'\nprice = 200\ncategory = ' Furniture>Beds '\n\n[box]\nbase = 'FalloutNV.esm:0010ABCD'\n").unwrap();
        assert_eq!(set, Settings { max_objects: 10, turn_step: 45.0, ..Settings::default() });
        assert_eq!(defs, vec![Def { name: "bed".into(), base: "SomeBed".into(), title: Some("A bed".into()), price: 200, category: Some("Furniture > Beds".into()) }, Def { name: "box".into(), base: "FalloutNV.esm:0010ABCD".into(), title: None, price: 0, category: None }]);
        assert_eq!(parse("").unwrap(), (Settings::default(), Vec::new()));
    }

    /// The template names the rules at their defaults and things to build.
    #[test]
    fn the_template_is_the_defaults() {
        let (rules, things) = parse(include_str!("../../../../../tools/online/server/housing/building.toml")).expect("the template is read");
        assert_eq!(rules, Settings::default());
        assert!(!things.is_empty());
    }

    #[test]
    fn a_catalogue_refuses_what_cannot_run() {
        assert!(parse("[bed]\nprice = 5\n").unwrap_err().contains("no base"));
        assert!(parse("[remove]\nbase = 'X'\n").unwrap_err().contains("one word"));
        assert!(parse("[bed]\nbase = 'X'\n[BED]\nbase = 'Y'\n").unwrap_err().contains("name of its own"));
        assert!(parse("[building]\nturn-step = 0\n").unwrap_err().contains("turn-step"));
        assert!(parse("[bed]\nbase = 'X'\ncolour = 'red'\n").unwrap_err().contains("unknown key"));
    }

    #[test]
    fn a_thing_stands_ahead_facing_the_player_on_the_step() {
        // Facing north: 120 units north, on the feet's height, facing south.
        let (pos, yaw) = spot([10.0, 20.0, 5.0], 0.0, 0.0, 15.0);
        assert!((pos[0] - 10.0).abs() < 1e-3 && (pos[1] - 140.0).abs() < 1e-3 && pos[2] == 5.0);
        assert!((yaw.to_degrees() - 180.0).abs() < 1e-2);
        // Facing 50 degrees: its heading 230 is brought to 225; 20 more: 255.
        assert!((spot([0.0; 3], 50f32.to_radians(), 0.0, 15.0).1.to_degrees() - 225.0).abs() < 1e-2);
        assert!((spot([0.0; 3], 50f32.to_radians(), 20.0, 15.0).1.to_degrees() - 255.0).abs() < 1e-2);
        assert!(snap(-0.01, 15.0) < 1e-3 || (snap(-0.01, 15.0) - std::f32::consts::TAU).abs() < 1e-3);
    }

    #[test]
    fn nothing_is_built_at_a_door_or_on_a_player() {
        let door = [[0.0, 0.0, 0.0]];
        assert_eq!(blocked([50.0, 0.0, 0.0], &door, &[]), Some("door-near"));
        assert_eq!(blocked([150.0, 0.0, 0.0], &door, &[[160.0, 0.0, 0.0]]), Some("player-near"));
        assert_eq!(blocked([150.0, 0.0, 0.0], &door, &[[300.0, 0.0, 0.0]]), None);
    }

    #[test]
    fn the_built_references_are_kept_as_a_meta() {
        assert_eq!(parse_meta("FF000010, 0xFF000011,,junk"), BTreeSet::from([0xFF00_0010, 0xFF00_0011]));
        assert!(parse_meta("").is_empty());
    }
}
