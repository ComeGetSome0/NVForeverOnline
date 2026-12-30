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
//!   back what the guest's own save had changed there. None is made while the host is lost
//!   or takes nothing ([`digest_due`]).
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
use super::server::ops::{Key, Ops};
use nvf_net::repl::{self, comp, ActorPose, Change, Digest, Effect, Loose, PoseBone, Shadow, Value};
use std::collections::BTreeSet;
use std::time::Instant;
use bevy::tasks::{ComputeTaskPool, ParallelSliceMut};
use nvf_net::sessions::SessionId;
use bevy::text::FontSize;

/// How often the host sends changes and actor poses.
pub(crate) const TICK: f32 = 0.05;
/// How often the host goes over every reference it holds near each guest.
const SWEEP: f32 = 1.0;
/// How often a guest sends its digest.
const DIGEST_EVERY: f32 = 3.0;
/// A reference changed this recently is in flight, not out of step (`Repl::sent_at`)
/// [engineering choice: two digests].
const SETTLE: f32 = 2.0 * DIGEST_EVERY;
/// A guest whose reliable items have waited this long with none acknowledged makes no digest:
/// the host takes nothing [design: well past a round trip and a few resends].
const UNANSWERED: std::time::Duration = std::time::Duration::from_secs(1);
/// The server's players' mines and traps waiting to be judged at most (a world loading).
const TRAPS_ASKED_MAX: usize = 512;
/// How often each side writes its perf line.
const PERF_EVERY: f32 = 5.0;
/// A player's area: its interior cell, or this far around it outdoors (game units).
const REACH: f32 = 9000.0;
/// A standing actor's pose goes again this often, so the guest keeps it.
const KEEP_ALIVE: f32 = 1.0;

/// How long after an actor came back in the host's world a guest takes its death from the
/// reliable word alone (seconds): a pose of its corpse, sent before and late on the way (the
/// poses are not in one order with that word), would have it die again here [design: well past
/// the delay of any link a game is played over].
const BACK_SETTLE: f32 = 1.0;

/// Whether a guest takes an actor's pose as a dead one's: `flags` the pose's own, `dead` the
/// host's reliable word, `back` just come back ([`BACK_SETTLE`]).
fn pose_dead(flags: u8, dead: bool, back: bool) -> bool {
    dead || (!back && flags & npc_flag::DEAD != 0)
}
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
        self.traps_asked.retain(|(id, _)| *id != slot);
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
    /// A guest: what the host's last Look heard while actor `r` was alive had it wear and
    /// hold ([`Slow::alive_worn`]).
    pub(in crate::online) fn alive_worn(&self, r: u32) -> Option<Vec<FormId>> {
        self.slow.get(&r).and_then(|s| s.alive_worn.as_ref()).map(|w| w.iter().map(|&i| FormId(i)).collect())
    }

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
    /// A player's game: the parts heard of a window longer than one item (§26.214).
    pub window_parts: repl::WindowParts,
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
    pub(crate) dismembered: Vec<Effect>,
    /// A guest's: the gone body parts of the host's actors as they are (`Value::Limbs`), set
    /// here after the parts that go now ([`dismember_in`](super::client::replication)).
    pub(crate) limbs_in: Vec<(u32, Vec<(i32, bool)>)>,
    /// A guest's: the host's actors gone to ash or goo, or no longer (`Value::Ash`: culled,
    /// its pile), to set here ([`ash_in`](super::client::replication)).
    pub(crate) ash_in: Vec<(u32, bool, u32)>,
    /// A guest's: the destruction of the host's things (`Value::Damage`), and the stages they
    /// came to just now (`Effect::Broke`: before, after), to show here.
    pub(crate) damage_in: Vec<(u32, Option<repl::Damage>)>,
    pub(crate) broke_in: Vec<(u32, i32, i32)>,
    /// The host's: grass patches its fires lit, for the guests ([`grass_fire_out`]); a
    /// guest's: those the host sent, to burn here ([`grass_fire_in`]).
    pub(crate) grass_lit: Vec<Effect>,
    /// A player's game: the server's word of mines and traps (`Effect::MineLit`,
    /// `RigSays`, `Harmed`), taken by `client::traps` (§26.306).
    pub(crate) traps_in: Vec<Effect>,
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
    pub(crate) host_rest: HashMap<u32, Value>,
    pub(crate) poses_in: Vec<(u32, Vec<Option<PoseBone>>)>,
    /// A guest's: the host's poses of bodies still falling here, to compare once they lie
    /// ([`corpses_in`]).
    pub(crate) poses_waiting: HashMap<u32, Vec<Option<PoseBone>>>,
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
    /// A guest's: when each actor last came back in the host's world ([`pose_dead`]).
    back_at: HashMap<u32, f32>,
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
    pub(crate) loose: u64,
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
    pub(crate) grass_asked: Vec<nvf_play::grass_fire::Landed>,
    /// The server's: what its players did with mines, charges, rigged traps and gas clouds
    /// (`Effect::MineLaid`, `Detonate`, `RigTouched`, `GasHit`), judged and done by
    /// `server::traps` (§26.306).
    pub(in crate::online) traps_asked: Vec<(SessionId, Effect)>,
    /// The host's: guests to send every patch burning or burnt out now
    /// (`Fires::snapshot`): one whose stream started (a join), and one that asked for the
    /// syncing screen's answer, standing in its place with its cells loaded.
    pub(crate) grass_for: Vec<SessionId>,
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
    /// The things damaged here since the start: told on as whole once they are again
    /// (`Value::Damage`, §26.284).
    damaged: BTreeSet<FormId>,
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
    /// What the host's last Look heard while it was alive had it wear and hold (one heard
    /// while it lay dead is a looted body's, not this): `respawned_npcs` dresses the actor
    /// made anew by it (§26.220).
    alive_worn: Option<Vec<u32>>,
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

