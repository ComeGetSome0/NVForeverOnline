//! Online replication, the test build's engine side (docs/design/online-replication.md):
//! the host's world is the one world, and each guest's game draws it.
//!
//! - **Change log (§6.1, phase 2).** The host's `fnv_sim::World` keeps the references
//!   written to (`World::set_tracking`, `take_touched`). Every [`TICK`] the host reads
//!   the components of the touched ones (and every [`SWEEP`] of all it holds near each
//!   guest, so a reference coming into a guest's area goes too), and sends each guest
//!   what differs from what it last sent that guest ([`nvf_net::repl::Shadow`]), on the
//!   reliable stream. A value still as the plugins place it is not sent: both games
//!   have it.
//! - **Desync detector.** Every [`DIGEST_EVERY`] a guest hashes what it holds of the
//!   references it has made in its area; the host compares with its own, logs each one
//!   that differs (`replication desync:`) and sends it whole again. That also takes
//!   back what the guest's own save had changed there.
//! - **Looks (phase 1).** For every actor the host draws: its base, the level and rolls of
//!   its leveled picks, and the items it wears and holds (`World::wear_as` on the guest).
//!   Worn items come from the actor's inventory, rolled with the world's sequential
//!   random numbers, so two games disagree on them (queue items 28, 71); they are sent.
//! - **Actors (phase 3).** The moving actors go on the compact stream, 18 bytes each,
//!   at 20, 10 or 3 Hz by distance and view, only when their pose changed (and once a
//!   second while they stand), in place of the old `Npcs` message.
//! - **Loot stays per-player (owner, 2026-11-07).** Container and corpse contents are not
//!   sent, and a loose item one player takes stays for the others (its `deleted` flag is
//!   not replicated nor compared).
//! - **Players' drops are shared (owner, 2026-11-09, queue item 135).** An item a player
//!   drops (`RefState::player_drop`) has one copy, in the host's world: every player sees
//!   it ([`Value::Item`]) and its `deleted` flag goes to all, so whoever takes it takes it
//!   for everyone. A guest's drop goes to the host once it comes to rest
//!   ([`Loose::Dropped`]); the host makes it and tells the guest its number
//!   ([`Loose::Made`]), and the guest's own copy takes that number. A guest's pickup is
//!   its own game's at once and a request to the host ([`Loose::Took`]); the host's world
//!   decides who was first, and a guest that was not gives the item back
//!   ([`Loose::Refused`]), so nothing is doubled. The host's save keeps them.
//! - **Perf (item 72).** Every [`PERF_EVERY`] a `replication perf:` line on each side.
//!
//! Solo: every system returns at once without a lobby (R1).

use super::*;
use super::server::ops::{Command, Holder, How, Key, Live, Loose as KeptLoose, Ops, Outcome};
use nvf_net::repl::{self, comp, ActorPose, Change, Digest, Effect, Loose, PoseBone, Shadow, Value};
use std::collections::BTreeSet;
use std::time::Instant;
use bevy::tasks::{ComputeTaskPool, ParallelSliceMut};
use nvf_net::sessions::SessionId;
use bevy::text::FontSize;

/// How often the host sends changes and actor poses.
const TICK: f32 = 0.05;
/// How often the host goes over every reference it holds near each guest.
const SWEEP: f32 = 1.0;
/// How often a guest sends its digest.
const DIGEST_EVERY: f32 = 3.0;
/// A reference changed this recently is in flight, not out of step (`Repl::sent_at`)
/// [engineering choice: two digests].
const SETTLE: f32 = 2.0 * DIGEST_EVERY;
/// How often each side writes its perf line.
const PERF_EVERY: f32 = 5.0;
/// A player's area: its interior cell, or this far around it outdoors (game units).
const REACH: f32 = 9000.0;
/// A standing actor's pose goes again this often, so the guest keeps it.
const KEEP_ALIVE: f32 = 1.0;
/// How often a guest sends the pose of what it carries (seconds).
const CARRY_EVERY: f32 = 0.05;
/// A dropped or thrown object is followed at most this long before its last pose goes.
const CARRY_FALL_MAX: f32 = 10.0;
/// A guest keeps at most this many changes of one reference not made yet, this long
/// (seconds), waiting for its making (§26.50).
const EARLY_MAX: usize = 16;
const EARLY_KEEP: f32 = 10.0;
/// The most a reliable item takes (under `rel::ITEM_MAX`).
pub(super) const ITEM: usize = 1000;
/// Env var: the host's numbers in the window's corner.
pub const HUD_ENV: &str = "NVF_REPLICATION_HUD";
/// Env var (a test aid): the perf line also without a lobby, the solo baseline the
/// host's numbers are compared with. Without it solo runs none of this module.
pub const PERF_ENV: &str = "NVF_REPLICATION_PERF";

fn solo_perf() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(PERF_ENV).is_ok_and(|v| v == "1"))
}

impl HostStream {
    /// The NPCs found this frame (`share_npcs`) go to the actor stream; one whose space is
    /// not the one it was last found in went into another, and is noted with the one it
    /// left ([`HostStream::left`], §26.144).
    pub(in crate::online) fn take_npcs(&mut self, npcs: Vec<NpcState>, now: f32) {
        for n in npcs.iter().filter(|n| n.space != 0) {
            if let Some(&(space, feet, _)) = self.npc_spaces.get(&n.reference) {
                if space != n.space {
                    info!("online: {:08X} went from space {space:08X} into {:08X}: the players there are told for {LEFT_KEEP} s", n.reference, n.space);
                    self.left.insert(n.reference, Left { space, feet, at: now });
                }
            }
            self.npc_spaces.insert(n.reference, (n.space, n.feet, now));
        }
        // Back where it came from: nothing to tell.
        self.left.retain(|r, l| now - l.at < LEFT_KEEP && self.npc_spaces.get(r).is_none_or(|s| s.0 != l.space));
        // Not found for a while: its last space forgotten (it comes again as new).
        self.npc_spaces.retain(|_, s| now - s.2 < SPACE_FORGET);
        self.host_npcs = npcs;
    }

    /// The host's: no players, nothing kept of the NPCs.
    pub(in crate::online) fn clear_npcs(&mut self) {
        self.host_npcs.clear();
        self.left.clear();
        self.npc_spaces.clear();
    }

    /// The host's: whether a guest waits for its place's state.
    pub(in crate::online) fn sync_waits(&self) -> bool {
        !self.sync_asked.is_empty()
    }

    /// The server: reference `reference`'s state goes to player `id` again on the next
    /// round, whether it thinks the player has it or not (a refused act of the player's own
    /// game changed its copy, `online::server::checks`).
    pub(in crate::online) fn resend(&mut self, id: SessionId, reference: u32) {
        if let Some(s) = self.shadows.get_mut(&id) {
            s.forget(reference);
        }
        self.forced.entry(id).or_default().insert(reference);
    }

    /// The server: what it kept for session `slot`'s stream goes as it closes
    /// (`sessions::release`).
    pub(in crate::online) fn forget(&mut self, slot: SessionId) {
        self.loose_in.retain(|(id, _)| *id != slot);
        self.anims_for.retain(|id| *id != slot);
        self.grass_for.retain(|id| *id != slot);
        self.sync_asked.retain(|a| a.id != slot);
        self.shadows.remove(&slot);
        self.forced.remove(&slot);
        self.sent_at.remove(&slot);
        self.poses.remove(&slot);
        self.interest.remove(&slot);
        self.changes_sent.remove(&slot);
    }
}

impl Repl {
    /// A guest's digest goes on its next frame (the syncing screen's ask follows it on
    /// the same stream, so what its own save changed in its area is sent back first).
    pub(super) fn digest_now(&mut self) {
        self.last_digest = f32::MIN;
    }
}

/// A guest's ask for its place's state (`Effect::Sync`): where it stands, when it came,
/// and since when the host holds the guest there with the place loaded.
#[derive(Clone, Copy)]
struct SyncAsk {
    id: SessionId,
    serial: u32,
    place: Place,
    feet: [f32; 3],
    at: f32,
    there: Option<f32>,
    /// When it was last logged as slow.
    told: f32,
}

/// An ask is answered this long (seconds) after the host has the guest in its place, loaded
/// (the NPCs of that place are in the actor stream by then) ...
const SYNC_SETTLE: f32 = 0.1;
/// ... never before (§26.6): one that waits longer is logged this often, with what is
/// missing, and forgotten after [`SYNC_FORGET`] (the player has long given up: its game
/// asks again at its next trip).
const SYNC_SLOW: f32 = 5.0;
const SYNC_FORGET: f32 = 40.0;
/// How near its asked feet the host must hold the guest.
const SYNC_NEAR: f32 = 2000.0;

#[derive(Default)]
pub(super) struct Repl {
    /// A client: the forging test aid's acts sent (`checks::forged_acts`), and since when
    /// its character is ready.
    forge: (usize, Option<f32>),
    /// A client of an online server: its player's items that left by a move the server
    /// makes (dropped, a pickup given back), for `online::holdings` (form, count).
    pub excuses: Vec<(u32, i32)>,
    /// An online server's shared containers' messages heard, by sender (`online::stash`).
    pub stash_in: Vec<(SessionId, repl::Stash)>,
    /// An online server's barters and crafting heard, by sender (`online::trade`).
    pub trade_in: Vec<(SessionId, repl::Trade)>,
    /// An online server's wagers heard, by sender (`online::wagers`).
    pub wager_in: Vec<(SessionId, repl::Wager)>,
    /// An online server's own terminals' messages heard, by sender (`online::terminals`).
    pub term_in: Vec<(SessionId, repl::Term)>,
    /// An online server's script windows' messages heard, by sender (`server::scripting`,
    /// `online::script_windows`, §26.63).
    pub window_in: Vec<(SessionId, repl::Window)>,
    /// An online server's parties' messages heard, by sender (`online::party`, §26.84).
    pub party_in: Vec<(SessionId, repl::Party)>,
    /// An online server's houses' messages heard, by sender (`server::housing`; a
    /// player's game: the houses' cards, `nvforever`'s `online::houses`; §26.119).
    pub house_in: Vec<(SessionId, repl::House)>,
    /// The server: what the players ask to build or take away in their houses
    /// (`repl::House::Place`, `Remove`; `server::building`, §26.131).
    pub build_in: Vec<(SessionId, repl::House)>,
    /// An online server's factions' messages heard, by sender (`server::factions`; a
    /// player's game: each player's faction, `online::factions`; §26.123).
    pub faction_in: Vec<(SessionId, repl::Faction)>,
    /// An online server's deaths and respawns heard, by sender (`online::life`).
    pub life_in: Vec<(SessionId, repl::Life)>,
    /// An online server's accounts' messages heard, by sender (`online::accounts`).
    pub account_in: Vec<(SessionId, repl::Account)>,
    /// A client's: its NPCs' health as the host's world has it (the actor stream), for
    /// the bars over their heads (`nvf_play::world_marks::NpcHealthHeard`).
    pub npc_health: HashMap<u32, u8>,
    /// A client's: loose items this player picked up this frame (`nvf_play::activate::PickedUp`).
    pub picked: Vec<u32>,
    /// The host's: body parts gone here, for the guests ([`dismember_out`]); a guest's:
    /// those the host sent, to take off here ([`dismember_in`]).
    dismembered: Vec<Effect>,
    /// The host's: grass patches its fires lit, for the guests ([`grass_fire_out`]); a
    /// guest's: those the host sent, to burn here ([`grass_fire_in`]).
    grass_lit: Vec<Effect>,
    /// A guest's: the NPCs the host listed for the answer of this serial (`Effect::Here`).
    pub(super) here_in: (u32, HashSet<u32>),
    /// A guest's: the serial of the host's last answer to its `Effect::Sync`, once the
    /// snapshot it closes came whole (online-server.md §26.50).
    pub sync_done: Option<u32>,
    /// A guest's: the snapshot under way (`Effect::SyncStart`): its serial and the changes
    /// heard since it started.
    snapshot: Option<(u32, u32)>,
    /// A guest's: the last ask whose snapshot came short or on a stream started again since
    /// (asked again, `client::syncing`).
    pub sync_failed: Option<u32>,
    /// A guest's: the host's streams heard (each [`Event::RelReset`] a new generation):
    /// an ask made on an earlier one is asked again (`client::syncing`).
    pub generation: u32,
    /// A guest's: changes for references not made here yet (their `Exists` or `Item` not
    /// heard), applied once they are (§26.50: a reference is made before its components).
    early: HashMap<u32, (f32, Vec<Change>)>,
    /// A guest's: when the stream last set each reference's enabled flag. The host's
    /// presence list, made up to two seconds before and paged, does not undo it
    /// (`online::STREAM_WINS`; item 181: Old World Blues' drive-in refs, enabled by the
    /// stream at join, were disabled again by an older list for 6 s).
    pub enabled_heard: HashMap<u32, f32>,
    /// The host's: the bodies at rest here, as [`Value::Pose`] by reference
    /// ([`corpses_out`]); a guest's: those the host sent, to lay down here ([`corpses_in`]).
    host_rest: HashMap<u32, Value>,
    poses_in: Vec<(u32, Vec<Option<PoseBone>>)>,
    /// A guest's: references the host enabled or disabled that this game changed too, for
    /// their visuals and collision to follow ([`nvf_play::RefChanged`]).
    refreshed: Vec<u32>,
    // The host's.
    // The guest's.
    /// Its events, by the session they came from (the server's players'; a player's game:
    /// `SessionId::SERVER`, its server's).
    pub inbox: Vec<(SessionId, Event)>,
    /// The guest's: its inbox waits for its own game to be kept (`replicate`), told once.
    held_for_solo: bool,
    /// Per actor: what its Look, Anim and Life said.
    slow: HashMap<u32, Slow>,
    /// The guest's: actors the host had dead and now has alive (a respawn, online-server.md
    /// §26.28), for `respawned_npcs` to make anew here.
    pub(in crate::online) revived: Vec<u32>,
    last_digest: f32,
    applied: u64,
    corrections: u64,
    /// The guest's: corrections since the last perf line, by reference and component,
    /// so a run of them names what the host keeps changing.
    corrected: HashMap<(u32, u8), u64>,
    poses_heard: u64,
    /// The lowest (here - host) clock difference seen, and the newest round's.
    lag_floor: Option<i64>,
    lag: Vec<f32>,
    effects_played: u64,
    /// A guest's own dropped items (queue item 135) not yet at rest: since when, where it
    /// was last seen and since when it has lain there; and those sent to the host.
    drops_waiting: HashMap<u32, (f32, [f32; 3], f32)>,
    drops_sent: BTreeSet<u32>,
    /// A guest's copies of the players' dropped items in the host's world (base, count),
    /// and those the host's world took away (its own pickup or another player's).
    shared: HashMap<u32, (u32, i32)>,
    host_took: BTreeSet<u32>,
    /// Players' drops made, taken and refused (both sides).
    loose: u64,
    /// The object this guest's physics moves (held, or falling after it let go), the
    /// time it was let go, and when its pose last went to the host.
    carrying: Option<(u32, Option<f32>)>,
    last_carry: f32,
    carries_sent: u64,
    /// The carried objects heard and put here (the server's: its players'; a player's:
    /// the server's).
    carries_heard: u64,
    // Both.
    perf: Perf,
}