pub(crate) fn online_loot() -> bool {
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
        // Not a round lying where it hit; a mine or a charge put down is one (§26.306).
        if r.is_dynamic() && !item && !(matches!(data, Some(fnv_sim::forms::BaseData::Projectile { .. })) && st.is_some_and(|s| s.shot)) {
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

/// An actor's gone body parts as the stream carries them.
fn limbs_value(gone: &[(i32, bool)]) -> Value {
    Value::Limbs { gone: gone.iter().filter_map(|&(l, exploded)| Some((i8::try_from(l).ok()?, exploded))).collect() }
}

/// Whether an actor is gone to ash or goo, and its pile, as the stream carries them.
fn ash_value(g: &fnv_game::Game, r: FormId) -> Value {
    let pile = g.extra.get(&r).and_then(|e| e.ash_pile).map_or(0, |p| p.0);
    Value::Ash { culled: g.culled(r), pile }
}

/// A thing's destruction as the stream carries it.
fn damage_value(d: Option<fnv_game::combat::Destruction>) -> Value {
    Value::Damage(d.map(|d| repl::Damage { stages: d.stages, destroyed: d.destroyed, burning: d.burning }))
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
pub(in crate::online) fn npc_near(n: &nvf_net::net::NpcState, place: Place, feet: [f32; 3]) -> bool {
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

/// Whether reference `r` is in the area of a guest in `place` at `feet`, as this world has it.
pub(in crate::online) fn in_area(world: &fnv_sim::World, r: FormId, place: Place, feet: [f32; 3]) -> bool {
    let (cell, pos) = match world.peek(r) {
        Some(s) => (s.cell, s.pos),
        None => match world.placed.get(r) {
            Some(p) => (p.cell, p.pos),
            None => return false,
        },
    };
    spot_in_area(world, cell, pos, place, feet)
}

/// Whether `pos` in `cell` is in the area of a guest in `place` at `feet`.
fn spot_in_area(world: &fnv_sim::World, cell: Option<FormId>, pos: [f32; 3], place: Place, feet: [f32; 3]) -> bool {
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
                        if matches!(e, Effect::MineLaid { .. } | Effect::Detonate | Effect::RigTouched { .. } | Effect::GasHit { .. }) {
                            if h.traps_asked.len() < TRAPS_ASKED_MAX {
                                h.traps_asked.push((id, e));
                            }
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
    super::set_unlocked(&mut sim.world, online_state.unlocked);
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
    // And whom a script gave a level (`nvf.world.manner`).
    let levels: HashMap<u32, u16> = {
        let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
        let of = |r: u32| game?.extra.get(&FormId(r))?.level.map(|l| (r, l.clamp(0, i32::from(u16::MAX)) as u16));
        h.host_npcs.iter().filter_map(|n| of(n.reference)).collect()
    };
    // What the game holds beside the world, read once too (online-server.md §26.284): the
    // gone body parts of the drawn actors, and how far each damaged thing is destroyed
    // (a stage, not its damage: a burning car's changes every frame).
    // And who of them is gone to ash (§26.311).
    let (limbs, wrecks, ashes) = match script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) {
        Some(g) => {
            h.damaged.extend(g.damaged_refs());
            let limbs: HashMap<u32, Value> = h.host_npcs.iter().map(|n| (n.reference, limbs_value(&g.limbs_gone(FormId(n.reference))))).collect();
            let wrecks: Vec<(FormId, Value)> = h.damaged.iter().map(|&r| (r, damage_value(g.destruction_reached(r)))).collect();
            let ashes: HashMap<u32, Value> = h.host_npcs.iter().map(|n| (n.reference, ash_value(g, FormId(n.reference)))).collect();
            (limbs, wrecks, ashes)
        }
        None => Default::default(),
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
        let dirty_refs: Vec<FormId> = dirty.iter().copied().filter(|&k| k != FormId::PLAYER_REF).collect();
        let (answer, dead, levels, rolls, limbs, wrecks, ashes, changed, dirty_refs) = (&answer, &dead, &levels, &rolls, &limbs, &wrecks, &ashes, &changed, &dirty_refs);
        let tick = |g: &mut GuestTick| {
            let (id, place, feet, yaw) = (g.id, g.place, g.feet, g.yaw);
            let shadow = &mut g.shadow;
            let forced = &g.forced;
            let mut changes = Vec::new();
            let asked = answer.iter().find(|a| a.id == id);
            // An interior asked about goes whole: what this world changed and put back too (a
            // guest may hold it as it was at an earlier visit).
            let whole = asked.is_some_and(|a| matches!(a.place, Place::Interior(_)));
            let listed: &[FormId] = if sweep { changed } else { dirty_refs };
            let (here, away): (Vec<FormId>, Vec<FormId>) = listed.iter().copied().partition(|&rf| in_area(world, rf, place, feet));
            // What went out of its area while its game still has it there.
            let left_behind: Vec<FormId> = away.into_iter().filter(|&rf| left_behind(world, shadow, rf, place, feet)).collect();
            let mut consider = |rf: FormId, changes: &mut Vec<Change>, force: bool| {
                let Some(values) = world_values(world, rf) else { return };
                // Made and taken away before this guest was ever sent it (§26.50): nothing to
                // make there. Not a shared item: a guest's own drop has its number. Nor one it is
                // known to hold (`forced`, its digest): after this server's restart its shadow is
                // empty, and a bag gone meanwhile stayed in its game for good (§26.236).
                if !force && gone_unseen(rf, shadow.of(rf.0).next().is_some(), &values) {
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
            let round = round_refs(here.iter(), forced, |_| true);
            if sweep {
                g.seen += round.iter().filter(|(_, listed, _)| *listed).count();
            }
            for (rf, _, force) in round {
                consider(rf, &mut changes, force);
            }
            for rf in left_behind {
                consider(rf, &mut changes, false);
            }
            // The things destroyed near this guest: how far, a car's for who came by after it
            // burnt out too. One never damaged for it is whole there already.
            for (rf, v) in wrecks {
                if in_area(world, *rf, place, feet) && (*v != Value::Damage(None) || shadow.value(rf.0, comp::DAMAGE).is_some()) && shadow.take(rf.0, v) {
                    changes.push(Change { reference: rf.0, value: v.clone() });
                }
            }
            // The actors the host draws near this guest (P4): Life and Anim each tick, Look on
            // a sweep.
            for n in host_npcs.iter().filter(|n| npc_for(n, place, feet, left, now)) {
                let rf = FormId(n.reference);
                let mut vals = vec![Value::Life { dead: n.has(npc_flag::DEAD) || dead.contains(&n.reference), level: levels.get(&n.reference).copied().unwrap_or(0) }, Value::Anim { furniture: n.furniture, weapon: n.weapon, hostile: n.hostile, space: n.space }];
                if sweep || shadow.of(n.reference).all(|s| s.comp() != comp::LOOK) {
                    let worn = world.equipment(rf).unwrap_or_default().into_iter().map(|w| w.0).collect();
                    let level = aw.map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(n.reference));
                    vals.push(Value::Look { base: n.base, level: level.level, all_levels: level.all_levels, rolls: rolls.get(&n.reference).copied().unwrap_or(0).min(127) as u8, worn });
                }
                // The parts it lost, for who was not there when they went.
                vals.extend(limbs.get(&n.reference).cloned());
                vals.extend(ashes.get(&n.reference).cloned());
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

/// The references a replication tick looks at for one guest, each once: those `listed` (all
/// the world changed at a sweep, else what was touched since the last tick) in its area,
/// then every reference to send again (`forced`) not among them, wherever it is; with each
/// whether it was listed and whether it goes even if the guest is thought to have it. A
/// forced one the sweep does not list is as the data files have it here and moved in the
/// guest's game alone (a tin can its player kicked): until 2026-12-23 a sweep's tick lost
/// it, and as a digest comes every 3 s and a sweep every second, the next one's too
/// (online-server.md §26.249).
fn round_refs<'a>(listed: impl Iterator<Item = &'a FormId>, forced: &BTreeSet<u32>, in_area: impl Fn(FormId) -> bool) -> Vec<(FormId, bool, bool)> {
    let mut round: Vec<(FormId, bool, bool)> = listed.copied().filter(|&rf| in_area(rf)).map(|rf| (rf, true, forced.contains(&rf.0))).collect();
    let there: BTreeSet<u32> = round.iter().filter(|r| r.2).map(|r| r.0.0).collect();
    round.extend(forced.difference(&there).map(|&f| (FormId(f), false, true)));
    round
}

/// Whether a guest that has a listed `rf` in its area (`place`, `feet`) no longer should:
/// the host has it elsewhere now (`in_area` of it is false), and the guest where it was last
/// sent it, or where the data files put it. It goes once more, with the place it is at now;
/// before, only what is in the area went, so a crate carried off was left behind in the game
/// of whoever had not followed it (online-server.md §26.284).
fn left_behind(world: &fnv_sim::World, shadow: &Shadow, rf: FormId, place: Place, feet: [f32; 3]) -> bool {
    match shadow.value(rf.0, comp::PLACE) {
        Some(Value::Place { cell, pos, .. }) => spot_in_area(world, (*cell != 0).then_some(FormId(*cell)), *pos, place, feet),
        // An actor's place is its poses' word, not a component.
        _ => world.placed.get(rf).filter(|p| !matches!(&p.sig, b"ACHR" | b"ACRE")).is_some_and(|p| spot_in_area(world, p.cell, p.pos, place, feet)),
    }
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

/// Whether a guest's digest goes now; `last`: when the one before went (`f32::MIN`: one is
/// asked for at once, [`Repl::digest_now`]). None goes by itself while it is `held` (the host
/// is lost, or takes nothing: [`UNANSWERED`]): each would wait on the stream behind the ones
/// before it and tell the host of a moment long past (40 of them after a 2-minute drop), each
/// difference counted as a desync. The next goes a whole [`DIGEST_EVERY`] later, when the
/// changes that waited at the host have come. One asked for goes still: the ask it is made
/// for follows it on the stream (online-server.md §26.317).
fn digest_due(last: &mut f32, held: bool, now: f32) -> bool {
    if held && *last > f32::MIN {
        *last = now;
        return false;
    }
    if now - *last < DIGEST_EVERY {
        return false;
    }
    *last = now;
    true
}

#[allow(clippy::too_many_arguments)]
fn guest_side(commands: &mut Commands, online_state: &mut OnlineState, talk: Talk<'_>, pres: &mut crate::online::ClientPresentation, crepl: &mut crate::online::ClientReplication, sim: &mut nvf_play::sim::SimState, mut script: Option<&mut nvf_play::script::ScriptState>, mut residents: Option<&mut Residents>, (loc, player, phys): (Option<&Location>, Option<&Player>, Option<&nvf_play::phys::PhysState>), now: f32) -> Vec<u32> {
    // Which locks open for anyone, as the rules say (kept over a world loaded anew).
    super::set_unlocked(&mut sim.world, online_state.unlocked);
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
                        match &c.value {
                            Value::Limbs { gone } => r.limbs_in.push((c.reference, gone.iter().map(|&(l, x)| (i32::from(l), x)).collect())),
                            Value::Damage(d) => r.damage_in.push((c.reference, *d)),
                            Value::Ash { culled, pile } => r.ash_in.push((c.reference, *culled, *pile)),
                            _ => {}
                        }
                        // Dead on the host before, alive now: it came back (§26.28).
                        if matches!(c.value, Value::Life { dead: false, .. }) && r.slow.get(&c.reference).is_some_and(|s| s.dead) {
                            r.revived.push(c.reference);
                            // What was heard of it so far is the corpse's: its last pose is
                            // from before, or came ahead of this word and was taken as a dead
                            // one's (`Event::Actors` below). Left in, `follow_npcs` had it die
                            // here again, and nothing brought it back a second time
                            // (online-server.md §26.250).
                            crepl.npcs.remove(&c.reference);
                            r.back_at.insert(c.reference, now);
                        }
                        // A dropped thing taken into another cell: its collision is that
                        // cell's now, not the old one's.
                        let new_cell = matches!(c.value, Value::Place { cell, .. } if FormId(c.reference).is_dynamic() && sim.world.peek(FormId(c.reference)).is_some_and(|s| s.cell.map_or(0, |x| x.0) != cell));
                        if apply(sim, &mut r.slow, &c, residents.as_deref_mut(), commands) {
                            // A thing made while its cell is loaded here (built in a
                            // house) gets its collision now, not at the next visit: it
                            // was walked and aimed through until then (batch 12).
                            let follows = match &c.value {
                                Value::Enabled { .. } => !sim.is_actor(c.reference),
                                Value::Exists { base, .. } => !fnv_game::ai::is_actor_base(sim.world.forms, FormId(*base)),
                                _ => new_cell,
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
                        // The level a script gave it, over its health's bar.
                        if let (Value::Life { level, .. }, Some(g)) = (&c.value, script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game)) {
                            let rf = FormId(c.reference);
                            if *level > 0 {
                                g.extra.entry(rf).or_default().level = Some(i32::from(*level));
                            } else if let Some(e) = g.extra.get_mut(&rf) {
                                e.level = None;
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
                } else if let Some(whole) = r.window_parts.take(&item) {
                    r.window_in.extend(whole.map(|m| (SessionId::SERVER, m)));
                } else if let Some(m) = repl::unpack_party(&item) {
                    r.party_in.push((SessionId::SERVER, m));
                } else if let Some(repl::House::Doors { doors }) = repl::unpack_house(&item) {
                    info!("replication: the server lets this player through {} locks (houses' doors, a capture point's chest)", doors.len());
                    online_state.house_doors = doors;
                } else if let Some(m @ (repl::House::Card(_) | repl::House::Catalog { .. } | repl::House::Mine { .. })) = repl::unpack_house(&item) {
                    r.house_in.push((SessionId::SERVER, m));
                } else if let Some(m @ (repl::Faction::Tag { .. } | repl::Faction::Capture { .. })) = repl::unpack_faction(&item) {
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
                                Effect::Broke { reference, before, after } => r.broke_in.push((reference, i32::from(before), i32::from(after))),
                                Effect::GrassFire { .. } => r.grass_lit.push(e),
                                // Guest to host only.
                                Effect::GrassLanded { .. } | Effect::MineLaid { .. } | Effect::Detonate | Effect::RigTouched { .. } | Effect::GasHit { .. } => {}
                                // The server's mines and traps (`client::traps`, §26.306).
                                Effect::MineLit { .. } | Effect::RigSays { .. } | Effect::Harmed { .. } => r.traps_in.push(e),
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
                                // Who knows of this player (`server::noticed`, §26.252).
                                Effect::Noticed { by } => pres.noticed = Some(by),
                                // Which placed things stand still (`standing`, §26.253).
                                Effect::Still { kinds } => pres.still = Some(kinds),
                                // The server's voice chat (`voice`, §26.145).
                                Effect::Voice { on, range } => pres.voice = Some((on, range)),
                                // An admin's flying and invisibility (`standing`, §26.154).
                                Effect::Admin { fly, hidden } => pres.admin = Some((fly, hidden)),
                                // The server's rules of the settings page (`standing`, §26.163).
                                Effect::SettingsFrom { count } => pres.settings = Some((count, Vec::new())),
                                Effect::Setting { key, value } => {
                                    if let Some((_, rows)) = pres.settings.as_mut() {
                                        rows.push((key, value));
                                    }
                                }
                                // Items to put on (`standing::equip_client`, §26.160).
                                Effect::Equip { items } => pres.equip.extend(items.into_iter().map(|i| (i, 0))),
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
                r.back_at.retain(|_, at| now - *at < BACK_SETTLE);
                for p in poses {
                    r.npc_health.insert(p.reference, p.health);
                    let s = r.slow.get(&p.reference).cloned().unwrap_or_default();
                    let flags = if pose_dead(p.flags, s.dead, r.back_at.contains_key(&p.reference)) { p.flags | npc_flag::DEAD } else { p.flags & !npc_flag::DEAD };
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
    let turn = now - r.last_digest >= DIGEST_EVERY;
    let held = crepl.host_lost || (turn && link.unanswered().is_some_and(|w| w >= UNANSWERED));
    if digest_due(&mut r.last_digest, held, now) {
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
        // Its level is the game's (`guest_side`).
        Value::Life { dead, .. } => {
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
        // Laid down by [`corpses_in`]; put on the game's record by `dismember_in`, `broken_in`,
        // `ash_in`.
        Value::Pose { .. } | Value::Limbs { .. } | Value::Damage(_) | Value::Ash { .. } => false,
        Value::Look { base, level, all_levels, rolls, worn } => {
            let s = slow.entry(c.reference).or_default();
            (s.base, s.level, s.all_levels, s.rolls) = (*base, *level, *all_levels, *rolls);
            if !s.dead {
                s.alive_worn = Some(worn.clone());
            }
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
        Value::Life { .. } | Value::Anim { .. } | Value::Pose { .. } | Value::Look { .. } | Value::Limbs { .. } | Value::Damage(_) | Value::Ash { .. } => false,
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

/// The server's answer to a player's numbered drop or pickup (§26.46): sent, and kept under
/// its number so a copy heard again gets it again.
pub(crate) fn answer(link: &Link, ops: &mut Ops, id: SessionId, key: Option<Key>, why: &str, l: Loose) {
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

impl Repl {
    /// The client: an item its player dropped has not come to rest, so the server does not
    /// have the drop yet (`online::holdings`, §26.232).
    pub(super) fn drops_on_their_way(&self) -> bool {
        !self.drops_waiting.is_empty()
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
        comp::LIMBS => "limbs",
        comp::DAMAGE => "damage",
        comp::ASH => "ash",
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
    use crate::online::client::replication::iso_of_bone;
    use crate::online::server::replication::pose_bone;

    /// The snapshot lag over a host started again: its clock counts from zero, so without
    /// the reset every round reads the old run's lead (ship19: 124204 ms).
    #[test]
    fn a_corpses_late_pose_does_not_kill_who_just_came_back() {
        let corpse = npc_flag::DEAD;
        assert!(pose_dead(corpse, false, false), "a death seen in its pose first");
        assert!(pose_dead(0, true, false), "the word first");
        assert!(!pose_dead(corpse, false, true), "sent before it came back");
        assert!(pose_dead(0, true, true), "killed again at once: the reliable word");
        assert!(!pose_dead(0, false, true));
    }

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

    /// A guest's digest goes every few seconds and at once when asked for; while its server
    /// is lost none goes by itself, and the next a whole turn after it is heard again
    /// (online-server.md §26.317).
    #[test]
    fn a_lost_server_is_told_no_digest() {
        let mut last = 0.0;
        assert!(!digest_due(&mut last, false, DIGEST_EVERY - 0.1));
        assert!(digest_due(&mut last, false, DIGEST_EVERY));
        assert_eq!(last, DIGEST_EVERY);
        // Lost for two minutes, a frame every 0.1 s: none.
        let lost_from = DIGEST_EVERY + 0.1;
        assert!((0..1200).all(|i| !digest_due(&mut last, true, lost_from + i as f32 * 0.1)));
        let back = lost_from + 120.0;
        assert!(!digest_due(&mut last, false, back));
        assert!(!digest_due(&mut last, false, back + DIGEST_EVERY - 0.2));
        assert!(digest_due(&mut last, false, back + DIGEST_EVERY));
        // Asked for while it is lost (an arrival's): it goes, once.
        last = f32::MIN;
        assert!(digest_due(&mut last, true, back + 10.0));
        assert!(!digest_due(&mut last, true, back + 20.0));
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
        let then = hold_early(&mut early, vec![exists(dynamic), change(dynamic, Value::Life { dead: false, level: 0 })], unmade, 2.0);
        assert_eq!(then, vec![exists(dynamic), enabled(dynamic, true), change(dynamic, Value::Life { dead: false, level: 0 })]);
        assert!(early.is_empty());
        // Never made: dropped after a while, and no more than EARLY_MAX wait.
        let lost = FormId::FIRST_DYNAMIC.0 + 9;
        let many: Vec<Change> = (0..EARLY_MAX + 4).map(|i| enabled(lost, i % 2 == 0)).collect();
        assert!(hold_early(&mut early, many, |r| r == lost, 3.0).is_empty());
        assert_eq!(early[&lost].1.len(), EARLY_MAX);
        hold_early(&mut early, Vec::new(), |_| false, 3.0 + EARLY_KEEP);
        assert!(early.is_empty());
    }

    /// A reference to send again goes on whatever tick comes next: listed or not, in the
    /// guest's area or not, and once (online-server.md §26.249).
    #[test]
    fn a_reference_to_send_again_goes_on_a_sweeps_tick_too() {
        let (can, door, far) = (FormId(0x0017_1CB9), FormId(0x0010_AB6C), FormId(0x0010_C0DE));
        let near = |rf: FormId| rf != far;
        // The can is in the guest's digest alone: no change of this world lists it.
        let forced = BTreeSet::from([can.0]);
        assert_eq!(round_refs([door, far].iter(), &forced, near), vec![(door, true, false), (can, false, true)]);
        assert_eq!(round_refs([].iter(), &forced, near), vec![(can, false, true)]);
        // Listed too: once, forced.
        assert_eq!(round_refs([can, door].iter(), &forced, near), vec![(can, true, true), (door, true, false)]);
        // Listed and out of the area: still sent again.
        assert_eq!(round_refs([far].iter(), &BTreeSet::from([far.0]), near), vec![(far, false, true)]);
    }

    /// What was carried out of a guest's area goes to it once more, with its new place, if
    /// the guest still has it there: where it was sent it last, or where the data files put it
    /// (online-server.md §26.284).
    #[test]
    fn what_left_a_guests_area_is_not_left_behind_there() {
        use crate::outfits::tests::placed_ref;
        let (inside, elsewhere) = (FormId(0x100), FormId(0x200));
        let (can, npc) = (FormId(0x501), FormId(0x502));
        let mut refs = fnv_sim::RefTable::default();
        for (id, sig) in [(can, *b"REFR"), (npc, *b"ACHR")] {
            refs.refs.insert(id, fnv_sim::refs::PlacedRef { cell: Some(inside), ..placed_ref(id.0, sig) });
        }
        let forms: &'static fnv_sim::FormStore = Box::leak(Box::default());
        let mut world = fnv_sim::World::new(forms, Box::leak(Box::new(refs)), fnv_sim::SimConfig::default());
        let (there, away) = (Place::Interior(inside.0), Place::Interior(elsewhere.0));
        let mut shadow = Shadow::default();
        world.get(can).expect("placed").cell = Some(elsewhere);
        assert!(!in_area(&world, can, there, [0.0; 3]) && left_behind(&world, &shadow, can, there, [0.0; 3]), "where the data files put it");
        assert!(!left_behind(&world, &shadow, can, away, [0.0; 3]), "never there for a guest elsewhere");
        assert!(!left_behind(&world, &shadow, npc, there, [0.0; 3]), "an actor is where its poses say");
        // Sent once with its new place: it is not there for that guest any more.
        let at = |cell: FormId| Value::Place { cell: cell.0, pos: [0.0; 3], rot: [0.0; 3], scale: 0.0 };
        assert!(shadow.take(can.0, &at(elsewhere)));
        assert!(!left_behind(&world, &shadow, can, there, [0.0; 3]));
        // A thing made here, told where it was before.
        let made = FormId(FormId::FIRST_DYNAMIC.0 + 1);
        assert!(!left_behind(&world, &shadow, made, there, [0.0; 3]), "never told of it");
        assert!(shadow.take(made.0, &at(inside)));
        assert!(left_behind(&world, &shadow, made, there, [0.0; 3]));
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