/// The server's half of the stream (stage 5, `state::ServerReplication`): what it sent to
/// whom (the shadows, the poses, when each reference went), what each player's area held,
/// the syncing screens' asks, the rules and animations owed after a stream's new start,
/// the guests' carried objects, burning landings and drops heard.
#[derive(Default)]
pub(in crate::online) struct HostStream {
    /// An online server's drops and pickups heard, checked after the stream is read
    /// (`online::server::checks`).
    pub(in crate::online) loose_in: Vec<(SessionId, Loose)>,
    /// The host's: the friendly-fire rule as last sent to the guests (`None`: send it).
    rules_sent: Option<(bool, u8)>,
    /// The host's: guests whose stream started again, to be told the animation group
    /// each reference was last asked to play (a rocket bay a script opened before they
    /// joined stays open for them).
    anims_for: Vec<SessionId>,
    /// The host's: the guests' burning landings ([`grass_fire_out`] hands them to the
    /// fires here).
    grass_asked: Vec<nvf_play::grass_fire::Landed>,
    /// The host's: guests to send every patch burning or burnt out now
    /// (`Fires::snapshot`): one whose stream started (a join), and one that asked for the
    /// syncing screen's answer, standing in its place with its cells loaded.
    grass_for: Vec<SessionId>,
    /// The host's: guests that asked for the syncing screen's answer (`Effect::Sync`),
    /// with their serial: their whole area goes again at the next sweep, then the answer.
    sync_asked: Vec<SyncAsk>,
    /// The host's: players' interiors loaded with their NPCs drawn (`areas::online_areas`;
    /// looked at only while a guest waits for an answer).
    pub(in crate::online) inside_ready: HashSet<u32>,
    shadows: HashMap<SessionId, Shadow>,
    /// References to send whole to a guest (a digest differed, or the stream started again).
    forced: HashMap<SessionId, BTreeSet<u32>>,
    /// The host's: when each reference's last change went to each guest. A digest is
    /// late by up to [`DIGEST_EVERY`] and the trip, so a reference that moves all the
    /// time (a tumbleweed in the wind) always differs from the host's copy by then; one
    /// changed within [`SETTLE`] is not a desync (night of 2026-11-09: two tumbleweeds
    /// were sent whole again every digest, a guest's corrections matching its changes).
    sent_at: HashMap<SessionId, HashMap<u32, f32>>,
    dirty: BTreeSet<FormId>,
    last_tick: f32,
    last_sweep: f32,
    /// The NPCs `share_npcs` found this frame, for the actor stream.
    pub(in crate::online) host_npcs: Vec<NpcState>,
    /// The NPCs that went into another space lately (through a load door, a script's
    /// move), each with the space it left, where it stood there and when (`share_npcs`):
    /// the players in the space it left are sent its states in the new one for a while
    /// ([`npc_for`], §26.144), so their games take it out of their place.
    pub(in crate::online) left: HashMap<u32, Left>,
    /// Each NPC's space and feet when last found, and when ([`HostStream::take_npcs`]).
    npc_spaces: HashMap<u32, (u32, [f32; 3], f32)>,
    /// Each guest's poses as last sent: when, and the pose.
    poses: HashMap<SessionId, HashMap<u32, (f32, ActorPose)>>,
    /// What each guest's area held at the last sweep.
    interest: HashMap<SessionId, usize>,
    changes_sent: HashMap<SessionId, u64>,
    desyncs: u64,
    effects_sent: u64,
}

#[derive(Default, Clone)]
struct Slow {
    base: u32,
    level: u16,
    all_levels: bool,
    rolls: u8,
    furniture: u32,
    weapon: u32,
    dead: bool,
    hostile: bool,
    /// Its interior cell or worldspace in the host's world (`net::NpcState::space`).
    space: u32,
}

#[derive(Default)]
struct Perf {
    since: Option<f32>,
    frames: Vec<f32>,
    /// Milliseconds spent in replication, per frame.
    spent: Vec<f32>,
    traffic: HashMap<u8, net::Traffic>,
}

impl Perf {
    fn add_spent(&mut self, ms: f32) {
        if let Some(last) = self.spent.last_mut() {
            *last += ms;
        }
    }
}

/// Every frame: the frame time, and a new slot for the replication time spent in it.
pub(super) fn frame_clock(mut online_state: ResMut<OnlineState>, real: Res<Time<Real>>) {
    if online_state.link.is_none() && !solo_perf() {
        return;
    }
    let p = &mut online_state.repl.perf;
    p.frames.push(real.delta_secs() * 1000.0);
    p.spent.push(0.0);
}

fn percentile(v: &[f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    s[((s.len() - 1) as f32 * q).round() as usize]
}

fn average(v: &[f32]) -> f32 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f32>() / v.len() as f32
    }
}

/// An online game (a server, or one of its clients): the loose items in the world are
/// one world's, the server's, not each player's (online-server.md D10; the owner's
/// online test of 2026-11-28: an item one player took stayed for the others). Set each
/// frame by [`replicate`]; the same on every side of a session.
static ONLINE_LOOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn online_loot() -> bool {
    ONLINE_LOOT.load(std::sync::atomic::Ordering::Relaxed)
}

/// The values of reference `r` that every game must agree on (no actor's Look, Life or
/// Anim: those come from the drawn actors): from its state, or its placement when it has
/// none. `None` for a reference neither has.
fn world_values(world: &fnv_sim::World, r: FormId) -> Option<Vec<Value>> {
    let placed = world.placed.get(r);
    let (base, st) = match world.peek(r) {
        Some(st) => (st.base, Some(st)),
        None => (placed?.base, None),
    };
    let data = world.forms.get(base).map(|b| &b.data);
    let actor = matches!(data, Some(fnv_sim::forms::BaseData::Actor(_)));
    let item = matches!(data, Some(fnv_sim::forms::BaseData::Item(_)));
    let mut out = Vec::with_capacity(5);
    let (enabled, deleted) = match st {
        Some(s) => (s.enabled(), s.deleted()),
        None => (!placed.is_some_and(|p| p.initially_disabled()), false),
    };
    // A player's dropped item is made first on a guest that has not got it (module notes);
    // online, any item the server made (an NPC's dropped weapon, a script's).
    let online = online_loot();
    let shared = item && r.is_dynamic() && st.is_some_and(|s| s.player_drop || (online && r.0 < GUEST_CREATED));
    if let (true, Some(s)) = (shared, st) {
        out.push(Value::Item { base: base.0, count: s.count, cell: s.cell.map_or(0, |c| c.0), pos: s.pos, rot: s.rot, mods: s.extra.mods, condition: s.extra.condition });
    }
    let at = match st {
        Some(s) => Some((s.cell, s.pos, s.rot, s.scale)),
        None => placed.map(|p| (p.cell, p.pos, p.rot, None)),
    };
    // A reference the host made is made first, its components after (online-server.md
    // §26.50: before, its Enabled and Place went first and were dropped on a guest that
    // had no such reference yet).
    if let (false, Some((cell, pos, rot, _))) = (actor, at) {
        if r.is_dynamic() && !item && !matches!(data, Some(fnv_sim::forms::BaseData::Projectile { .. })) {
            out.push(Value::Exists { base: base.0, cell: cell.map_or(0, |c| c.0), pos, rot });
        }
    }
    // A loose item one player took is still there for the others (per-player loot), but
    // not one a player dropped.
    out.push(Value::Enabled { enabled, deleted: deleted && (!item || shared || online) });
    if !actor {
        let (cell, pos, rot, scale) = at?;
        out.push(Value::Place { cell: cell.map_or(0, |c| c.0), pos, rot, scale: scale.unwrap_or(0.0) });
    }
    if placed.is_some_and(|p| p.teleport.is_none()) && matches!(data, Some(fnv_sim::forms::BaseData::Door(_))) {
        out.push(Value::Open(st.map_or(placed.is_some_and(|p| p.open_by_default), |s| s.open)));
    }
    if let Some(l) = world.lock_of(r) {
        out.push(Value::Lock { has: true, locked: l.locked, level: l.level });
    } else if placed.is_some_and(|p| p.lock.is_some()) {
        out.push(Value::Lock { has: false, locked: false, level: 0 });
    }
    Some(out)
}

/// Whether `v` is what the plugins give `r` (both games have it without being told).
fn is_authored(world: &fnv_sim::World, r: FormId, v: &Value) -> bool {
    let Some(p) = world.placed.get(r) else { return false };
    match v {
        Value::Enabled { enabled, deleted } => *enabled == !p.initially_disabled() && !*deleted,
        Value::Place { cell, pos, rot, scale } => *cell == p.cell.map_or(0, |c| c.0) && *pos == p.pos && *rot == p.rot && *scale == 0.0,
        Value::Open(o) => *o == p.open_by_default,
        Value::Lock { has, locked, .. } => *has == p.lock.is_some() && (*locked || !*has),
        _ => false,
    }
}

/// Where an NPC that went into another space was ([`HostStream::left`]).
#[derive(Clone, Copy, Debug)]
pub(in crate::online) struct Left {
    /// The space it left (an interior cell, a worldspace).
    pub(in crate::online) space: u32,
    /// Its feet there, last.
    pub(in crate::online) feet: [f32; 3],
    /// When it was first seen in the new space (seconds of `Time`).
    pub(in crate::online) at: f32,
}

/// How long (seconds) the players in the space an NPC left are sent its states in the new
/// one ([`HostStream::left`]): a few of the slowest poses and a change tick [design].
pub(in crate::online) const LEFT_KEEP: f32 = 3.0;
/// An NPC not found this long (seconds) has its last space forgotten [design: longer than
/// the server goes on sending one it stopped drawing, `NPC_LINGER`].
const SPACE_FORGET: f32 = 30.0;

/// Whether `feet` and `at` are in one square of exterior cells [`AREA_CELLS`] each way
/// from the cell at `at` (the cells the server simulates round a player, `areas`).
fn in_square(feet: [f32; 3], at: [f32; 3]) -> bool {
    let (a, b) = (fnv_world::cell_of(feet[0], feet[1]), fnv_world::cell_of(at[0], at[1]));
    (a.0 - b.0).abs() <= AREA_CELLS && (a.1 - b.1).abs() <= AREA_CELLS
}

/// Whether the host's NPC `n` is near a guest in `place` at `feet` (P4: each guest is sent
/// the NPCs near it alone): in its interior, or in its worldspace within [`REACH`] or in
/// the square of cells round it the server simulates ([`AREA_CELLS`], the cells the
/// player's game draws: within [`REACH`] alone, those 9,000 to 12,000 units off were drawn
/// where the player's own game had them, §26.144). One whose space is not said is sent.
fn npc_near(n: &nvf_net::net::NpcState, place: Place, feet: [f32; 3]) -> bool {
    match place {
        _ if n.space == 0 => true,
        Place::Interior(c) => n.space == c,
        Place::Exterior(w) => n.space == w && ((n.feet[0] - feet[0]).hypot(n.feet[1] - feet[1]) <= REACH || in_square(n.feet, feet)),
    }
}

/// Whether the host's NPC `n` goes to a guest in `place` at `feet`: near it
/// ([`npc_near`]), or gone lately from its space into another (`left`, [`LEFT_KEEP`])
/// from where it would have been near. Such a guest is told where it went, so its game
/// takes it out of its place: before, it was sent nothing more, and its copy stood at
/// the door, where no hit on it reached the server's, until it was hidden as unheard
/// (§26.144).
fn npc_for(n: &nvf_net::net::NpcState, place: Place, feet: [f32; 3], left: &HashMap<u32, Left>, now: f32) -> bool {
    npc_near(n, place, feet)
        || left.get(&n.reference).filter(|l| now - l.at < LEFT_KEEP && l.space != n.space).is_some_and(|l| npc_near(&nvf_net::net::NpcState { space: l.space, feet: l.feet, ..*n }, place, feet))
}

fn in_area(world: &fnv_sim::World, r: FormId, place: Place, feet: [f32; 3]) -> bool {
    let (cell, pos) = match world.peek(r) {
        Some(s) => (s.cell, s.pos),
        None => match world.placed.get(r) {
            Some(p) => (p.cell, p.pos),
            None => return false,
        },
    };
    match place {
        Place::Interior(c) => cell.is_some_and(|x| x.0 == c),
        Place::Exterior(w) => cell.and_then(|c| world.placed.world_of(c)).is_some_and(|x| x.0 == w) && (pos[0] - feet[0]).hypot(pos[1] - feet[1]) <= REACH,
    }
}

/// The server's receive phase ([`super::OnlineSet::Receive`], stage 5): its players'
/// messages of this frame sorted into the systems' queues ([`host_inbox`]), before the
/// commands phase takes them.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn receive(
    (time, sessions): (Res<Time>, Res<crate::online::Sessions>),
    mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>,
    (mut sim, mut script, phys): (Option<ResMut<nvf_play::sim::SimState>>, Option<ResMut<nvf_play::script::ScriptState>>, Option<Res<nvf_play::phys::PhysState>>),
    mut repose: MessageWriter<nvf_play::RefRepose>,
    (mut chats, mut gms, mut zones): (ResMut<super::chat::Chats>, ResMut<super::gm::Gms>, ResMut<super::zones::Zones>),
) {
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    ONLINE_LOOT.store(super::server() || online_state.server_heard(), std::sync::atomic::Ordering::Relaxed);
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    // A world loading: the messages wait in the inbox (as before the split).
    let Some(sim) = sim.as_deref_mut() else { return };
    for id in host_inbox(online_state, (&mut *chats, &mut *gms, &mut *zones), vet, srepl, chars, &sessions, sim, script.as_deref_mut(), phys.as_deref(), time.elapsed_secs()) {
        repose.write(nvf_play::RefRepose { form_id: id });
    }
}

/// The server's players' drops and pickups (the commands phase, stage 5): [`host_loose`].
#[allow(clippy::too_many_arguments)]
pub(super) fn loose_server(time: Res<Time>, mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<super::PersistenceQueue>, sessions: Res<super::Sessions>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    // A world loading: the drops and pickups wait in their queue.
    let Some(sim) = sim.as_deref_mut() else { return };
    host_loose(&mut online_state, vet, srepl, chars, &sessions, &mut persist, sim, time.elapsed_secs());
}

/// The chat's, the game master's and the safe zones' inboxes, filled here and read by their
/// own systems (§26.60: their own resources, out of `OnlineState`).
type Talk<'a> = (&'a mut super::chat::Chats, &'a mut super::gm::Gms, &'a mut super::zones::Zones);

/// The host's side and the guest's, each frame (module notes).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn replicate(
    mut commands: Commands,
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut pres: ResMut<crate::online::ClientPresentation>, mut crepl: ResMut<crate::online::ClientReplication>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>,
    (mut sim, mut script, actor_world, mut residents): (Option<ResMut<nvf_play::sim::SimState>>, Option<ResMut<nvf_play::script::ScriptState>>, Option<Res<ActorWorld>>, Option<ResMut<Residents>>),
    loc: Option<Res<Location>>,
    player: Option<Res<Player>>,
    (grab, mut phys, mut repose, mut changed): (Option<Res<nvf_play::grab::GrabState>>, Option<ResMut<nvf_play::phys::PhysState>>, MessageWriter<nvf_play::RefRepose>, MessageWriter<nvf_play::RefChanged>),
    solo: Option<Res<nvf_play::save::JoinedServer>>,
    mut picked: MessageReader<nvf_play::activate::PickedUp>,
    sessions: Res<crate::online::Sessions>,
    (mut chats, mut gms, mut zones): (ResMut<super::chat::Chats>, ResMut<super::gm::Gms>, ResMut<super::zones::Zones>),
) {
    let pres = &mut *pres;
    let crepl = &mut *crepl;
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    let started = Instant::now();
    let now = time.elapsed_secs();
    let online_state = &mut *online_state;
    ONLINE_LOOT.store(super::server() || online_state.server_heard(), std::sync::atomic::Ordering::Relaxed);
    online_state.repl.picked.extend(picked.read().map(|p| p.reference));
    let Some(link) = online_state.link.as_ref() else {
        if let Some(s) = sim.as_deref_mut() {
            s.world.set_tracking(false);
        }
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            rt.game.online_effects = None;
        }
        if !srepl.stream.shadows.is_empty() || !online_state.repl.slow.is_empty() {
            online_state.repl = Repl::default();
            srepl.stream = HostStream::default();
        }
        if let Some(p) = phys.as_deref_mut().filter(|p| !p.follow_only.is_empty()) {
            p.follow_only.clear();
        }
        if solo_perf() {
            perf_line(online_state, pres, srepl, now);
        }
        return;
    };
    let host = link.is_host();
    let Some(sim) = sim.as_deref_mut() else { return };
    // What this game's physics carries goes to the other players: a guest's to the host,
    // the host's to every guest.
    send_carry(online_state, grab.as_deref(), phys.as_deref(), now);
    let moved = if host {
        host_side(online_state, srepl, &sessions, sim, script.as_deref_mut(), actor_world.as_deref(), now);
        Vec::new()
    } else if solo.is_none() {
        // Not before this game is kept as the guest's own (`nvf_play::save::JoinedServer`,
        // online_state.rs module notes): what the host's stream changes here (an NPC dressed as the
        // host has it, `World::wear_as`) would be kept in it, and every save this guest
        // makes is that game. Queue item 165: a Goodsprings Powder Ganger the host had dead
        // and searched was undressed here (`wear_as` with no items) before the game was
        // kept, and stood in his underwear when the owner loaded that save solo. The
        // stream waits in the inbox meanwhile.
        if !online_state.repl.held_for_solo && !online_state.repl.inbox.is_empty() {
            online_state.repl.held_for_solo = true;
            info!("replication: the host's stream waits until this game is kept as the guest's own");
        }
        Vec::new()
    } else {
        if std::mem::take(&mut online_state.repl.held_for_solo) {
            info!("replication: this game is kept as the guest's own; the host's stream ({} messages waiting) is applied", online_state.repl.inbox.len());
        }
        let moved = guest_side(&mut commands, online_state, (&mut *chats, &mut *gms, &mut *zones), pres, crepl, sim, script.as_deref_mut(), residents.as_deref_mut(), (loc.as_deref(), player.as_deref(), phys.as_deref()), now);
        forge(online_state, chars, sim, now);
        for (form, n) in std::mem::take(&mut online_state.repl.excuses) {
            chars.characters.excuse(form, n);
        }
        moved
    };
    // A guest's copies of the objects the host's world moves follow the host: this
    // game's physics does not write them back (`PhysState::follow_only`), or its own
    // simulation of a rolling object would differ from the host's and the desync
    // detector would send it again every digest (night of 2026-11-09). What this guest
    // carries is its own until it is put down.
    if let Some(p) = phys.as_deref_mut() {
        if host {
            if !p.follow_only.is_empty() {
                p.follow_only.clear();
            }
        } else {
            p.follow_only.extend(moved.iter().copied());
            if let Some((id, _)) = online_state.repl.carrying {
                p.follow_only.remove(&id);
            }
        }
    }
    for id in moved {
        repose.write(nvf_play::RefRepose { form_id: id });
    }
    // The host's enables and disables of what is not an actor (the actors' drawing
    // follows their flags itself): the wreck of the Volare! B-29, disabled on the
    // host, stayed drawn on a guest whose world had it disabled (item 186, laptop run
    // q171-lm-volare-plane-2).
    // Their enable children with them (Sunny's bottles follow VCG02BottleMarkerREF: the
    // stream enabled the marker, the bottles were drawn with no collision body, and a
    // guest's shots went through them; owner playtest 2026-11-22).
    let refreshed = std::mem::take(&mut online_state.repl.refreshed);
    if !refreshed.is_empty() {
        for r in super::with_enable_children(sim.refs, refreshed.into_iter().map(FormId).collect()) {
            changed.write(nvf_play::RefChanged::new(r.0));
        }
    }
    let ms = started.elapsed().as_secs_f32() * 1000.0;
    online_state.repl.perf.add_spent(ms);
    perf_line(online_state, pres, srepl, now);
}

/// A guest: the pose of the object its physics moves goes to the host while held, and
/// after it lets go until the body sleeps (a throw, a drop), so the host's game moves its
/// own copy (the host is the world's authority; nothing else tells it).
fn send_carry(online_state: &mut OnlineState, grab: Option<&nvf_play::grab::GrabState>, phys: Option<&nvf_play::phys::PhysState>, now: f32) {
    let (Some(link), Some(phys)) = (online_state.link.as_ref(), phys) else { return };
    let r = &mut online_state.repl;
    let held = grab.and_then(|g| g.held.as_ref()).and_then(|h| match h.on {
        fnv_phys::GripOn::Ref(id) => Some(id),
        fnv_phys::GripOn::Ragdoll(_) => None,
    });
    match (held, r.carrying) {
        (Some(id), Some((was, _))) if id == was => r.carrying = Some((id, None)),
        (Some(id), _) => {
            info!("replication: carrying {id:#010X}: its pose goes to the other players");
            r.carrying = Some((id, None));
        }
        (None, Some((id, None))) => r.carrying = Some((id, Some(now))),
        _ => {}
    }
    let Some((id, let_go)) = r.carrying else { return };
    if now - r.last_carry < CARRY_EVERY {
        return;
    }
    r.last_carry = now;
    let Some((pos, rot, sleeping)) = phys.ref_pose_now(id) else {
        r.carrying = None;
        return;
    };
    let done = let_go.is_some_and(|t| sleeping || now - t >= CARRY_FALL_MAX);
    link.send_reliable(None, repl::pack_carry(&repl::Carry { reference: id, pos, rot, done }));
    r.carries_sent += 1;
    if done {
        info!("replication: {id:#010X} at rest at {pos:?}: its last pose went to the other players");
        r.carrying = None;
    }
}

/// The server tells player `id`, whose stream started anew, the rules at once (online-server.md
/// §26.2): a player's game sends its reliable items (its log-in) only once it has heard
/// the server's stream, and the rest of the stream waits for a player placed in the world,
/// which a player is only once logged in. The whole area follows later as before.
pub(super) fn tell_rules(link: &Link, id: u8, friendly_fire: bool, unlocked: u8) {
    for item in repl::pack_effects(&[Effect::Rules { friendly_fire, unlocked }], ITEM) {
        link.send_reliable(Some(id), item);
    }
}

/// The server's: its players' messages of this frame taken (the receive phase,
/// [`super::OnlineSet::Receive`], stage 5): their log-ins at once; with players placed, the
/// rest sorted into each system's queue (the stash's, the trades', the chat's ...), a
/// carry's move put on the world, a digest compared and a syncing screen's ask noted. The
/// references a carry moved (their collision follows). Before, the stream's writing did
/// this in the middle of its frame ([`replicate`]), and the systems that take the queues
/// ran after the stream; now they run after this, in the commands phase.
#[allow(clippy::too_many_arguments)]
fn host_inbox(online_state: &mut OnlineState, talk: Talk<'_>, vet: &mut crate::online::ServerChecks, srepl: &mut crate::online::ServerReplication, chars: &mut crate::online::ServerCharacters, sessions: &super::Sessions, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, phys: Option<&nvf_play::phys::PhysState>, now: f32) -> Vec<u32> {
    let mut moved = Vec::new();
    let r = &mut online_state.repl;
    let h = &mut srepl.stream;
    // The account's messages go on at once, placed players or not: a player's state is
    // taken only once it is logged in (online-server.md §26.2), so its log-in must not
    // wait for one.
    let (accounts, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut r.inbox).into_iter().partition(|(_, e)| matches!(e, Event::Reliable { item, .. } if repl::unpack_account(item).is_some()));
    r.inbox = rest;
    for (id, e) in accounts {
        if let Event::Reliable { item, .. } = e {
            r.account_in.extend(repl::unpack_account(&item).map(|m| (id, m)));
        }
    }
    let guests = online_state.peers.guests(sessions);
    if guests.is_empty() {
        return moved;
    }
    for (id, e) in std::mem::take(&mut r.inbox) {
        match e {
            Event::RelReset { .. } => {
                h.rules_sent = None;
                if !h.anims_for.contains(&id) {
                    h.anims_for.push(id);
                }
                if !h.grass_for.contains(&id) {
                    h.grass_for.push(id);
                }
                h.shadows.remove(&id);
                h.sent_at.remove(&id);
                h.poses.remove(&id);
                info!("replication: player {} starts again: the whole area goes to it", id.slot() + 1);
            }
            Event::Reliable { item, .. } => {
                if let Some(c) = repl::unpack_carry(&item) {
                    // A guest carries this object: the host's copy goes where the guest
                    // has it; the other guests get it by the change log (the write
                    // touches it); the carrier is not sent its own move back.
                    let rf = FormId(c.reference);
                    // An online server's check (§26.31): a loose object or a body near the
                    // carrier, put down within reach of it.
                    if super::server() {
                        use super::server::checks;
                        let actor = online_state.peers.stand_in(id);
                        let at = actor.and_then(|a| checks::spot_of(&sim.world, a));
                        let base = sim.world.peek(rf).map(|s| s.base).or_else(|| sim.world.placed.get(rf).map(|p| p.base));
                        let dynamic = phys.map(|p| p.world.ref_spins(rf.0)).filter(|b| !b.is_empty()).map(|b| b.iter().any(Option::is_some));
                        let living = sim.is_actor(rf.0) && !script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(rf));
                        let kind = checks::Carried { sig: base.and_then(|b| sim.forms.sig(b)), item: base.is_some_and(|b| sim.world.forms.item(b).is_some()), living, dynamic };
                        if let Err(why) = checks::judge_carry(kind, at, checks::spot_of(&sim.world, rf), c.pos) {
                            let who = online_state.peers.of(id).map_or_else(|| format!("player {}", id.slot() + 1), |p| p.name.clone());
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "carry", &format!("{} {rf}: {why}", sim.ref_name(None, rf.0).unwrap_or("?")), now);
                            }
                            h.resend(id, c.reference);
                            continue;
                        }
                    }
                    let Ok(s) = sim.world.get(rf) else { continue };
                    s.pos = c.pos;
                    s.rot = c.rot;
                    if !moved.contains(&c.reference) {
                        moved.push(c.reference);
                    }
                    r.carries_heard += 1;
                    if c.done {
                        info!("replication: player {} put {} {rf} down at {:?}", id.slot() + 1, sim.ref_name(None, rf.0).unwrap_or("?"), c.pos);
                    }
                    if let Some(values) = world_values(&sim.world, rf) {
                        let shadow = h.shadows.entry(id).or_default();
                        for v in values.iter().filter(|v| v.comp() == comp::PLACE) {
                            shadow.take(rf.0, v);
                        }
                    }
                } else if let Some(l) = repl::unpack_loose(&item) {
                    h.loose_in.push((id, l));
                } else if let Some(m) = repl::unpack_stash(&item) {
                    r.stash_in.push((id, m));
                } else if let Some(m) = repl::unpack_trade(&item) {
                    r.trade_in.push((id, m));
                } else if let Some(m) = repl::unpack_wager(&item) {
                    r.wager_in.push((id, m));
                } else if let Some(m) = repl::unpack_chat(&item) {
                    talk.0.inbox.push((id, m));
                } else if let Some(m) = repl::unpack_gm(&item) {
                    talk.1.inbox.push((id, m));
                } else if let Some(m) = repl::unpack_term(&item) {
                    r.term_in.push((id, m));
                } else if let Some(m) = repl::unpack_window(&item) {
                    r.window_in.push((id, m));
                } else if let Some(m) = repl::unpack_party(&item) {
                    r.party_in.push((id, m));
                } else if let Some(m @ repl::House::Buy { .. }) = repl::unpack_house(&item) {
                    r.house_in.push((id, m));
                } else if let Some(m @ (repl::House::Place { .. } | repl::House::Remove { .. })) = repl::unpack_house(&item) {
                    r.build_in.push((id, m));
                } else if let Some(m @ repl::Faction::Open) = repl::unpack_faction(&item) {
                    r.faction_in.push((id, m));
                } else if let Some(m) = repl::unpack_life(&item) {
                    r.life_in.push((id, m));
                } else if let Some(m) = repl::unpack_account(&item) {
                    r.account_in.push((id, m));
                } else if let Some(effects) = repl::unpack_effects(&item) {
                    // A guest behind its syncing screen (item 186): its whole area again,
                    // at a sweep now, and then the answer.
                    for e in effects {
                        if let Effect::GrassLanded { pos, item } = e {
                            // An online server's check (§26.31): near the player, of what it
                            // holds, has in hand or spent lately.
                            if super::server() {
                                use super::server::checks;
                                let actor = online_state.peers.stand_in(id);
                                let at = actor.and_then(|a| checks::spot_of(&sim.world, a));
                                let in_hand = online_state.peers.of(id).and_then(|p| p.samples.back()).map_or(0, |(_, s)| s.weapon);
                                let had = super::characters::held_by(&chars.characters, actor, &sim.world, id, item).is_some_and(|n| n > 0) || sessions.if_live(id).is_some_and(|s| vet.hits.has_spent(s, &[(item, 0)], now, super::server::hits::THROWN_WINDOW));
                                let blast = matches!(sim.forms.sig(FormId(item)).as_ref().map(|s| &s[..]), Some(b"EXPL" | b"ENCH" | b"PROJ"));
                                let space = at.and_then(|a| a.0);
                                if let Err(why) = checks::judge_grass(at, (space, pos), item == in_hand || had, blast && in_hand != 0) {
                                    let who = online_state.peers.of(id).map_or_else(|| format!("player {}", id.slot() + 1), |p| p.name.clone());
                                    if let Some(s) = sessions.if_live(id) {
                                        vet.checks.refuse(chars.characters.store(), &who, s, "grass fire", &format!("{item:#010X} at ({:.0}, {:.0}, {:.0}): {why}", pos[0], pos[1], pos[2]), now);
                                    }
                                    continue;
                                }
                            }
                            h.grass_asked.push(nvf_play::grass_fire::Landed { point: pos, item: FormId(item), by: None });
                            continue;
                        }
                        if let Effect::Sync { serial, done: false, place, feet, .. } = e {
                            info!("replication: player {} asks to be synced in {place:?} ({serial})", id.slot() + 1);
                            h.sync_asked.retain(|a| a.id != id);
                            h.sync_asked.push(SyncAsk { id, serial, place, feet, at: now, there: None, told: now });
                        }
                    }
                } else if let Some(d) = repl::unpack_digest(&item) {
                    let shadow = h.shadows.entry(id).or_default();
                    let sent_at = h.sent_at.entry(id).or_default();
                    for (reference, theirs) in d.refs {
                        let rf = FormId(reference);
                        let Some(mine) = world_values(&sim.world, rf) else { continue };
                        if sent_at.get(&reference).is_some_and(|&t| now - t < SETTLE) {
                            continue;
                        }
                        if repl::digest_of(&mine) != theirs {
                            h.desyncs += 1;
                            let what: Vec<String> = mine.iter().filter(|v| !shadow.of(reference).any(|s| s == *v)).map(|v| format!("{v:?}")).collect();
                            info!("replication desync: player {} holds {} {rf} unlike the host ({}): sent again", id.slot() + 1, sim.ref_name(None, rf.0).unwrap_or("?"), if what.is_empty() { "its own change".to_string() } else { what.join(", ") });
                            shadow.forget(reference);
                            h.forced.entry(id).or_default().insert(reference);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    moved
}

/// The host's side of the stream (its players' messages were taken in the receive phase,
/// [`host_inbox`]): the script effects and rules sent, and each tick the changes each
/// player's area holds.
fn host_side(online_state: &mut OnlineState, srepl: &mut crate::online::ServerReplication, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, mut script: Option<&mut nvf_play::script::ScriptState>, aw: Option<&ActorWorld>, now: f32) {
    // Which locks open for anyone, as the rules say (kept over a world loaded anew).
    sim.world.set_unlocked(online_state.unlocked & repl::UNLOCK_DOORS != 0, online_state.unlocked & repl::UNLOCK_CONTAINERS != 0);
    let Some(link) = online_state.link.as_ref() else { return };
    let r = &mut online_state.repl;
    let h = &mut srepl.stream;
    let guests = online_state.peers.guests(sessions);
    let game = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game);
    if guests.is_empty() {
        sim.world.set_tracking(false);
        h.dirty.clear();
        if let Some(g) = game {
            g.online_effects = None;
        }
        return;
    }
    sim.world.set_tracking(true);
    // The script effects the host's scripts asked for go to every guest (§7, phase 4).
    if let Some(g) = game {
        let asked = std::mem::take(g.online_effects.get_or_insert_with(Vec::new));
        let mut effects: Vec<Effect> = asked
            .into_iter()
            .map(|e| match e {
                fnv_game::sound::OnlineEffect::Sound { sound, at } => Effect::Sound { sound: sound.0, at_ref: at.0, pos: [0.0; 3] },
                fnv_game::sound::OnlineEffect::Music(m) => Effect::Music { music: m.0 },
                fnv_game::sound::OnlineEffect::Anim { on, group, flag } => Effect::Anim { on: on.0, group, flag: flag.clamp(0, 2) as u8, settled: false },
                fnv_game::sound::OnlineEffect::AnimReset(on) => Effect::AnimReset { on: on.0 },
            })
            .collect();
        // The lobby's rules (item 122): when they change, and again for a stream started anew.
        if h.rules_sent != Some((online_state.friendly_fire, online_state.unlocked)) {
            h.rules_sent = Some((online_state.friendly_fire, online_state.unlocked));
            info!("replication: the rules go to the guests: friendly fire {}, locks open for anyone: {}", if online_state.friendly_fire { "on" } else { "off" }, super::unlocked_name(online_state.unlocked));
            effects.push(Effect::Rules { friendly_fire: online_state.friendly_fire, unlocked: online_state.unlocked });
        }
        // The body parts gone on the host (item 176).
        effects.append(&mut r.dismembered);
        // The grass patches the host's fires lit.
        effects.append(&mut r.grass_lit);
        if !effects.is_empty() {
            h.effects_sent += effects.len() as u64;
            for item in repl::pack_effects(&effects, ITEM) {
                link.send_reliable(None, item);
            }
        }
        // A guest whose stream started again: what the host's scripts last asked each
        // reference to play, shown on its copy as a draw shows it.
        let asked: Vec<Effect> = if h.anims_for.is_empty() {
            Vec::new()
        } else {
            g.anims.asked_all().iter().map(|(on, (group, _))| Effect::Anim { on: on.0, group: *group, flag: 0, settled: true }).collect()
        };
        for id in std::mem::take(&mut h.anims_for) {
            if asked.is_empty() {
                info!("replication: player {} is told the 0 animation groups the host's scripts last asked (none asked yet)", id.slot() + 1);
            } else {
                info!("replication: player {} is told the {} animation groups the host's scripts last asked", id.slot() + 1, asked.len());
                h.effects_sent += asked.len() as u64;
                for item in repl::pack_effects(&asked, ITEM) {
                    link.send_to(id, item);
                }
            }
        }
    }
    if now - h.last_tick < TICK {
        return;
    }
    h.last_tick = now;
    h.dirty.extend(sim.world.take_touched());
    // Answered only once the host holds the player in the place it asked about, that place
    // is loaded and its NPCs are drawn (an answer before was about the place it left).
    let mut answer: Vec<SyncAsk> = Vec::new();
    let inside_ready = &h.inside_ready;
    h.sync_asked.retain_mut(|a| {
        let there = guests.iter().any(|g| g.0 == a.id && g.1 == a.place && (g.2[0] - a.feet[0]).hypot(g.2[1] - a.feet[1]) <= SYNC_NEAR);
        let loaded = match a.place {
            Place::Interior(c) => inside_ready.contains(&c),
            Place::Exterior(_) => true,
        };
        if !(there && loaded) {
            a.there = None;
        }
        let ready = there && loaded && now - *a.there.get_or_insert(now) >= SYNC_SETTLE;
        if ready {
            answer.push(*a);
            return false;
        }
        if now - a.told >= SYNC_SLOW {
            a.told = now;
            warn!("replication: player {} waits {:.0} s to be synced ({}): {}", a.id.slot() + 1, now - a.at, a.serial, if there { "its place is not loaded here" } else { "the server does not hold it there" });
        }
        now - a.at < SYNC_FORGET
    });
    for a in &answer {
        h.shadows.remove(&a.id);
        h.sent_at.remove(&a.id);
        h.poses.remove(&a.id);
        if !h.grass_for.contains(&a.id) {
            h.grass_for.push(a.id);
        }
        h.last_sweep = f32::MIN;
    }
    let sweep = now - h.last_sweep >= SWEEP;
    if sweep {
        h.last_sweep = now;
    }
    // Who of the drawn actors is dead in the game, read once for every player's part
    // (the game itself is not shared between the threads below).
    let dead: HashSet<u32> = {
        let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
        h.host_npcs.iter().map(|n| n.reference).filter(|&r| game.is_some_and(|g| g.is_dead(FormId(r)))).collect()
    };
    let rolls = aw.and_then(|w| w.rolls.lock().ok().map(|m| m.clone())).unwrap_or_default();
    // A sweep's references: all the world changed, the same for every player.
    let changed: Vec<FormId> = if sweep { sim.world.changed().map(|(k, _)| k).filter(|&k| k != FormId::PLAYER_REF).collect() } else { Vec::new() };
    // Each player's own part of the stream taken out for the tick, worked on at once on
    // the compute pool (each part reads the world and writes only its own), then sent
    // and put back in the players' order (online-server.md §26.98).
    let mut work: Vec<GuestTick> = guests
        .iter()
        .map(|&(id, place, feet, yaw)| GuestTick {
            id,
            place,
            feet,
            yaw,
            shadow: h.shadows.remove(&id).unwrap_or_default(),
            forced: h.forced.remove(&id).unwrap_or_default(),
            sent_at: h.sent_at.remove(&id),
            poses: h.poses.remove(&id).unwrap_or_default(),
            seen: 0,
            items: Vec::new(),
            changed: 0,
            near: Vec::new(),
            out: Vec::new(),
        })
        .collect();
    {
        let _span = info_span!("replicate::players").entered();
        let (world, dirty, host_npcs, host_rest, left) = (&sim.world, &h.dirty, &h.host_npcs, &r.host_rest, &h.left);
        let (answer, dead, rolls, changed) = (&answer, &dead, &rolls, &changed);
        let tick = |g: &mut GuestTick| {
            let (id, place, feet, yaw) = (g.id, g.place, g.feet, g.yaw);
            let shadow = &mut g.shadow;
            let forced = &g.forced;
            let mut changes = Vec::new();
            let asked = answer.iter().find(|a| a.id == id);
            // An interior asked about goes whole: what this world changed and put back too (a
            // guest may hold it as it was at an earlier visit).
            let whole = asked.is_some_and(|a| matches!(a.place, Place::Interior(_)));
            let mut consider = |rf: FormId, changes: &mut Vec<Change>, force: bool| {
                let Some(values) = world_values(world, rf) else { return };
                // Made and taken away before this guest was ever sent it (§26.50): nothing to
                // make there. Not a shared item: a guest's own drop has its number.
                if gone_unseen(rf, shadow.of(rf.0).next().is_some(), &values) {
                    return;
                }
                for v in values {
                    let new = shadow.of(rf.0).all(|s| s.comp() != v.comp());
                    if !force && !whole && new && is_authored(world, rf, &v) {
                        continue;
                    }
                    if shadow.take(rf.0, &v) || force {
                        changes.push(Change { reference: rf.0, value: v });
                    }
                }
            };
            if sweep {
                for &rf in changed {
                    if in_area(world, rf, place, feet) {
                        g.seen += 1;
                        consider(rf, &mut changes, forced.contains(&rf.0));
                    }
                }
            } else {
                for &rf in dirty.iter().filter(|&&k| k != FormId::PLAYER_REF) {
                    if in_area(world, rf, place, feet) {
                        consider(rf, &mut changes, forced.contains(&rf.0));
                    }
                }
            }
            for &f in forced.iter().filter(|&&f| !dirty.contains(&FormId(f))) {
                if !sweep || !in_area(world, FormId(f), place, feet) {
                    consider(FormId(f), &mut changes, true);
                }
            }
            // The actors the host draws near this guest (P4): Life and Anim each tick, Look on
            // a sweep.
            for n in host_npcs.iter().filter(|n| npc_for(n, place, feet, left, now)) {
                let rf = FormId(n.reference);
                let mut vals = vec![Value::Life { dead: n.has(npc_flag::DEAD) || dead.contains(&n.reference) }, Value::Anim { furniture: n.furniture, weapon: n.weapon, hostile: n.hostile, space: n.space }];
                if sweep || shadow.of(n.reference).all(|s| s.comp() != comp::LOOK) {
                    let worn = world.equipment(rf).unwrap_or_default().into_iter().map(|w| w.0).collect();
                    let level = aw.map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(n.reference));
                    vals.push(Value::Look { base: n.base, level: level.level, all_levels: level.all_levels, rolls: rolls.get(&n.reference).copied().unwrap_or(0).min(127) as u8, worn });
                }
                // Its body as it lies at rest here ([`corpses_out`]).
                if let Some(p) = host_rest.get(&n.reference) {
                    vals.push(p.clone());
                }
                for v in vals {
                    if shadow.take(n.reference, &v) {
                        changes.push(Change { reference: n.reference, value: v });
                    }
                }
            }
            if !changes.is_empty() {
                let sent_at = g.sent_at.get_or_insert_with(HashMap::new);
                sent_at.retain(|_, t| now - *t < SETTLE);
                for c in &changes {
                    sent_at.insert(c.reference, now);
                }
                g.items = repl::pack_changes(&changes, ITEM);
            }
            g.changed = changes.len();
            // The syncing screen's answer names the NPCs near.
            if asked.is_some() {
                g.near = host_npcs.iter().filter(|n| n.space != 0 && npc_near(n, place, feet)).map(|n| n.reference).collect();
            }
            // The compact actor stream.
            let sent = &mut g.poses;
            let eye = [feet[0], feet[1], feet[2] + 120.0];
            for n in host_npcs.iter().filter(|n| npc_for(n, place, feet, left, now)) {
                let pose = ActorPose { reference: n.reference, feet: n.feet, heading: n.heading, pitch: n.pitch, flags: n.flags, attacks: n.attacks, health: n.health }.quantised();
                let d = (n.feet[0] - feet[0]).hypot(n.feet[1] - feet[1]);
                let hz = repl::pose_hz(d, repl::in_view(eye, yaw, n.feet));
                let go = match sent.get(&n.reference) {
                    None => true,
                    Some((at, last)) => {
                        let age = now - at;
                        (age + 1e-3 >= 1.0 / hz && *last != pose) || age >= KEEP_ALIVE
                    }
                };
                if go {
                    sent.insert(n.reference, (now, pose));
                    g.out.push(pose);
                }
            }
            sent.retain(|_, (at, _)| now - *at < 10.0);
        };
        static SERIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if work.len() < PARALLEL_PLAYERS || *SERIAL.get_or_init(|| nvf_play::online_aid("NVF_SERVER_REPLICATE_SERIAL").is_some()) {
            work.iter_mut().for_each(tick);
        } else {
            work.par_chunk_map_mut(ComputeTaskPool::get(), PLAYER_CHUNK, |_, chunk| chunk.iter_mut().for_each(&tick));
        }
    }
    let _span = info_span!("replicate::send").entered();
    for g in work {
        let id = g.id;
        if sweep {
            h.interest.insert(id, g.seen);
        }
        let asked = answer.iter().find(|a| a.id == id);
        // A snapshot (online-server.md §26.50): its start, its changes, then its end with
        // their count, in that order on the one stream.
        if let Some(a) = asked {
            for item in repl::pack_effects(&[Effect::SyncStart { serial: a.serial }], ITEM) {
                link.send_to(id, item);
            }
        }
        if g.changed > 0 {
            *h.changes_sent.entry(id).or_default() += g.changed as u64;
            for item in g.items {
                link.send_to(id, item);
            }
        }
        // The syncing screen's answer, after the sweep's changes on the same stream.
        if let Some(a) = asked {
            info!("replication: player {} is synced ({}) after {:.2} s: {} changes of its area and {} NPCs sent before the answer", id.slot() + 1, a.serial, now - a.at, g.changed, g.near.len());
            let mut effects: Vec<Effect> = g.near.chunks(200).map(|c| Effect::Here { serial: a.serial, npcs: c.to_vec() }).collect();
            effects.push(Effect::Sync { serial: a.serial, done: true, place: a.place, feet: a.feet, count: g.changed as u32 });
            for item in repl::pack_effects(&effects, ITEM) {
                link.send_to(id, item);
            }
        }
        if !g.out.is_empty() {
            link.send_actors(id.slot(), &g.out);
        }
        h.shadows.insert(id, g.shadow);
        if let Some(at) = g.sent_at {
            h.sent_at.insert(id, at);
        }
        h.poses.insert(id, g.poses);
    }
    h.dirty.clear();
}

/// At least this many players' parts of a replication tick are worked on at once on the
/// compute pool, in chunks of [`PLAYER_CHUNK`] [engineering choice: fewer are done sooner
/// than the tasks are handed out]. Test aid `NVF_SERVER_REPLICATE_SERIAL` does them in
/// turn, to compare.
const PARALLEL_PLAYERS: usize = 8;
const PLAYER_CHUNK: usize = 4;

/// One player's part of a replication tick ([`host_side`]): its own state of the stream,
/// taken out for the tick, and what the tick found to send it.
struct GuestTick {
    id: SessionId,
    place: Place,
    feet: [f32; 3],
    yaw: f32,
    shadow: Shadow,
    forced: BTreeSet<u32>,
    /// `None`: none kept yet (kept from its first change on).
    sent_at: Option<HashMap<u32, f32>>,
    poses: HashMap<u32, (f32, ActorPose)>,
    /// Found: what its area held, at a sweep.
    seen: usize,
    /// Found: its changes, packed, and how many they are.
    items: Vec<Vec<u8>>,
    changed: usize,
    /// Found, for a player whose ask is answered this tick: the NPCs near it.
    near: Vec<u32>,
    /// Found: the poses to send it.
    out: Vec<ActorPose>,
}

/// The changes of one item to apply now, in order: a world component (enabled, place,
/// open, lock) of a reference not made here yet (`unmade`) waits in `early` for its making
/// (an `Exists` or `Item`), which brings what waited right after it (online-server.md
/// §26.50: a reference is made before its components). At most [`EARLY_MAX`] wait for one
/// reference, none longer than [`EARLY_KEEP`].
fn hold_early(early: &mut HashMap<u32, (f32, Vec<Change>)>, mut changes: Vec<Change>, unmade: impl Fn(u32) -> bool, now: f32) -> Vec<Change> {
    // Made earlier in this item: not in the world yet (applied after), not held.
    let mut made = HashSet::new();
    let mut i = 0;
    while i < changes.len() {
        let c = &changes[i];
        if matches!(c.value, Value::Exists { .. } | Value::Item { .. }) {
            made.insert(c.reference);
            if let Some((_, waited)) = early.remove(&c.reference) {
                let at = i + 1;
                changes.splice(at..at, waited);
            }
        } else if matches!(c.value.comp(), comp::ENABLED | comp::PLACE | comp::OPEN | comp::LOCK) && !made.contains(&c.reference) && unmade(c.reference) {
            let e = early.entry(c.reference).or_insert_with(|| (now, Vec::new()));
            let c = changes.remove(i);
            if e.1.len() < EARLY_MAX {
                e.1.push(c);
            }
            continue;
        }
        i += 1;
    }
    early.retain(|_, (since, _)| now - *since < EARLY_KEEP);
    changes
}

/// Whether `rf`, with these `values`, was made and taken away before a guest was ever
/// sent it (`seen`: its shadow holds any of it): a dynamic reference deleted, not a shared
/// item (online-server.md §26.50). Nothing of it goes; a reference the guest had goes on.
fn gone_unseen(rf: FormId, seen: bool, values: &[Value]) -> bool {
    rf.is_dynamic() && !seen && values.iter().any(|v| matches!(v, Value::Enabled { deleted: true, .. })) && !values.iter().any(|v| matches!(v, Value::Item { .. }))
}

/// Whether the snapshot under way (`Effect::SyncStart`'s serial, the changes heard since)
/// is the answer `serial`'s whole: started on this stream and its `count` all heard
/// (online-server.md §26.50).
fn snapshot_whole(under_way: Option<(u32, u32)>, serial: u32, count: u32) -> bool {
    under_way == Some((serial, count))
}

/// A round's snapshot lag (ms) for the perf line: the (here - host) clock difference over
/// the lowest seen (`floor`), which it lowers. A host started again resets `floor`
/// (`Event::RelReset`).
fn snapshot_lag(floor: &mut Option<i64>, here_ms: u32, host_ms: u32) -> f32 {
    let off = i64::from(here_ms) - i64::from(host_ms);
    let low = floor.map_or(off, |f| f.min(off));
    *floor = Some(low);
    (off - low) as f32
}

#[allow(clippy::too_many_arguments)]
fn guest_side(commands: &mut Commands, online_state: &mut OnlineState, talk: Talk<'_>, pres: &mut crate::online::ClientPresentation, crepl: &mut crate::online::ClientReplication, sim: &mut nvf_play::sim::SimState, mut script: Option<&mut nvf_play::script::ScriptState>, mut residents: Option<&mut Residents>, (loc, player, phys): (Option<&Location>, Option<&Player>, Option<&nvf_play::phys::PhysState>), now: f32) -> Vec<u32> {
    // Which locks open for anyone, as the rules say (kept over a world loaded anew).
    sim.world.set_unlocked(online_state.unlocked & repl::UNLOCK_DOORS != 0, online_state.unlocked & repl::UNLOCK_CONTAINERS != 0);
    // The houses' doors the server lets this player through (§26.104); none without a server.
    if !online_state.server_heard() && !online_state.house_doors.is_empty() {
        online_state.house_doors.clear();
    }
    if online_state.house_doors.len() != sim.world.granted_doors().count() || online_state.house_doors.iter().any(|d| !sim.world.door_granted(FormId(*d))) {
        sim.world.set_granted_doors(online_state.house_doors.iter().map(|d| FormId(*d)));
    }
    // The references whose place changed here (their collision follows).
    let mut moved = Vec::new();
    let Some(link) = online_state.link.as_ref() else { return moved };
    let r = &mut online_state.repl;
    for (_, e) in std::mem::take(&mut r.inbox) {
        match e {
            Event::RelReset { .. } => {
                r.generation = r.generation.wrapping_add(1);
                // A snapshot under way on the old stream will not end: its ask goes again.
                if let Some((serial, _)) = r.snapshot.take() {
                    r.sync_failed = Some(serial);
                }
                r.early.clear();
                info!("replication: the host's stream starts again (generation {})", r.generation);
                // A host started again counts its clock from zero: the lag is measured over
                // the new run's lowest (the ship19 run read 124204 ms after a load's
                // handoff, 2-6 ms before). Only the perf line reads it.
                r.lag_floor = None;
                r.lag.clear();
            }
            Event::Reliable { item, .. } => {
                if let Some(changes) = repl::unpack_changes(&item) {
                    if let Some((_, n)) = r.snapshot.as_mut() {
                        *n += changes.len() as u32;
                    }
                    let unmade = |reference: u32| FormId(reference).is_dynamic() && sim.world.peek(FormId(reference)).is_none() && sim.world.placed.get(FormId(reference)).is_none();
                    for c in hold_early(&mut r.early, changes, unmade, now) {
                        // What this game's physics carries is its own until it is put
                        // down (the host follows it, `send_carry`).
                        if r.carrying.is_some_and(|(id, _)| id == c.reference) && c.value.comp() == comp::PLACE {
                            continue;
                        }
                        r.applied += 1;
                        // The host's disable of an actor it was drawing: its NPC samples
                        // from before must not show it here again (`place_like_host`), and
                        // this game stops following it (item 186: the Strip's fluff NPCs
                        // and Vulpes at Nipton came back "enabled as in the host's world"
                        // for 5-9 s, Benny at the Tops elevator for good).
                        if let Value::Enabled { enabled, deleted } = c.value {
                            r.enabled_heard.insert(c.reference, now);
                            if enabled && !deleted {
                                crepl.host_disabled.remove(&c.reference);
                            } else if crepl.host_disabled.insert(c.reference) && crepl.npcs.remove(&c.reference).is_some() {
                                info!("replication: the host disabled {:#010X}: not followed here any more", c.reference);
                            }
                        }
                        if let Value::Pose { bones } = &c.value {
                            r.poses_in.push((c.reference, bones.clone()));
                        }
                        // Dead on the host before, alive now: it came back (§26.28).
                        if matches!(c.value, Value::Life { dead: false }) && r.slow.get(&c.reference).is_some_and(|s| s.dead) {
                            r.revived.push(c.reference);
                        }
                        if apply(sim, &mut r.slow, &c, residents.as_deref_mut(), commands) {
                            // A thing made while its cell is loaded here (built in a
                            // house) gets its collision now, not at the next visit: it
                            // was walked and aimed through until then (batch 12).
                            let follows = match &c.value {
                                Value::Enabled { .. } => !sim.is_actor(c.reference),
                                Value::Exists { base, .. } => !fnv_game::ai::is_actor_base(sim.world.forms, FormId(*base)),
                                _ => false,
                            };
                            if follows {
                                r.refreshed.push(c.reference);
                            }
                            r.corrections += 1;
                            *r.corrected.entry((c.reference, c.value.comp())).or_default() += 1;
                            if matches!(c.value.comp(), comp::PLACE | comp::ITEM) && !moved.contains(&c.reference) {
                                moved.push(c.reference);
                            }
                        }
                        // The host's verdict on whether it is hostile to the players,
                        // for this game's compass.
                        if let (Value::Anim { hostile, .. }, Some(g)) = (&c.value, script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game)) {
                            let rf = FormId(c.reference);
                            if *hostile {
                                g.online_hostile.insert(rf);
                            } else {
                                g.online_hostile.remove(&rf);
                            }
                        }
                        match c.value {
                            // Not one this player has already taken (a digest sends it again).
                            Value::Item { base, count, .. } if !sim.world.peek(FormId(c.reference)).is_some_and(|s| s.deleted()) => {
                                r.shared.insert(c.reference, (base, count));
                            }
                            Value::Enabled { deleted: true, .. } if r.shared.contains_key(&c.reference) => {
                                r.host_took.insert(c.reference);
                            }
                            _ => {}
                        }
                    }
                } else if let Some(c) = repl::unpack_carry(&item) {
                    // The host carries this object: this game's copy goes where the
                    // host has it (not one this game holds itself).
                    if r.carrying.is_some_and(|(id, _)| id == c.reference) {
                        continue;
                    }
                    let rf = FormId(c.reference);
                    let Ok(s) = sim.world.get(rf) else { continue };
                    s.pos = c.pos;
                    s.rot = c.rot;
                    r.carries_heard += 1;
                    if !moved.contains(&c.reference) {
                        moved.push(c.reference);
                    }
                    if c.done {
                        info!("replication: the host put {} {rf} down at {:?}", sim.ref_name(None, rf.0).unwrap_or("?"), c.pos);
                    }
                } else if let Some(l) = repl::unpack_loose(&item) {
                    guest_loose(link, r, sim, l, &mut moved);
                } else if let Some(m) = repl::unpack_stash(&item) {
                    r.stash_in.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_trade(&item) {
                    r.trade_in.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_chat(&item) {
                    talk.0.inbox.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_gm(&item) {
                    talk.1.inbox.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_term(&item) {
                    r.term_in.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_window(&item) {
                    r.window_in.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_party(&item) {
                    r.party_in.push((SessionId::SERVER, m));
                } else if let Some(repl::House::Doors { doors }) = repl::unpack_house(&item) {
                    info!("replication: the server lets this player through {} houses' doors", doors.len());
                    online_state.house_doors = doors;
                } else if let Some(m @ (repl::House::Card(_) | repl::House::Catalog { .. } | repl::House::Mine { .. })) = repl::unpack_house(&item) {
                    r.house_in.push((SessionId::SERVER, m));
                } else if let Some(m @ repl::Faction::Tag { .. }) = repl::unpack_faction(&item) {
                    r.faction_in.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_life(&item) {
                    r.life_in.push((SessionId::SERVER, m));
                } else if let Some(m) = repl::unpack_account(&item) {
                    r.account_in.push((SessionId::SERVER, m));
                } else if let Some(n) = repl::unpack_notice(&item) {
                    talk.2.notices.push(n);
                } else if let Some(effects) = repl::unpack_effects(&item) {
                    // Played as this game's own scripts' would be (the sound at the
                    // reference, which this game has too).
                    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                        for e in effects {
                            let g = &mut rt.game;
                            r.effects_played += 1;
                            match e {
                                Effect::Sound { sound, at_ref, .. } => g.sound_requests.push(fnv_game::sound::SoundRequest { sound: FormId(sound), at: Some(FormId(at_ref)), system: false, id: 0, point: None }),
                                Effect::Music { music } => g.music_requests.push(FormId(music)),
                                Effect::Anim { on, group, flag, settled } => {
                                    let name = g.anim_group_name(group);
                                    if settled {
                                        if let Some(name) = name {
                                            g.anims.show_asked(FormId(on), group, name);
                                        }
                                    } else {
                                        g.ask_anim(fnv_game::anims::AnimRequest { on: FormId(on), group, name, start: fnv_game::anims::Start::from_flag(i32::from(flag)) });
                                    }
                                }
                                Effect::AnimReset { on } => g.anims.reset(FormId(on)),
                                // With this game's world lent to the game: the player's
                                // inventory is there (`nvf_play::script::with_world`); on
                                // the game alone it found nothing to hand over (laptop
                                // 1110b Fort run: 'hands over its own 0', rifle kept).
                                Effect::Dismember { .. } => r.dismembered.push(e),
                                Effect::GrassFire { .. } => r.grass_lit.push(e),
                                // Guest to host only.
                                Effect::GrassLanded { .. } => {}
                                Effect::Here { serial, npcs } => {
                                    if r.here_in.0 != serial {
                                        r.here_in = (serial, HashSet::new());
                                    }
                                    r.here_in.1.extend(npcs);
                                }
                                Effect::SyncStart { serial } => {
                                    r.snapshot = Some((serial, 0));
                                }
                                Effect::Sync { serial, done, count, .. } => {
                                    if done {
                                        match r.snapshot.take() {
                                            got if snapshot_whole(got, serial, count) => {
                                                info!("replication: the host's answer {serial}: this game holds the host's world here (a snapshot of {count} changes, whole)");
                                                r.sync_done = Some(serial);
                                            }
                                            got => {
                                                warn!("replication: the host's answer {serial}: its snapshot is not whole here ({count} changes sent, {} heard since its start): asked again", got.filter(|g| g.0 == serial).map_or_else(|| "no start".to_string(), |g| g.1.to_string()));
                                                r.sync_failed = Some(serial);
                                            }
                                        }
                                    }
                                }
                                // The server's word for this player (`standing`).
                                Effect::Standing { hardcore, god } => pres.standing = Some((hardcore, god)),
                                // How far the other players' name tags are seen (`standing`, §26.38).
                                Effect::TagRange { units } => pres.tag_range = Some(units),
                                // An aid item's AP from a quick slot, the healing items' wait (`standing`, §26.141).
                                Effect::QuickUse { ap, cooldown_ms } => pres.quick_use = Some((ap, cooldown_ms)),
                                // The server's voice chat (`voice`, §26.145).
                                Effect::Voice { on, range } => pres.voice = Some((on, range)),
                                // An admin's flying and invisibility (`standing`, §26.152).
                                Effect::Admin { fly, hidden } => pres.admin = Some((fly, hidden)),
                                Effect::Rules { friendly_fire, unlocked } => {
                                    if (online_state.friendly_fire, online_state.unlocked) != (friendly_fire, unlocked) {
                                        info!("replication: the host's rules: friendly fire {}, locks open for anyone: {}", if friendly_fire { "on" } else { "off" }, super::unlocked_name(unlocked));
                                    }
                                    online_state.friendly_fire = friendly_fire;
                                    online_state.unlocked = unlocked;
                                }
                            }
                        }
                    }
                }
            }
            Event::Actors { ms, here_ms, poses } => {
                r.lag.push(snapshot_lag(&mut r.lag_floor, here_ms, ms));
                r.poses_heard += poses.len() as u64;
                for p in poses {
                    r.npc_health.insert(p.reference, p.health);
                    let s = r.slow.get(&p.reference).cloned().unwrap_or_default();
                    let flags = p.flags | if s.dead { npc_flag::DEAD } else { 0 };
                    let n = NpcState {
                        reference: p.reference,
                        feet: p.feet,
                        heading: p.heading,
                        pitch: p.pitch,
                        flags,
                        weapon: s.weapon,
                        attacks: p.attacks,
                        furniture: s.furniture,
                        base: s.base,
                        level: s.level,
                        all_levels: s.all_levels,
                        rolls: s.rolls,
                        hostile: s.hostile,
                        space: s.space,
                        health: p.health,
                    };
                    if super::traced(p.reference) {
                        info!("online trace: {:08X} pose heard at {now:.3}: ({:.0}, {:.0}, {:.0})", p.reference, n.feet[0], n.feet[1], n.feet[2]);
                    }
                    let t = crepl.npcs.entry(p.reference).or_default();
                    t.samples.push_back((now, n));
                    while t.samples.len() > 8 {
                        t.samples.pop_front();
                    }
                }
            }
            _ => {}
        }
    }
    guest_drops(link, r, sim, phys, now);
    // The digest of what this game holds near its player.
    if now - r.last_digest >= DIGEST_EVERY {
        r.last_digest = now;
        let (Some(loc), Some(player)) = (loc, player) else { return moved };
        let place = place_of(loc);
        let feet = player.feet;
        // Not this game's own created references, nor its actors hidden as not in the
        // host's world here (`not_in_hosts_world`).
        let hidden = &crepl.hidden;
        let refs: Vec<FormId> = sim.world.changed().map(|(k, _)| k).filter(|&k| k != FormId::PLAYER_REF && k.0 < GUEST_CREATED && !hidden.contains(&k)).collect();
        let mut d = Digest { refs: Vec::new() };
        for rf in refs {
            if in_area(&sim.world, rf, place, feet) {
                if let Some(v) = world_values(&sim.world, rf) {
                    d.refs.push((rf.0, repl::digest_of(&v)));
                }
            }
        }
        for item in repl::pack_digest(&d, ITEM) {
            link.send_reliable(None, item);
        }
    }
    moved
}

/// Apply one of the host's changes here; whether it changed anything.
fn apply(sim: &mut nvf_play::sim::SimState, slow: &mut HashMap<u32, Slow>, c: &Change, residents: Option<&mut Residents>, commands: &mut Commands) -> bool {
    let rf = FormId(c.reference);
    let w = &mut sim.world;
    match &c.value {
        Value::Life { dead } => {
            let s = slow.entry(c.reference).or_default();
            let changed = s.dead != *dead;
            s.dead = *dead;
            changed
        }
        Value::Anim { furniture, weapon, hostile, space } => {
            let s = slow.entry(c.reference).or_default();
            let changed = (s.furniture, s.weapon, s.space) != (*furniture, *weapon, *space);
            (s.furniture, s.weapon, s.space) = (*furniture, *weapon, *space);
            // The compass's hostile mark (`Game::online_hostile`, set by `guest_side`).
            s.hostile = *hostile;
            changed
        }
        // Laid down by [`corpses_in`].
        Value::Pose { .. } => false,
        Value::Look { base, level, all_levels, rolls, worn } => {
            let s = slow.entry(c.reference).or_default();
            (s.base, s.level, s.all_levels, s.rolls) = (*base, *level, *all_levels, *rolls);
            let items: Vec<FormId> = worn.iter().map(|&i| FormId(i)).collect();
            let dressed = w.wear_as(rf, &items).unwrap_or(false);
            if dressed {
                info!("replication: {rf} dressed as in the host's game ({} items)", items.len());
                if let Some(res) = residents {
                    res.redraw(commands, c.reference);
                }
            }
            dressed
        }
        world => apply_world(w, rf, world),
    }
}

/// The one way a guest writes an object's state in its world (online-server.md §26.50):
/// the change log's values, and the specialized messages that carry the same state
/// (a door's open flag, an unlock, the presence lists' enabled and open flags) through
/// it. Whether it changed anything here.
pub(in crate::online) fn apply_world(w: &mut fnv_sim::World, rf: FormId, value: &Value) -> bool {
    match value {
        Value::Enabled { enabled, deleted } => {
            let item = w.peek(rf).map(|s| s.base).or_else(|| w.placed.get(rf).map(|p| p.base)).and_then(|b| w.forms.item(b)).is_some();
            let shared = w.peek(rf).is_some_and(|s| s.player_drop);
            let Ok(st) = w.get(rf) else { return false };
            let was = (st.enabled(), st.deleted());
            let _ = w.set_enabled(rf, *enabled);
            // A loose item this player took stays taken here (per-player loot); a player's
            // dropped item is the host's world's, and online every item is.
            if !item || shared || online_loot() {
                let _ = w.set_deleted(rf, *deleted);
            }
            w.peek(rf).is_some_and(|s| (s.enabled(), s.deleted()) != was)
        }
        Value::Place { cell, pos, rot, scale } => {
            let Ok(st) = w.get(rf) else { return false };
            let new_cell = (*cell != 0).then_some(FormId(*cell));
            let new_scale = (*scale != 0.0).then_some(*scale);
            let changed = st.cell != new_cell || st.pos != *pos || st.rot != *rot || st.scale != new_scale;
            st.cell = new_cell;
            st.pos = *pos;
            st.rot = *rot;
            st.scale = new_scale;
            changed
        }
        Value::Open(o) => {
            let Ok(st) = w.get(rf) else { return false };
            let changed = st.open != *o;
            st.open = *o;
            changed
        }
        Value::Lock { has, locked, level } => {
            let was = w.lock_of(rf).map(|l| (l.locked, l.level));
            let _ = match (has, locked) {
                (true, true) => w.lock(rf, Some(*level)),
                _ => w.unlock(rf),
            };
            w.lock_of(rf).map(|l| (l.locked, l.level)) != was
        }
        Value::Exists { base, cell, pos, rot } => {
            if w.peek(rf).is_some() {
                return false;
            }
            match w.place_as(rf, FormId(*base), (*cell != 0).then_some(FormId(*cell)), *pos, *rot) {
                Ok(_) => {
                    info!("replication: the host's {} {rf} made here", w.forms.get(FormId(*base)).and_then(|b| b.edid.clone()).unwrap_or_default());
                    true
                }
                Err(e) => {
                    warn!("replication: the host's {rf} cannot be made here: {e:?}");
                    false
                }
            }
        }
        Value::Item { base, count, cell, pos, rot, mods, condition } => {
            // Its unit's mods and condition (§26.41): drawn modded, taken so.
            let unit = |e: &fnv_sim::inventory::Extra| fnv_sim::inventory::Extra { mods: *mods, condition: *condition, ..*e };
            if let Some((had, was)) = w.peek(rf).map(|s| (s.count, s.extra)) {
                let Ok(st) = w.get(rf) else { return false };
                st.count = *count;
                st.extra = unit(&was);
                st.player_drop = true;
                return had != *count || st.extra != was;
            }
            match w.place_as(rf, FormId(*base), (*cell != 0).then_some(FormId(*cell)), *pos, *rot) {
                Ok(_) => {
                    if let Ok(st) = w.get(rf) {
                        st.count = *count;
                        st.extra = unit(&st.extra);
                        st.player_drop = true;
                    }
                    info!("replication: a player's dropped {} x{count} {rf} lies here too", w.forms.get(FormId(*base)).and_then(|b| b.edid.clone()).unwrap_or_default());
                    true
                }
                Err(e) => {
                    warn!("replication: a player's dropped {rf} cannot be made here: {e:?}");
                    false
                }
            }
        }
        // An actor's slow state: not the world's ([`apply`]).
        Value::Life { .. } | Value::Anim { .. } | Value::Pose { .. } | Value::Look { .. } => false,
    }
}

/// The next number of this game's commands that change items on the server (a container's
/// take or put, a drop, a pickup; §26.46): the server answers a copy heard again as it did
/// the first and makes it once. One count for the whole run, so a session back by its
/// token never gives an old number again.
pub(super) fn command_serial() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// How long a guest's dropped item lies still (within [`DROP_STILL`] units) before it goes
/// to the host as at rest: its body need not sleep (a dropped pistol lay still for 10 s
/// without sleeping in the first two-window run, 2026-11-09).
const DROP_REST: f32 = 0.5;
const DROP_STILL: f32 = 1.0;

/// The server: its players' dropped items and pickups (queue item 135, module notes),
/// each checked first (`online::server::checks`, §26.20): a drop only of what the
/// player's stand-in holds and near it, a pickup only within its reach.
#[allow(clippy::too_many_arguments)]
fn host_loose(online_state: &mut OnlineState, vet: &mut crate::online::ServerChecks, srepl: &mut crate::online::ServerReplication, chars: &mut crate::online::ServerCharacters, sessions: &super::Sessions, persist: &mut super::PersistenceQueue, sim: &mut nvf_play::sim::SimState, now: f32) {
    use super::server::checks::{self, Spot};
    let Some(link) = online_state.link.as_ref() else { return };
    let heard = std::mem::take(&mut srepl.stream.loose_in);
    let r = &mut online_state.repl;
    let h = &mut srepl.stream;
    for (id, l) in heard {
        let actor = online_state.peers.stand_in(id);
        let who = online_state.peers.of(id).map_or_else(|| format!("player {}", id.slot() + 1), |p| p.name.clone());
        let at: Option<Spot> = actor.and_then(|a| checks::spot_of(&sim.world, a));
        match l {
            Loose::Dropped { serial, local, base, count, cell, pos, rot, mods, condition } => {
                // The command's own number (§26.46): heard again, answered as the first
                // (its reference's number, or its refusal) and not made again.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "drop", serial });
                if let Some(again) = persist.ops.replay(key) {
                    if let Some(r) = again {
                        link.send_to(id, r);
                    }
                    continue;
                }
                let cell = (cell != 0).then_some(FormId(cell));
                let held = super::characters::held_by(&chars.characters, actor, &sim.world, id, base);
                let judged = checks::drop_count(held, count).and_then(|n| {
                    if !pos.iter().chain(rot.iter()).all(|x| x.is_finite()) {
                        return Err("not a place".into());
                    }
                    checks::within(at, Some((checks::space(&sim.world, cell), pos)), checks::DROP_REACH).map(|_| n)
                });
                let n = match judged {
                    Ok(n) => n,
                    Err(why) => {
                        let what = format!("{} x{count} ({base:#010X}): {why}", sim.name(FormId(base)).unwrap_or("?"));
                        if let Some(s) = sessions.if_live(id) {
                            vet.checks.refuse(chars.characters.store(), &who, s, "drop", &what, now);
                        }
                        // Its game takes its own copy away, and is told what it holds.
                        answer(link, &mut persist.ops, id, key, &why, Loose::Refused { reference: local, base, count: 0 });
                        chars.characters.recount(id, base);
                        continue;
                    }
                };
                match sim.world.place(FormId(base), cell, pos, rot, n) {
                    Ok(made) => {
                        // Off the player's character, one operation (`server::ops`): checked
                        // against what it holds now, the units those the player's game says
                        // it dropped when it has them (§26.41), kept in the database at once.
                        // Refused: the reference made for it goes again.
                        let mut plan = fnv_game::online::ops::Plan::new();
                        plan.take(Holder::Player(id), base, i64::from(n));
                        // The reference's row goes with it (§26.45): the drop is kept whole or
                        // not at all, whenever the world's next snapshot comes.
                        let row = nvf_store::LooseRow { reference: made.0, lies: true, form: base, count: n, condition: None, mods: 0, cell: cell.map_or(0, |c| c.0), pos, rot };
                        let cmd = Command::new("drop", &who, format!("{n} of {base:#010X} as {made}"), plan).how(Holder::Player(id), base, How::Like { mods, condition }).loose(KeptLoose::Lies(row)).keyed(key);
                        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
                        let taken = match persist.ops.execute(&mut live, cmd) {
                            Outcome::Done(t) => t.into_values().flatten().collect::<Vec<_>>(),
                            other => {
                                let _ = sim.world.set_deleted(made, true);
                                let what = format!("{} x{count} ({base:#010X}): {other:?}", sim.name(FormId(base)).unwrap_or("?"));
                                if let Some(s) = sessions.if_live(id) {
                                    vet.checks.refuse(chars.characters.store(), &who, s, "drop", &what, now);
                                }
                                answer(link, &mut persist.ops, id, key, &what, Loose::Refused { reference: local, base, count: 0 });
                                chars.characters.recount(id, base);
                                continue;
                            }
                        };
                        // The reference keeps the units' condition and mods (§26.39), as the
                        // game's own drop does (`World::drop_item`).
                        let extra = taken.first().map(|(e, _)| fnv_sim::inventory::Extra { equipped: false, ..*e }).unwrap_or_default();
                        if let Ok(s) = sim.world.get(made) {
                            s.player_drop = true;
                            if !extra.is_plain() {
                                info!("replication: player {}'s dropped {base:#010X} {made} keeps its condition {:?} and mods {}", id.slot() + 1, extra.condition, extra.mods);
                            }
                            s.extra = extra;
                        }
                        r.loose += 1;
                        if n < count {
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "drop", &format!("{} x{count} ({base:#010X}): its stand-in held {n}, which alone is placed", sim.name(FormId(base)).unwrap_or("?")), now);
                            }
                            chars.characters.recount(id, base);
                        }
                        info!("replication: player {} dropped {} x{n}: made here as {made}, every player sees it", id.slot() + 1, sim.name(FormId(base)).unwrap_or("?"));
                        answer(link, &mut persist.ops, id, key, "", Loose::Made { local, host: made.0 });
                    }
                    Err(e) => {
                        warn!("replication: player {}'s dropped {base:#010X} cannot be made here: {e:?}", id.slot() + 1);
                        answer(link, &mut persist.ops, id, key, "cannot be made", Loose::Refused { reference: local, base, count: 0 });
                        chars.characters.recount(id, base);
                    }
                }
            }
            Loose::Took { serial, reference } => {
                // Its own number, as a drop's.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "pickup", serial });
                if let Some(again) = persist.ops.replay(key) {
                    if let Some(r) = again {
                        link.send_to(id, r);
                    }
                    continue;
                }
                let rf = FormId(reference);
                // Online, any loose item of the world (one the plugins placed too): it is read in
                // (`get`: not yet changed, it has no state of its own).
                let online = online_loot() && sim.world.forms.item(sim.world.peek(rf).map(|s| s.base).or_else(|| sim.world.placed.get(rf).map(|p| p.base)).unwrap_or(FormId(0))).is_some();
                if online {
                    let _ = sim.world.get(rf);
                }
                let lying = sim.world.peek(rf).filter(|s| s.player_drop || online).map(|s| (s.base.0, s.count, !s.deleted() && s.enabled(), s.player_drop));
                r.loose += 1;
                match lying {
                    Some((base, count, true, dropped)) => {
                        if let Err(why) = checks::within(at, checks::spot_of(&sim.world, rf), checks::PICK_REACH) {
                            let what = format!("{} x{count} {rf}: {why}", sim.ref_name(None, reference).unwrap_or("?"));
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "pickup", &what, now);
                            }
                            answer(link, &mut persist.ops, id, key, &what, Loose::Refused { reference, base, count });
                            h.resend(id, reference);
                            continue;
                        }
                        // Its condition and mods come back with it (a dropped armour's
                        // wear, §26.39); its owner stays the theft's business below.
                        let kept = sim.world.peek(rf).map(|s| fnv_sim::inventory::Extra { condition: s.extra.condition, mods: s.extra.mods, ..Default::default() }).filter(|e| !e.is_plain());
                        // On the player's character, one operation (`server::ops`), kept in
                        // the database at once; refused (no character known for it, no such
                        // item), the reference stays where it lies.
                        let mut plan = fnv_game::online::ops::Plan::new();
                        plan.give(Holder::Player(id), base, i64::from(count.max(1)));
                        // Its row goes with it (a drop's), or it is kept as taken (one the
                        // plugins placed), in the same operation (§26.45).
                        let gone = match sim.world.peek(rf) {
                            Some(s) if !dropped => KeptLoose::Taken(super::server::loose::row_of(reference, s)),
                            _ => KeptLoose::Gone(reference),
                        };
                        let mut cmd = Command::new("pickup", &who, format!("{} of {base:#010X} from {rf}", count.max(1)), plan).loose(gone).keyed(key);
                        if let Some(e) = kept {
                            cmd = cmd.how(Holder::Player(id), base, How::As(e));
                        }
                        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
                        if let Outcome::Refused(why) = persist.ops.execute(&mut live, cmd) {
                            let what = format!("{} x{count} {rf}: {why}", sim.ref_name(None, reference).unwrap_or("?"));
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "pickup", &what, now);
                            }
                            answer(link, &mut persist.ops, id, key, &what, Loose::Refused { reference, base, count });
                            h.resend(id, reference);
                            continue;
                        }
                        let _ = sim.world.set_deleted(rf, true);
                        // A world item another owns is a theft by the game's rules.
                        if !dropped {
                            chars.characters.crime(id, super::characters::Crime::Took { reference: rf, item: FormId(base), count: count.max(1) });
                        }
                        info!("replication: player {} took {} x{count} {rf}: gone for every player", id.slot() + 1, sim.ref_name(None, reference).unwrap_or("?"));
                    }
                    Some((base, count, false, _)) => {
                        info!("replication: player {} took {} {rf}, but it was already taken: it gives it back", id.slot() + 1, sim.ref_name(None, reference).unwrap_or("?"));
                        answer(link, &mut persist.ops, id, key, "taken already", Loose::Refused { reference, base, count });
                    }
                    None => {
                        warn!("replication: player {} took {rf}, which is no player's dropped item here", id.slot() + 1);
                        persist.ops.answered(key, "no such item", None);
                    }
                }
            }
            Loose::Made { .. } | Loose::Refused { .. } => {}
        }
    }
}

/// The server's answer to a player's numbered drop or pickup (§26.46): sent, and kept under
/// its number so a copy heard again gets it again.
fn answer(link: &Link, ops: &mut Ops, id: SessionId, key: Option<Key>, why: &str, l: Loose) {
    let bytes = repl::pack_loose(&l);
    ops.answered(key, why, Some(bytes.clone()));
    link.send_to(id, bytes);
}

/// A client: the forging test aid's acts (`online::server::checks` module notes), one
/// every [`checks::FORGE_EVERY`] seconds once its character is ready, whatever its own
/// world holds.
fn forge(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, sim: &nvf_play::sim::SimState, now: f32) {
    use super::server::checks::{self, Act};
    static ACTS: std::sync::OnceLock<Vec<Act>> = std::sync::OnceLock::new();
    let acts = ACTS.get_or_init(checks::forged_acts);
    let n = online_state.repl.forge.0;
    let (Some(&act), Some(link), true) = (acts.get(n), online_state.link.as_ref(), chars.characters.made_or_kept()) else { return };
    let since = *online_state.repl.forge.1.get_or_insert(now);
    if now < since + checks::FORGE_AFTER + checks::FORGE_EVERY * n as f32 {
        return;
    }
    online_state.repl.forge.0 += 1;
    warn!("checks: test aid: this player forges {act:?}");
    match act {
        Act::Drop { form, count, far } => {
            let Some((cell, mut pos)) = sim.world.peek(FormId::PLAYER_REF).map(|s| (s.cell.map_or(0, |c| c.0), s.pos)) else { return };
            if far {
                pos[0] += 5000.0;
            }
            link.send_reliable(None, repl::pack_loose(&Loose::Dropped { serial: command_serial(), local: 0xFF8F_0000 + n as u32, base: form, count, cell, pos, rot: [0.0; 3], mods: 0, condition: None }));
        }
        Act::Take(reference) => link.send_reliable(None, repl::pack_loose(&Loose::Took { serial: command_serial(), reference })),
        Act::Unlock { reference, terminal } => link.send_unlock(reference, terminal),
        Act::Door { reference, open } => link.send_door(reference, open),
        Act::Wield(form) => checks::WIELDED.store(form, std::sync::atomic::Ordering::Relaxed),
        Act::Pose { sneak, power } => checks::FORGED_POSE.store(u8::from(sneak) | u8::from(power) << 1, std::sync::atomic::Ordering::Relaxed),
        Act::Blast { target, dealt, off } => {
            let weapon = Some(checks::WIELDED.load(std::sync::atomic::Ordering::Relaxed)).filter(|&w| w != 0).map(FormId);
            let Some(pos) = sim.world.peek(FormId::PLAYER_REF).map(|s| s.pos) else { return };
            let at = [pos[0] + off[0] as f32, pos[1] + off[1] as f32, pos[2] + off[2] as f32];
            let h = nvf_play::combat::RelayedHit { target: FormId(target), dealt: dealt as f32, weapon, location: -1, critical: false, limb: None, armour: None, taken: false, blast_at: Some(at) };
            link.send_hit(super::wire::encode_hit(&h));
        }
        Act::Hit { target, dealt, n, critical } => {
            checks::FORGED_SWINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let weapon = Some(checks::WIELDED.load(std::sync::atomic::Ordering::Relaxed)).filter(|&w| w != 0).map(FormId);
            let dealt = dealt as f32;
            let armour = fnv_combat::damage::ArmourIn { raw: dealt, floor_base: dealt, part_mult: 1.0, ..Default::default() };
            let h = nvf_play::combat::RelayedHit { target: FormId(target), dealt, weapon, location: 0, critical, limb: None, armour: Some(armour), taken: false, blast_at: None };
            for _ in 0..n {
                link.send_hit(super::wire::encode_hit(&h));
            }
        }
        Act::Carry { reference, far } | Act::Grass { item: reference, far } => {
            let Some(mut pos) = sim.world.peek(FormId::PLAYER_REF).map(|s| s.pos) else { return };
            if far {
                pos[0] += 5000.0;
            }
            if let Act::Carry { .. } = act {
                link.send_reliable(None, repl::pack_carry(&repl::Carry { reference, pos, rot: [0.0; 3], done: true }));
            } else {
                for item in repl::pack_effects(&[Effect::GrassLanded { pos, item: reference }], ITEM) {
                    link.send_reliable(None, item);
                }
            }
        }
        Act::Campfire(reference) => link.send_campfire(reference),
        Act::Needs(v) => {
            *checks::FORGED_NEEDS.lock().unwrap_or_else(|e| e.into_inner()) = Some(v.map(f64::from));
            chars.characters.send_soon();
        }
    }
}

/// A guest: the host's answer about its drop or pickup.
fn guest_loose(link: &Link, r: &mut Repl, sim: &mut nvf_play::sim::SimState, l: Loose, moved: &mut Vec<u32>) {
    match l {
        Loose::Made { local, host } => {
            let (lf, hf) = (FormId(local), FormId(host));
            r.loose += 1;
            match sim.world.peek(lf).filter(|s| !s.deleted() && s.enabled()).cloned() {
                Some(s) => {
                    // This game's copy takes the host's number: the same item for everyone.
                    let _ = sim.world.set_deleted(lf, true);
                    if sim.world.peek(hf).is_none() && sim.world.place_as(hf, s.base, s.cell, s.pos, s.rot).is_ok() {
                        if let Ok(n) = sim.world.get(hf) {
                            n.count = s.count;
                            n.extra = s.extra;
                            n.player_drop = true;
                        }
                    }
                    r.shared.insert(host, (s.base.0, s.count));
                    if !moved.contains(&host) {
                        moved.push(host);
                    }
                    info!("replication: this player's dropped {} {lf} is {hf} in the host's world", sim.name(s.base).unwrap_or("?"));
                }
                None => {
                    // Taken back here before the host had it: taken there too.
                    info!("replication: this player's dropped {lf} was taken back before the host made it ({hf}): taken there too");
                    link.send_reliable(None, repl::pack_loose(&Loose::Took { serial: command_serial(), reference: host }));
                }
            }
        }
        // Its own drop the server did not take (`online::server::checks`): its copy goes,
        // and the server tells what it holds.
        Loose::Refused { reference, count: 0, .. } if reference >= GUEST_CREATED => {
            r.loose += 1;
            let _ = sim.world.set_deleted(FormId(reference), true);
            moved.push(reference);
            info!("replication: the server did not take this player's drop {reference:#010X}: taken away here");
        }
        Loose::Refused { reference, base, count } => {
            r.loose += 1;
            let back = sim.world.remove_item(FormId::PLAYER_REF, FormId(base), count).unwrap_or(0);
            r.excuses.push((base, back));
            info!("replication: the server did not give this player {} {reference:#010X} (another player took it first, or it was out of reach): {back} of {count} given back", sim.name(FormId(base)).unwrap_or("?"));
        }
        Loose::Dropped { .. } | Loose::Took { .. } => {}
    }
}

/// A guest: its own drops that came to rest go to the host, and its pickups of the
/// players' dropped items are asked of it (module notes).
fn guest_drops(link: &Link, r: &mut Repl, sim: &nvf_play::sim::SimState, phys: Option<&nvf_play::phys::PhysState>, now: f32) {
    // Online: every loose item this player took from the world is asked of the server,
    // which takes it from every player's world or, taken already, has it given back.
    for k in std::mem::take(&mut r.picked) {
        if !online_loot() || r.shared.contains_key(&k) || k >= GUEST_CREATED {
            continue;
        }
        r.loose += 1;
        info!("replication: this player took {} {k:#010X} from the world: asked of the server", sim.ref_name(None, k).unwrap_or("?"));
        link.send_reliable(None, repl::pack_loose(&Loose::Took { serial: command_serial(), reference: k }));
    }
    type Mine = (FormId, u32, i32, u32, [f32; 3], [f32; 3], fnv_sim::inventory::Extra);
    let mine: Vec<Mine> = sim
        .world
        .created()
        .filter(|(k, s)| k.0 >= GUEST_CREATED && s.player_drop && !s.deleted() && s.enabled() && !r.drops_sent.contains(&k.0))
        .map(|(k, s)| (k, s.base.0, s.count, s.cell.map_or(0, |c| c.0), s.pos, s.rot, s.extra))
        .collect();
    r.drops_waiting.retain(|k, _| mine.iter().any(|m| m.0 .0 == *k));
    for (k, base, count, cell, pos, rot, unit) in mine {
        let (pos, rot, sleeping) = phys.and_then(|p| p.ref_pose_now(k.0)).unwrap_or((pos, rot, false));
        // Dropped now: the server's move once it goes (`online::holdings`), not a use.
        if !r.drops_waiting.contains_key(&k.0) && !r.drops_sent.contains(&k.0) {
            r.excuses.push((base, count));
        }
        let w = r.drops_waiting.entry(k.0).or_insert((now, pos, now));
        if (w.1[0] - pos[0]).hypot(w.1[1] - pos[1]).hypot(w.1[2] - pos[2]) > DROP_STILL {
            (w.1, w.2) = (pos, now);
        }
        let (since, still) = (w.0, w.2);
        if !sleeping && now - still < DROP_REST && now - since < CARRY_FALL_MAX {
            continue;
        }
        link.send_reliable(None, repl::pack_loose(&Loose::Dropped { serial: command_serial(), local: k.0, base, count, cell, pos, rot, mods: unit.mods, condition: unit.condition }));
        r.drops_sent.insert(k.0);
        r.drops_waiting.remove(&k.0);
        r.loose += 1;
        info!("replication: this player dropped {} x{count} {k}, at rest at {pos:?}: it goes to the host", sim.name(FormId(base)).unwrap_or("?"));
    }
    let gone: Vec<u32> = r.shared.keys().copied().filter(|&k| sim.world.peek(FormId(k)).is_none_or(|s| s.deleted() || !s.enabled())).collect();
    for k in gone {
        r.shared.remove(&k);
        if r.host_took.remove(&k) {
            continue;
        }
        r.loose += 1;
        info!("replication: this player took the dropped {} {k:#010X}: asked of the host", sim.ref_name(None, k).unwrap_or("?"));
        link.send_reliable(None, repl::pack_loose(&Loose::Took { serial: command_serial(), reference: k }));
    }
}

fn perf_line(online_state: &mut OnlineState, pres: &mut crate::online::ClientPresentation, srepl: &mut crate::online::ServerReplication, now: f32) {
    let r = &mut online_state.repl;
    let h = &mut srepl.stream;
    let Some(link) = online_state.link.as_ref() else {
        // The solo baseline ([`PERF_ENV`]).
        let since = *r.perf.since.get_or_insert(now);
        if now - since >= PERF_EVERY {
            let f = &r.perf.frames;
            info!("replication perf: solo frame avg {:.2} ms p95 {:.2} p99 {:.2} ({} frames)", average(f), percentile(f, 0.95), percentile(f, 0.99), f.len());
            r.perf.frames.clear();
            r.perf.spent.clear();
            r.perf.since = Some(now);
        }
        return;
    };
    let since = *r.perf.since.get_or_insert(now);
    let span = now - since;
    if span < PERF_EVERY {
        return;
    }
    let traffic = link.traffic();
    let rate = |id: u8, f: fn(&net::Traffic) -> u64, t: &net::Traffic| {
        let before = r.perf.traffic.get(&id).map_or(0, f);
        (f(t).saturating_sub(before)) as f32 / span / 1024.0
    };
    let frames = &r.perf.frames;
    let (avg, p95, p99) = (average(frames), percentile(frames, 0.95), percentile(frames, 0.99));
    let (spent_avg, spent_max) = (average(&r.perf.spent), r.perf.spent.iter().copied().fold(0.0, f32::max));
    let mut line = format!(
        "replication perf: {} frame avg {avg:.2} ms p95 {p95:.2} p99 {p99:.2} ({} frames); replication {spent_avg:.3} ms/frame (max {spent_max:.2})",
        if link.is_host() { "host" } else { "guest" },
        frames.len()
    );
    if link.is_host() {
        for t in &traffic {
            line += &format!(
                "; player {}: sent {:.2} KB/s heard {:.2} KB/s, area {} refs, actors {}, changes {}, pending {}, resent {}",
                t.id + 1,
                rate(t.id, |t| t.sent, t),
                rate(t.id, |t| t.heard, t),
                h.interest.iter().find(|(s, _)| s.slot() == t.id).map_or(0, |(_, n)| *n),
                h.host_npcs.len(),
                h.changes_sent.iter().find(|(s, _)| s.slot() == t.id).map_or(0, |(_, n)| *n),
                t.pending,
                t.resent
            );
        }
        line += &format!("; desyncs {}, effects {}, players' drops {}", h.desyncs, h.effects_sent, r.loose);
    } else if let Some(t) = traffic.first() {
        line += &format!(
            "; from host: heard {:.2} KB/s sent {:.2} KB/s, changes {} (corrections {}), poses {:.0}/s, snapshot lag avg {:.0} ms p95 {:.0} ms (over the lowest seen), effects {}, players' drops {}",
            rate(0, |t| t.heard, t),
            rate(0, |t| t.sent, t),
            r.applied,
            r.corrections,
            r.poses_heard as f32 / span,
            average(&r.lag),
            percentile(&r.lag, 0.95),
            r.effects_played,
            r.loose
        );
        if !r.corrected.is_empty() {
            let mut most: Vec<((u32, u8), u64)> = r.corrected.drain().collect();
            most.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let top: Vec<String> = most.iter().take(3).map(|((id, c), n)| format!("{id:08X} {} x{n}", comp_name(*c))).collect();
            line += &format!("; most corrected since the last line: {}", top.join(", "));
        }
        r.poses_heard = 0;
        r.lag.clear();
    }
    info!("{line}");
    if std::env::var(HUD_ENV).is_ok_and(|v| v == "1") {
        pres.repl_hud = Some(line);
    }
    let r = &mut online_state.repl;
    r.perf.traffic = traffic.into_iter().map(|t| (t.id, t)).collect();
    r.perf.frames.clear();
    r.perf.spent.clear();
    r.perf.since = Some(now);
}

/// The optional corner readout ([`HUD_ENV`]): the newest perf line, top right.
#[derive(Component)]
pub(super) struct ReplHud;

/// The host's: every body part gone here goes to the guests (`Effect::Dismember`).
pub(super) fn dismember_out(mut online_state: ResMut<OnlineState>, mut gone: MessageReader<nvf_play::dismember::Dismembered>) {
    let host = online_state.link.as_ref().is_some_and(|l| l.is_host()) && online_state.peers.values().any(|p| !p.lost);
    for d in gone.read() {
        if host {
            info!("replication: {:#010X} lost part {} ({}): the guests see it too", d.form_id, d.part, if d.exploded { "exploded" } else { "severed" });
            online_state.repl.dismembered.push(Effect::Dismember { actor: d.form_id, data: d.data.0, part: d.part as u16, location: d.location, exploded: d.exploded, point: d.point, dir: d.dir });
        }
    }
}

/// The host's: the grass patches its fires light go to the guests (`Effect::GrassFire`):
/// the host decides where a fire starts and how it spreads, each guest burns the same
/// patches [design: owner 2026-11-14, online grass fires].
pub(super) fn grass_fire_out(mut online_state: ResMut<OnlineState>, mut srepl: ResMut<crate::online::ServerReplication>, gf: Option<ResMut<nvf_play::grass_fire::GrassFires>>, mut sent: Local<u64>) {
    let srepl = &mut *srepl;
    let Some(mut gf) = gf else { return };
    let host = online_state.link.as_ref().is_some_and(|l| l.is_host()) && online_state.peers.values().any(|p| !p.lost);
    gf.fires.record = host;
    if !host {
        gf.fires.lit.clear();
        srepl.stream.grass_asked.clear();
        srepl.stream.grass_for.clear();
        return;
    }
    // A guest that joined, or stands in its place after the syncing screen: the fires as
    // they are now, burning patches and burnt-out ones.
    let joined = std::mem::take(&mut srepl.stream.grass_for);
    if !joined.is_empty() {
        let snap: Vec<Effect> = gf.fires.snapshot().into_iter().map(grass_effect).collect();
        if let Some(link) = online_state.link.as_mut() {
            for id in joined {
                if snap.is_empty() {
                    continue;
                }
                let burning = snap.iter().filter(|e| matches!(e, Effect::GrassFire { fire, .. } if *fire != nvf_play::grass_fire::BURNT_OUT)).count();
                info!("replication: player {} is told the grass fires here: {burning} patches burning, {} burnt out", id.slot() + 1, snap.len() - burning);
                for item in repl::pack_effects(&snap, ITEM) {
                    link.send_to(id, item);
                }
            }
        }
    }
    if !srepl.stream.grass_asked.is_empty() {
        info!("replication: {} burning landing(s) of the guests: the grass there is lit here as for the host's own", srepl.stream.grass_asked.len());
        let asked = std::mem::take(&mut srepl.stream.grass_asked);
        gf.asked.extend(asked);
    }
    let lit = std::mem::take(&mut gf.fires.lit);
    if lit.is_empty() {
        return;
    }
    if *sent == 0 || lit.iter().any(|p| gf.fires.fires().iter().find(|f| f.id == p.fire).is_some_and(|f| f.patches == 1)) {
        info!("replication: a grass fire burns here ({} patches lit this frame): the guests burn the same patches", lit.len());
    }
    *sent += lit.len() as u64;
    online_state.repl.grass_lit.extend(lit.into_iter().map(grass_effect));
}

/// A lit (or burnt-out) patch as the effect the guests take.
fn grass_effect(p: nvf_play::grass_fire::LitPatch) -> Effect {
    // A player's (the host's own reference is another player on a guest): none.
    let by = p.by.filter(|b| *b != FormId::PLAYER_REF).map_or(0, |b| b.0);
    Effect::GrassFire { x: p.key.0, y: p.key.1, z: p.z, fire: p.fire, item: p.item.0, by, secs: p.secs }
}

/// A guest's: the host's lit grass patches, handed to the fires here
/// (`nvf_play::grass_fire::GrassFires::remote`), which light nothing of their own while
/// this game is a guest.
pub(super) fn grass_fire_in(mut online_state: ResMut<OnlineState>, gf: Option<ResMut<nvf_play::grass_fire::GrassFires>>) {
    let Some(mut gf) = gf else {
        online_state.repl.grass_lit.clear();
        return;
    };
    let guest = online_state.link.as_ref().is_some_and(|l| !l.is_host());
    if gf.guest != guest {
        info!("replication: grass fires {}", if guest { "follow the host's (this game lights none of its own)" } else { "are this game's own again" });
        gf.guest = guest;
    }
    if !guest {
        gf.remote.clear();
        gf.ask.clear();
        return;
    }
    let ask = std::mem::take(&mut gf.ask);
    if !ask.is_empty() {
        if let Some(link) = online_state.link.as_mut() {
            info!("replication: {} burning landing(s) of this player: the host lights the grass", ask.len());
            let effects: Vec<Effect> = ask.iter().map(|l| Effect::GrassLanded { pos: l.point, item: l.item.0 }).collect();
            for item in repl::pack_effects(&effects, ITEM) {
                link.send_reliable(None, item);
            }
        }
    }
    for e in std::mem::take(&mut online_state.repl.grass_lit) {
        let Effect::GrassFire { x, y, z, fire, item, by, secs } = e else { continue };
        gf.remote.push(nvf_play::grass_fire::LitPatch { key: (x, y), z, fire, item: FormId(item), by: (by != 0).then_some(FormId(by)), secs });
    }
}

/// A guest's: the host's gone body parts, taken off here (the game's record, read by
/// IsLimbGone) and drawn as the host's were (`crate::dismember`).
pub(super) fn dismember_in(mut online_state: ResMut<OnlineState>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut out: MessageWriter<nvf_play::dismember::Dismembered>) {
    if online_state.repl.dismembered.is_empty() || online_state.link.as_ref().is_none_or(|l| l.is_host()) {
        return;
    }
    let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) else { return };
    for e in std::mem::take(&mut online_state.repl.dismembered) {
        let Effect::Dismember { actor, data, part, location, exploded, point, dir } = e else { continue };
        // Once: a digest may send it again.
        if g.dismember(FormId(actor), &[(location, exploded)], None).is_empty() {
            continue;
        }
        info!("replication: the host's {actor:#010X} lost part {part} ({}): taken off here too", if exploded { "exploded" } else { "severed" });
        out.write(nvf_play::dismember::Dismembered { form_id: actor, data: FormId(data), part: usize::from(part), location, exploded, point, dir });
    }
}

/// The host's: each body at rest here (`crate::ragdoll::Ragdolls::rest`, not one still
/// falling) as a [`Value::Pose`], for the guests ([`corpses_in`]). Sent with the actors the
/// host draws or simulates (`host_side`), so a guest that comes by later gets it too.
pub(super) fn corpses_out(mut online_state: ResMut<OnlineState>, ragdolls: Res<crate::ragdoll::Ragdolls>, time: Res<Time>, mut last: Local<f32>) {
    let online_state = &mut *online_state;
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) || online_state.peers.is_empty() {
        online_state.repl.host_rest.clear();
        return;
    }
    // As often as the change log goes out (`TICK`).
    let now = time.elapsed_secs();
    if now - *last < TICK {
        return;
    }
    *last = now;
    let r = &mut online_state.repl;
    r.host_rest.retain(|id, _| ragdolls.rest.contains_key(id) && !ragdolls.falling.contains(id));
    for (&id, rest) in ragdolls.rest.iter().filter(|(id, _)| !ragdolls.falling.contains(id) && **id != FormId::PLAYER_REF.0) {
        let pose = Value::Pose { bones: rest.iter().map(|b| b.as_ref().map(pose_bone)).collect() };
        if r.host_rest.get(&id) != Some(&pose) {
            r.host_rest.insert(id, pose);
        }
    }
}

/// A guest's: the host's bodies at rest, laid down here in the host's pose and at rest
/// (`crate::ragdoll::start` puts a body back asleep in its stored pose). A body that died
/// in sight here keeps its own fall; one drawn dead (the guest came by afterwards, or
/// drew it again) is put in the host's pose at once [playtest 119 items 145 and 161].
pub(super) fn corpses_in(
    mut online_state: ResMut<OnlineState>,
    mut ragdolls: ResMut<crate::ragdoll::Ragdolls>,
    phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut corpses: Query<(&crate::limbs::ActorRig, &mut crate::ragdoll::Corpse)>,
) {
    if online_state.repl.poses_in.is_empty() {
        return;
    }
    let mut phys = phys;
    for (id, bones) in std::mem::take(&mut online_state.repl.poses_in) {
        let pose: Vec<Option<fnv_collide::Iso>> = bones.iter().map(|b| b.as_ref().map(iso_of_bone)).collect();
        let drawn = corpses.iter_mut().find(|(rig, _)| rig.reference == id);
        if let Some((_, mut c)) = drawn {
            if c.fell_here {
                continue;
            }
            if c.body_bones().len() != pose.len() {
                warn!("replication: the host's body {id:#010X} has {} ragdoll bodies, {} here: its pose is not used", pose.len(), c.body_bones().len());
                continue;
            }
            if c.live {
                if let Some(p) = phys.as_deref_mut() {
                    p.world.remove_ragdoll(id);
                }
                c.live = false;
            }
        }
        if ragdolls.rest.get(&id) == Some(&pose) {
            continue;
        }
        let at = pose.iter().flatten().next().map(|i| i.translation).unwrap_or_default();
        info!("replication: the host's body {id:#010X} lies at rest at ({:.0}, {:.0}, {:.0}): laid down here in its pose", at[0], at[1], at[2]);
        ragdolls.rest.insert(id, pose);
        ragdolls.falling.remove(&id);
    }
}

fn pose_bone(i: &fnv_collide::Iso) -> PoseBone {
    let r = &i.rotation;
    let m = Mat3::from_cols(Vec3::new(r[0], r[3], r[6]), Vec3::new(r[1], r[4], r[7]), Vec3::new(r[2], r[5], r[8]));
    let q = Quat::from_mat3(&m).normalize();
    PoseBone::new(i.translation, [q.x, q.y, q.z, q.w])
}

fn iso_of_bone(b: &PoseBone) -> fnv_collide::Iso {
    let [x, y, z, w] = b.quat();
    let m = Mat3::from_quat(Quat::from_xyzw(x, y, z, w));
    let (c0, c1, c2) = (m.x_axis, m.y_axis, m.z_axis);
    fnv_collide::Iso { translation: b.at, rotation: [c0.x, c1.x, c2.x, c0.y, c1.y, c2.y, c0.z, c1.z, c2.z] }
}

pub(super) fn hud(mut commands: Commands, mut pres: ResMut<crate::online::ClientPresentation>, mut shown: Query<&mut Text, With<ReplHud>>) {
    let pres = &mut *pres;
    let Some(line) = pres.repl_hud.take() else { return };
    let text = line.replace("; ", "\n");
    match shown.single_mut() {
        Ok(mut t) => t.0 = text,
        Err(_) => {
            commands.spawn((
                ReplHud,
                Text::new(text),
                TextFont { font_size: FontSize::Px(11.0), ..default() },
                TextColor(Color::srgba(1.0, 0.85, 0.5, 0.9)),
                Node { position_type: PositionType::Absolute, top: Val::Px(8.0), right: Val::Px(8.0), max_width: Val::Px(520.0), ..default() },
            ));
        }
    }
}

/// A replicated component's name, for the perf line.
fn comp_name(c: u8) -> &'static str {
    match c {
        comp::ENABLED => "enabled",
        comp::PLACE => "place",
        comp::OPEN => "open",
        comp::LOCK => "lock",
        comp::LIFE => "life",
        comp::LOOK => "look",
        comp::EXISTS => "exists",
        comp::ANIM => "anim",
        comp::ITEM => "item",
        _ => "?",
    }
}

/// A guest, where it is: its id, place, feet and yaw.
impl Repl {
    /// A closed session's share (`server::sessions::release`): what it sent and is not
    /// yet read, and what the stream kept for it. A new player in its slot starts anew.
    pub(in crate::online) fn forget(&mut self, slot: SessionId) {
        self.inbox.retain(|(id, _)| *id != slot);
        self.stash_in.retain(|(id, _)| *id != slot);
        self.trade_in.retain(|(id, _)| *id != slot);
        self.wager_in.retain(|(id, _)| *id != slot);
        self.term_in.retain(|(id, _)| *id != slot);
        self.window_in.retain(|(id, _)| *id != slot);
        self.party_in.retain(|(id, _)| *id != slot);
        self.house_in.retain(|(id, _)| *id != slot);
        self.build_in.retain(|(id, _)| *id != slot);
        self.faction_in.retain(|(id, _)| *id != slot);
        self.life_in.retain(|(id, _)| *id != slot);
        self.account_in.retain(|(id, _)| *id != slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The snapshot lag over a host started again: its clock counts from zero, so without
    /// the reset every round reads the old run's lead (ship19: 124204 ms).
    #[test]
    fn the_snapshot_lag_starts_again_with_the_host() {
        let mut floor = None;
        // The old host's run, 130 s in when the guest started: rounds 2-6 ms late.
        assert_eq!(snapshot_lag(&mut floor, 1_000, 130_000), 0.0);
        assert_eq!(snapshot_lag(&mut floor, 2_006, 131_000), 6.0);
        // The new run's clock starts again; the guest's goes on.
        assert_eq!(snapshot_lag(&mut floor, 3_000, 5), 131_995.0, "over the old run's floor");
        floor = None;
        assert_eq!(snapshot_lag(&mut floor, 3_000, 5), 0.0);
        assert_eq!(snapshot_lag(&mut floor, 4_003, 1_005), 3.0);
    }

    fn change(reference: u32, value: Value) -> Change {
        Change { reference, value }
    }

    fn exists(reference: u32) -> Change {
        change(reference, Value::Exists { base: 0x15169, cell: 0xDA726, pos: [1.0, 2.0, 3.0], rot: [0.0; 3] })
    }

    fn enabled(reference: u32, enabled: bool) -> Change {
        change(reference, Value::Enabled { enabled, deleted: false })
    }

    /// A reference's components heard before its making (an item split over two, or the
    /// old order with Exists last) wait, and come right after it, in their order; those of
    /// a reference made here already go at once (online-server.md §26.50).
    #[test]
    fn a_reference_is_made_before_its_components() {
        let dynamic = FormId::FIRST_DYNAMIC.0 + 5;
        let other = FormId::FIRST_DYNAMIC.0 + 6;
        let mut early = HashMap::new();
        let unmade = |r: u32| r == dynamic;
        let first = hold_early(&mut early, vec![enabled(dynamic, true), enabled(other, false)], unmade, 1.0);
        assert_eq!(first, vec![enabled(other, false)]);
        let then = hold_early(&mut early, vec![exists(dynamic), change(dynamic, Value::Life { dead: false })], unmade, 2.0);
        assert_eq!(then, vec![exists(dynamic), enabled(dynamic, true), change(dynamic, Value::Life { dead: false })]);
        assert!(early.is_empty());
        // Never made: dropped after a while, and no more than EARLY_MAX wait.
        let lost = FormId::FIRST_DYNAMIC.0 + 9;
        let many: Vec<Change> = (0..EARLY_MAX + 4).map(|i| enabled(lost, i % 2 == 0)).collect();
        assert!(hold_early(&mut early, many, |r| r == lost, 3.0).is_empty());
        assert_eq!(early[&lost].1.len(), EARLY_MAX);
        hold_early(&mut early, Vec::new(), |_| false, 3.0 + EARLY_KEEP);
        assert!(early.is_empty());
    }

    /// Made and deleted before a guest's first snapshot: nothing of it goes to that guest
    /// (it never had it); one it had is told of the delete; a shared item is not skipped
    /// (its number is a guest's drop), nor a reference of the data files.
    #[test]
    fn made_and_deleted_before_the_first_snapshot_is_not_sent() {
        let dynamic = FormId(FormId::FIRST_DYNAMIC.0 + 1);
        let gone = [Value::Exists { base: 1, cell: 2, pos: [0.0; 3], rot: [0.0; 3] }, Value::Enabled { enabled: false, deleted: true }];
        assert!(gone_unseen(dynamic, false, &gone));
        assert!(!gone_unseen(dynamic, true, &gone), "a guest that had it hears of the delete");
        assert!(!gone_unseen(FormId(0x0010_C0DE), false, &gone), "a reference of the data files");
        let item = [Value::Item { base: 1, count: 1, cell: 2, pos: [0.0; 3], rot: [0.0; 3], mods: 0, condition: None }, Value::Enabled { enabled: false, deleted: true }];
        assert!(!gone_unseen(dynamic, false, &item));
        assert!(!gone_unseen(dynamic, false, &gone[..1]), "not deleted");
    }

    /// A snapshot is done when its start was heard on this stream and its count of changes
    /// all came; an end without its start (a stream started again between), another
    /// serial's start (an area changed during the sync: the newer ask's start), or a count
    /// short is not (online-server.md §26.50).
    #[test]
    fn a_snapshot_is_done_only_whole() {
        assert!(snapshot_whole(Some((4, 12)), 4, 12));
        assert!(snapshot_whole(Some((4, 0)), 4, 0));
        assert!(!snapshot_whole(None, 4, 12), "its start on an older stream");
        assert!(!snapshot_whole(Some((4, 11)), 4, 12), "a change short");
        assert!(!snapshot_whole(Some((5, 12)), 4, 12), "the old area's answer after the new ask's start");
    }

    #[test]
    fn a_resting_bone_reaches_a_guest_as_the_host_has_it() {
        // 90 degrees about z, then 30 about x (as `ragdoll`'s test), at a point.
        let (s, c) = 30f32.to_radians().sin_cos();
        let i = fnv_collide::Iso { translation: [120.0, -40.0, 66.0], rotation: [0.0, -c, s, 1.0, 0.0, 0.0, 0.0, s, c] };
        let back = iso_of_bone(&pose_bone(&i));
        assert_eq!(back.translation, i.translation);
        assert!(back.rotation.iter().zip(&i.rotation).all(|(a, b)| (a - b).abs() < 2e-4), "{:?}", back.rotation);
    }
}
