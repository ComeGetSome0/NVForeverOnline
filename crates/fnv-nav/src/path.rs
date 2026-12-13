//! Paths over the nav graph: A* across triangles (through edges, cell seams and doors),
//! then the funnel algorithm per space to pull the corridor of triangles tight into a
//! polyline that keeps a clearance from the walkable area's outline.
//!
//! How the original game chooses paths is not known; costs and clearances here are
//! engine choices (docs/design/navmesh.md §3), not game rules.

use crate::graph::{area2, DoorEdge, EdgeKind, NavGraph, Space, NONE};
use crate::record::tri_flags;
use serde::Serialize;
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};

/// Path searches ([`NavGraph::find_path`]) since [`probe::enable`], for attributing
/// their cost (diagnostics only: never read by the searches; a reader takes differences
/// between two reads). Nothing is counted until it is enabled.
/// The triangles a path's leg may expand unless told another number
/// ([`PathParams::max_expanded`]): the game's own default.
pub const SEARCH_CAP: usize = 400_000;

/// The cap [`PathParams::default`] takes ([`set_search_cap`]).
static DEFAULT_CAP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(SEARCH_CAP);

/// A lower cap for every path asked from now on with the default parameters: an online
/// server, whose navmesh spans every player's area, where a search that finds no way
/// expanded most of it (P8's profile with 50 players apart: 20-30 ms a search, 75-85 % of
/// the frame) [design].
pub fn set_search_cap(cap: usize) {
    DEFAULT_CAP.store(cap.max(1), std::sync::atomic::Ordering::Relaxed);
}

/// How long a search that found no way is remembered, milliseconds; 0 (the default):
/// never ([`set_failure_memory`]).
static FAILURE_MEMORY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Remember for `seconds` each search that found no way (no route, or the cap reached),
/// in every graph built from now on ([`NavGraph::set_failure_memory`] for one graph):
/// the same search asked again within that time (the same start and goal triangles, the
/// same parameters, the graph unchanged) gets the same answer at once. For an online
/// server, where the actors that cannot reach a player ask again and again (the profile
/// of 50 players apart, 2026-12-02: 97 % of the time in path searches went to failures
/// of a search that had failed less than 5 s before) [design]. Any change to the graph
/// (a door locked or unlocked, enabled or disabled, a navmesh switched, an obstacle)
/// forgets every failure. 0 turns it off; solo games leave it off.
pub fn set_failure_memory(seconds: f32) {
    let ms = if seconds.is_finite() && seconds > 0.0 { (seconds * 1000.0) as u64 } else { 0 };
    FAILURE_MEMORY_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

/// [`set_failure_memory`]'s time, when on.
fn failure_memory() -> Option<std::time::Duration> {
    let ms = FAILURE_MEMORY_MS.load(std::sync::atomic::Ordering::Relaxed);
    (ms > 0).then(|| std::time::Duration::from_millis(ms))
}

/// A search remembered by [`Failures`]: start and goal triangles, [`fingerprint`].
type FailureKey = (u32, u32, u64);

/// The searches that found no way lately ([`set_failure_memory`]), each with its answer
/// and until when it holds.
#[derive(Debug)]
pub(crate) struct Failures {
    /// How long a failure holds; `None`: none is remembered.
    keep: Option<std::time::Duration>,
    map: HashMap<FailureKey, (std::time::Instant, PathError)>,
}

impl Default for Failures {
    fn default() -> Self {
        Failures { keep: failure_memory(), map: HashMap::new() }
    }
}

impl Failures {
    /// The answer of a failure of `key` still held.
    fn recall(&mut self, key: FailureKey) -> Option<PathError> {
        let (until, e) = self.map.get(&key)?;
        if std::time::Instant::now() < *until {
            Some(e.clone())
        } else {
            self.map.remove(&key);
            None
        }
    }

    /// Hold `e`, a search's failure. Only a search's own failures (no route, the cap
    /// reached) are held: not a missing triangle, which costs nothing.
    fn note(&mut self, key: FailureKey, e: &PathError) {
        let Some(keep) = self.keep else { return };
        if !matches!(e, PathError::Unreachable { .. } | PathError::TooFar { .. }) {
            return;
        }
        let now = std::time::Instant::now();
        if self.map.len() >= 4096 {
            self.map.retain(|_, (until, _)| now < *until);
        }
        self.map.insert(key, (now + keep, e.clone()));
    }

    /// The graph changed: no failure holds.
    pub(crate) fn forget(&mut self) {
        self.map.clear();
    }
}

/// Every parameter a search reads, as one number ([`Failures`]' key).
fn fingerprint(p: &PathParams) -> u64 {
    use std::hash::{Hash, Hasher};
    // Every field named, so a new one cannot be left out unseen.
    let PathParams {
        radius,
        large,
        doors,
        ledges,
        safe_drop_max,
        ledge_rise_max,
        preferred_cost,
        water_cost,
        avoid,
        avoid_cost,
        water,
        door_cost,
        max_expanded,
        open_locked,
        max_slope_deg,
        keys,
        owned_doors,
        open_doors,
        opens_doors,
        refused_doors,
        through_disabled,
        through_minimal_use,
    } = p;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in [radius, ledge_rise_max, preferred_cost, water_cost, avoid_cost, door_cost] {
        f.to_bits().hash(&mut h);
    }
    for f in [safe_drop_max, max_slope_deg] {
        f.map(f32::to_bits).hash(&mut h);
    }
    for (at, r) in avoid {
        at.map(f32::to_bits).hash(&mut h);
        r.to_bits().hash(&mut h);
    }
    (large, doors, ledges, water, open_locked, opens_doors, through_disabled, through_minimal_use).hash(&mut h);
    (max_expanded, keys, owned_doors, open_doors, refused_doors).hash(&mut h);
    h.finish()
}

pub mod probe {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    use std::sync::Mutex;
    use std::time::Instant;

    static ON: AtomicBool = AtomicBool::new(false);
    static SEARCHES: AtomicU64 = AtomicU64::new(0);
    static FOUND: AtomicU64 = AtomicU64::new(0);
    static UNREACHABLE: AtomicU64 = AtomicU64::new(0);
    static TOO_FAR: AtomicU64 = AtomicU64::new(0);
    static NO_TRIANGLE: AtomicU64 = AtomicU64::new(0);
    static EXPANDED: AtomicU64 = AtomicU64::new(0);
    static NANOS: AtomicU64 = AtomicU64::new(0);
    static FAIL_NANOS: AtomicU64 = AtomicU64::new(0);
    static DIAG: AtomicU64 = AtomicU64::new(0);
    static DIAG_NANOS: AtomicU64 = AtomicU64::new(0);
    static REPEATS: AtomicU64 = AtomicU64::new(0);
    static REPEAT_NANOS: AtomicU64 = AtomicU64::new(0);
    static REMEMBERED: AtomicU64 = AtomicU64::new(0);
    /// A search's key for telling a repeated failure: its start and goal triangles, the
    /// clearance radius and the switches that most change a search.
    type Key = (u32, u32, u32, u8);
    /// The failures of the last [`REPEAT_SECONDS`] by key.
    static RECENT: Mutex<Option<HashMap<Key, Instant>>> = Mutex::new(None);
    /// A failure asked again within this many seconds is a repeat.
    const REPEAT_SECONDS: f32 = 5.0;

    thread_local! {
        /// This thread's search under way: its key once it is snapped onto the navmesh.
        static PAIR: Cell<Option<Key>> = const { Cell::new(None) };
        /// Inside a search made only to explain a failure ([`diagnostic`]).
        static IN_DIAG: Cell<bool> = const { Cell::new(false) };
    }

    fn on() -> bool {
        ON.load(Relaxed)
    }

    /// The triangles a search was snapped to.
    pub(crate) fn pair(start: u32, goal: u32, p: &super::PathParams) {
        if on() {
            let bits = (p.large as u8) | (p.opens_doors as u8) << 1 | (p.water as u8) << 2 | (p.doors as u8) << 3 | (p.ledges as u8) << 4;
            PAIR.with(|c| c.set(Some((start, goal, p.radius.to_bits(), bits))));
        }
    }

    /// A search starts: its clock, when counting.
    pub(crate) fn begin() -> Option<Instant> {
        on().then(|| {
            PAIR.with(|c| c.set(None));
            Instant::now()
        })
    }

    /// A search ended (`started` from [`begin`]).
    pub(crate) fn searched(started: Option<Instant>, found: &Result<super::Path, super::PathError>) {
        let Some(t0) = started else { return };
        let nanos = t0.elapsed().as_nanos() as u64;
        SEARCHES.fetch_add(1, Relaxed);
        NANOS.fetch_add(nanos, Relaxed);
        if IN_DIAG.with(Cell::get) {
            DIAG.fetch_add(1, Relaxed);
            DIAG_NANOS.fetch_add(nanos, Relaxed);
        }
        let expanded = match found {
            Ok(p) => {
                FOUND.fetch_add(1, Relaxed);
                p.expanded
            }
            Err(e) => {
                FAIL_NANOS.fetch_add(nanos, Relaxed);
                match e {
                    super::PathError::Unreachable { expanded } => {
                        UNREACHABLE.fetch_add(1, Relaxed);
                        *expanded
                    }
                    super::PathError::TooFar { expanded } => {
                        TOO_FAR.fetch_add(1, Relaxed);
                        *expanded
                    }
                    super::PathError::NoTriangle { .. } => {
                        NO_TRIANGLE.fetch_add(1, Relaxed);
                        0
                    }
                }
            }
        };
        EXPANDED.fetch_add(expanded as u64, Relaxed);
        if found.is_ok() {
            return;
        }
        let Some(key) = PAIR.with(Cell::get) else { return };
        let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        let map = recent.get_or_insert_with(HashMap::new);
        let now = Instant::now();
        if map.get(&key).is_some_and(|t| now.duration_since(*t).as_secs_f32() < REPEAT_SECONDS) {
            REPEATS.fetch_add(1, Relaxed);
            REPEAT_NANOS.fetch_add(nanos, Relaxed);
        }
        map.insert(key, now);
        if map.len() > 4096 {
            map.retain(|_, t| now.duration_since(*t).as_secs_f32() < REPEAT_SECONDS);
        }
    }

    /// A search answered by a failure remembered (`set_failure_memory`).
    pub(crate) fn remembered() {
        if on() {
            REMEMBERED.fetch_add(1, Relaxed);
        }
    }

    /// Runs `f`, a search made only to explain a failure: counted apart as well.
    pub(crate) fn diagnostic<T>(f: impl FnOnce() -> T) -> T {
        let was = IN_DIAG.with(|c| c.replace(true));
        let out = f();
        IN_DIAG.with(|c| c.set(was));
        out
    }

    /// Count from now on (the engine's `NVF_PLAY_TEST_PROFILE_COUNTS`).
    pub fn enable() {
        ON.store(true, Relaxed);
    }

    /// (searches, searches that found a path) so far.
    pub fn searches() -> (u64, u64) {
        (SEARCHES.load(Relaxed), FOUND.load(Relaxed))
    }

    /// The searches so far by outcome, with their time.
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct Counts {
        pub searches: u64,
        pub found: u64,
        pub unreachable: u64,
        pub too_far: u64,
        pub no_triangle: u64,
        /// Triangles expanded, every search.
        pub expanded: u64,
        pub nanos: u64,
        /// The time of the searches that found no path.
        pub fail_nanos: u64,
        /// Searches made only to explain a failure, and their time.
        pub diag: u64,
        pub diag_nanos: u64,
        /// Failures with the key of a failure less than [`REPEAT_SECONDS`] before, and
        /// their time.
        pub repeats: u64,
        pub repeat_nanos: u64,
        /// Searches answered by a failure remembered (`set_failure_memory`).
        pub remembered: u64,
    }

    impl Counts {
        /// `self` less `before`.
        pub fn since(&self, before: &Counts) -> Counts {
            let d = |a: u64, b: u64| a.saturating_sub(b);
            Counts {
                searches: d(self.searches, before.searches),
                found: d(self.found, before.found),
                unreachable: d(self.unreachable, before.unreachable),
                too_far: d(self.too_far, before.too_far),
                no_triangle: d(self.no_triangle, before.no_triangle),
                expanded: d(self.expanded, before.expanded),
                nanos: d(self.nanos, before.nanos),
                fail_nanos: d(self.fail_nanos, before.fail_nanos),
                diag: d(self.diag, before.diag),
                diag_nanos: d(self.diag_nanos, before.diag_nanos),
                repeats: d(self.repeats, before.repeats),
                repeat_nanos: d(self.repeat_nanos, before.repeat_nanos),
                remembered: d(self.remembered, before.remembered),
            }
        }
    }

    /// [`Counts`] so far.
    pub fn counts() -> Counts {
        let l = |a: &AtomicU64| a.load(Relaxed);
        Counts {
            searches: l(&SEARCHES),
            found: l(&FOUND),
            unreachable: l(&UNREACHABLE),
            too_far: l(&TOO_FAR),
            no_triangle: l(&NO_TRIANGLE),
            expanded: l(&EXPANDED),
            nanos: l(&NANOS),
            fail_nanos: l(&FAIL_NANOS),
            diag: l(&DIAG),
            diag_nanos: l(&DIAG_NANOS),
            repeats: l(&REPEATS),
            repeat_nanos: l(&REPEAT_NANOS),
            remembered: l(&REMEMBERED),
        }
    }
}

/// What a path may use and what it costs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PathParams {
    /// Clearance kept from the walkable area's outline, game units (about the actor's
    /// radius).
    pub radius: f32,
    /// A large creature: triangles flagged "No Large Creatures" are closed.
    pub large: bool,
    /// Whether doors may be used (paths between spaces).
    pub doors: bool,
    /// Whether ledge links may be used (drops down and climbs up a ledge).
    pub ledges: bool,
    /// Additional downward ledge links allowed after ordinary routing fails, up to this
    /// takeoff-to-landing height [design, #2532]. `None` preserves the navigation default.
    pub safe_drop_max: Option<f32>,
    /// The highest ledge-up link used, game units from the middle of its edge to the
    /// landing triangle's centre: what the actor's jump reaches
    /// ([`crate::jump::LEDGE_RISE_MAX`]).
    pub ledge_rise_max: f32,
    /// Cost per unit across triangles flagged "Preferred", relative to 1 elsewhere.
    pub preferred_cost: f32,
    /// Cost per unit across water triangles.
    pub water_cost: f32,
    /// Places to keep away from (centre, radius; radiated ground for an actor that avoids
    /// radiation): a triangle whose centre lies in one costs [`PathParams::avoid_cost`]
    /// times as much.
    pub avoid: Vec<([f32; 3], f32)>,
    pub avoid_cost: f32,
    /// Whether water triangles may be used at all: a creature without the Swims flag
    /// "will avoid using water triangles" [documented: GECK wiki Navmesh Creation
    /// Workflow], so they are closed to it.
    pub water: bool,
    /// Fixed cost of using a door, in units of distance.
    pub door_cost: f32,
    /// A* gives up after expanding this many triangles (per leg).
    pub max_expanded: usize,
    /// Locked doors may be used (the actor can open them).
    pub open_locked: bool,
    /// Triangles steeper than this (degrees) are closed: for a mover that cannot climb
    /// what the navmesh calls walkable. `None`: every navmesh triangle is walkable.
    pub max_slope_deg: Option<f32>,
    /// Keys the actor carries: locked doors these open may be used.
    pub keys: Vec<u32>,
    /// Locked doors the actor owns (its base or a faction it is in): these may be used
    /// as if it carried their key.
    pub owned_doors: Vec<u32>,
    /// [hypothesis, #2716] Doors that open in place known to stand open: these do not
    /// refuse triangles, even while locked. [design / NavGraph::square_approach]
    /// A path that starts (or turns) within
    /// the approach to one goes straight on through it instead of backing off to the stop
    /// in front of it ([`NavGraph::square_approach`]).
    pub open_doors: Vec<u32>,
    /// Whether the actor opens doors. One that does not (a creature flagged "Can't Open
    /// Doors") uses no teleport door; doors that open in place are left to how it is
    /// walked (docs/spec-notes/packages.md §7.1).
    pub opens_doors: bool,
    /// Doors whose script did not let this actor through when it last tried (a door's
    /// OnActivate block that called no `Activate` for it): closed to its paths as a
    /// locked door without the key is (`fnv_game::npc_doors`).
    pub refused_doors: Vec<u32>,
    /// Load doors not in the world now ([`NavGraph::disabled_doors`]) may be used: only
    /// for asking whether two places are joined by doors at all
    /// ([`NavGraph::joined_by_doors`]), never for a walk.
    pub through_disabled: bool,
    /// Minimal Use doors ([`NavGraph::minimal_use_doors`]) may be used. Off, the door route
    /// leaves them out; [`NavGraph::door_route`] and [`NavGraph::find_path`] ask again with
    /// it on when there is no way without them: an actor uses such a door only when no
    /// other way leads there [documented: GECK wiki, Door, "keeps NPCs from using the door
    /// as a shortcut"; hypothesis: a way without them is taken however long, and one through
    /// them is costed as any other].
    pub through_minimal_use: bool,
}

impl Default for PathParams {
    fn default() -> Self {
        PathParams {
            radius: 24.0,
            large: false,
            doors: true,
            ledges: false,
            safe_drop_max: None,
            ledge_rise_max: crate::jump::LEDGE_RISE_MAX,
            preferred_cost: 0.85,
            water_cost: 3.0,
            avoid: Vec::new(),
            avoid_cost: 1.0,
            water: true,
            door_cost: 256.0,
            max_expanded: DEFAULT_CAP.load(std::sync::atomic::Ordering::Relaxed),
            open_locked: false,
            max_slope_deg: None,
            keys: Vec::new(),
            owned_doors: Vec::new(),
            open_doors: Vec::new(),
            opens_doors: true,
            refused_doors: Vec::new(),
            through_disabled: false,
            through_minimal_use: false,
        }
    }
}

/// A position in a space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Place {
    pub space: Space,
    pub pos: [f32; 3],
}

/// The part of a path within one space.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Leg {
    pub space: Space,
    /// Corners of the polyline, from the leg's start to its end.
    pub points: Vec<[f32; 3]>,
    /// The triangles the leg crosses, in order.
    pub corridor: Vec<u32>,
    /// The door that ends the leg (the next leg starts at its arrival), if any.
    pub door: Option<DoorEdge>,
    /// Doors that open in place on the way, in order: where the actor stops to open each
    /// ([`NavGraph::door_stops`]).
    pub door_stops: Vec<DoorStop>,
    /// Ledge links crossed on the way, in order: the actor takes off at one point and
    /// lands at the next (`crate::jump`).
    pub hops: Vec<LedgeHop>,
}

/// A ledge link a leg crosses: from [`Leg::points`]`[point]`, on the top edge (a drop)
/// or below it (a climb), to `points[point + 1]` on the triangle the link names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LedgeHop {
    pub point: usize,
    /// A ledge-up link (a climb) rather than a ledge-down one (a drop).
    pub up: bool,
}

/// A stop in front of a door that opens in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DoorStop {
    /// The door reference.
    pub door: u32,
    /// The point of the leg where the actor stops (an index into [`Leg::points`]).
    pub point: usize,
}

/// A path: one leg per space visited.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Path {
    pub legs: Vec<Leg>,
    /// Polyline length summed over the legs, game units.
    pub length: f32,
    /// Triangles A* expanded.
    pub expanded: usize,
    /// How far the start and the goal were moved to put them on the navmesh (3D
    /// distance); callers decide whether a far snap means the goal is not really reached.
    pub start_snap: f32,
    pub goal_snap: f32,
}

impl Path {
    pub fn end(&self) -> Option<[f32; 3]> {
        self.legs.last().and_then(|l| l.points.last().copied())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum PathError {
    /// No usable triangle near the start or the goal.
    NoTriangle { which: &'static str, at: [f32; 3] },
    /// The goal cannot be reached from the start (searched everything reachable).
    Unreachable { expanded: usize },
    /// The search stopped at `max_expanded`.
    TooFar { expanded: usize },
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            PathError::NoTriangle { which, at } => write!(f, "no navmesh triangle near the {which} ({:.0}, {:.0}, {:.0})", at[0], at[1], at[2]),
            PathError::Unreachable { expanded } => write!(f, "the goal cannot be reached ({expanded} triangles searched)"),
            PathError::TooFar { expanded } => write!(f, "search limit reached after {expanded} triangles"),
        }
    }
}

impl std::error::Error for PathError {}

/// How far from a point a path start or goal may be snapped onto the navmesh.
pub const SNAP_RADIUS: f32 = 512.0;

/// A* expands this many triangles before the first, cheap backwards search: a goal on a
/// small island is decided long before the search spends its 10,000 expansions.
const REVERSE_PRE_AFTER: usize = 512;
/// The most triangles that first backwards search visits; small islands are smaller.
const REVERSE_PRE_CAP: usize = 64;
/// A* expands this many triangles before the second backwards search, for larger enclosed
/// pockets. The check costs about 0.5 ms at its cap, which is why it waits this long
/// (measured: long reachable paths in the battle scenes expand 4,000 to 6,000 triangles,
/// so they are not touched).
const REVERSE_CHECK_AFTER: usize = 10_000;
/// The most triangles that second backwards search visits before it gives up and A* goes on.
const REVERSE_CHECK_CAP: usize = 4_096;

/// How far a point may be above or below a triangle's surface and still be on it, for
/// straight-line walks ([`NavGraph::walkable_line`]): less than the gap between levels
/// stacked over each other, which is over 40 units almost everywhere in FalloutNV.esm
/// [observed] (docs/spec-notes/navmesh.md §4b) [engine choice].
pub const LEVEL_GAP: f32 = 40.0;

#[derive(Clone, Copy)]
enum Via {
    Start,
    Edge(u32, u8),
    Door(u32, usize),
}

#[derive(Clone, Copy)]
struct Node {
    g: f32,
    via: Via,
    /// Where the path enters the triangle (estimate used for costs).
    at: [f32; 3],
    closed: bool,
}

/// [`NavGraph::search`]'s nodes by triangle: arrays as long as the graph's triangles,
/// kept between searches on each thread, a node counting only when its stamp is the
/// search's own. In place of a map from triangle to node, whose hashing was most of a
/// search's time on an online server's navmesh (P8's profile: path searches 36 of the
/// AI's 49 ms a frame with 50 players apart) [design]. The search itself is unchanged:
/// the same nodes in the same order, so the same paths.
#[derive(Default)]
struct Scratch {
    stamp: Vec<u32>,
    now: u32,
    nodes: Vec<Node>,
}

impl Scratch {
    /// A new search over `tris` triangles: every node forgotten.
    fn begin(&mut self, tris: usize) {
        if self.stamp.len() < tris {
            self.stamp.resize(tris, 0);
            self.nodes.resize(tris, Node { g: 0.0, via: Via::Start, at: [0.0; 3], closed: false });
        }
        self.now = self.now.wrapping_add(1);
        if self.now == 0 {
            self.stamp.fill(0);
            self.now = 1;
        }
    }

    fn get(&self, t: u32) -> Option<&Node> {
        (self.stamp[t as usize] == self.now).then(|| &self.nodes[t as usize])
    }

    fn insert(&mut self, t: u32, n: Node) {
        self.stamp[t as usize] = self.now;
        self.nodes[t as usize] = n;
    }

    fn close(&mut self, t: u32) {
        self.nodes[t as usize].closed = true;
    }
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

/// A float with a total order (for heaps).
#[derive(PartialEq, Clone, Copy)]
struct OrdF(f32);
impl Eq for OrdF {}
impl PartialOrd for OrdF {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for OrdF {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// Short weighted routes can finish before a reverse walk of a large connected area
/// graph pays for itself. Once this many candidate doors have been checked, prune
/// further expansions with directed reachability [design, #5400].
const REVERSE_DOOR_CHECK_AFTER: usize = 1024;

/// A door in the door search (triangle, index), or `None` for the goal.
type DoorKey = Option<(u32, usize)>;

#[derive(PartialEq)]
struct Open(f32, u32);
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> Ordering {
        // Min-heap on f, ties by triangle for determinism.
        o.0.total_cmp(&self.0).then_with(|| o.1.cmp(&self.1))
    }
}

fn lerp(a: [f32; 3], b: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s, a[2] + (b[2] - a[2]) * s]
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// A leg being assembled from its pieces ([`NavGraph::legs_of`]).
#[derive(Default)]
struct LegBuild {
    points: Vec<[f32; 3]>,
    corridor: Vec<u32>,
    stops: Vec<DoorStop>,
    hops: Vec<LedgeHop>,
}

/// Where a piece of a leg starts: the point, its triangle, and the index in the leg's
/// corridor of the piece's first triangle.
struct Piece {
    start: [f32; 3],
    start_tri: u32,
    first: usize,
}

impl NavGraph {
    /// Whether a path may step from triangle `t` over edge `e`.
    fn passable(&self, t: u32, e: usize, p: &PathParams) -> Option<u32> {
        self.passable_for_path(t, e, p, &[])
    }

    // [design, #2716] Only the original path endpoints can bypass coarse door tagging;
    // all other passability checks, including raycasts, retain the ordinary refusal.
    fn passable_for_path(&self, t: u32, e: usize, p: &PathParams, door_endpoints: &[u32]) -> Option<u32> {
        let tri = &self.tris[t as usize];
        let n = tri.next[e];
        if n == NONE || !self.usable(n) {
            return None;
        }
        match tri.kind[e] {
            EdgeKind::Internal | EdgeKind::Portal => {}
            EdgeKind::LedgeDown if p.ledges || p.safe_drop_max.is_some_and(|max| {
                let (off, land) = self.ledge_ends(t, e, p.radius);
                off[2] - land[2] <= max
            }) => {}
            EdgeKind::LedgeUp if p.ledges && self.ledge_rise(t, e) <= p.ledge_rise_max => {}
            _ => return None,
        }
        if p.large && self.tris[n as usize].has(tri_flags::NO_LARGE_CREATURES) {
            return None;
        }
        if !p.water && self.tris[n as usize].has(tri_flags::WATER) {
            return None;
        }
        if p.max_slope_deg.is_some_and(|m| self.up[n as usize] < m.to_radians().cos() - 1e-4) {
            return None;
        }
        // [design, #2716] Passing triangles stay closed; an endpoint beside the door
        // can use its own overlapping triangle (checked by door_endpoint_open).
        if !door_endpoints.contains(&n) && !self.door_tri_open(n, p) {
            return None;
        }
        Some(n)
    }

    /// How far a ledge link (edge `e` of `t`) rises: from the middle of the edge to the
    /// centre of the triangle beyond (negative for a drop), as navmesh.md §3 measures.
    pub fn ledge_rise(&self, t: u32, e: usize) -> f32 {
        let (l, r) = self.portal(t, e);
        self.centre(self.tris[t as usize].next[e])[2] - (l[2] + r[2]) / 2.0
    }

    /// Where an actor crossing ledge link `e` of `t` takes off and lands: the middle of
    /// the edge (kept `radius` from its outline ends), and the point of the triangle
    /// beyond nearest to it seen from above, moved `radius` towards that triangle's
    /// centre [design].
    pub fn ledge_ends(&self, t: u32, e: usize, radius: f32) -> ([f32; 3], [f32; 3]) {
        let (l, r) = self.shrunk_portal(t, e, radius);
        let off = lerp(l, r, 0.5);
        let n = self.tris[t as usize].next[e];
        let c = self.centre(n);
        let near = self.nearest_on_tri_xy(n, off);
        let d = (c[0] - near[0]).hypot(c[1] - near[1]);
        let s = if d > 1e-4 { (radius / d).min(1.0) } else { 0.0 };
        let (x, y) = (near[0] + (c[0] - near[0]) * s, near[1] + (c[1] - near[1]) * s);
        (off, [x, y, self.height_on(n, x, y)])
    }

    /// The point of triangle `t` nearest to `p` seen from above (its height on the plane).
    fn nearest_on_tri_xy(&self, t: u32, p: [f32; 3]) -> [f32; 3] {
        if self.contains_xy(t, p[0], p[1]) {
            return [p[0], p[1], self.height_on(t, p[0], p[1])];
        }
        let c = self.corners(t);
        let mut best = (f32::MAX, c[0]);
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let s = if len2 > 1e-8 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let q = lerp(a, b, s);
            let d = (q[0] - p[0]).hypot(q[1] - p[1]);
            if d < best.0 {
                best = (d, q);
            }
        }
        best.1
    }

    fn cost_factor(&self, t: u32, p: &PathParams) -> f32 {
        let tri = &self.tris[t as usize];
        let base = if tri.has(tri_flags::WATER) {
            p.water_cost
        } else if tri.has(tri_flags::PREFERRED) {
            p.preferred_cost
        } else {
            1.0
        };
        if p.avoid.is_empty() {
            return base;
        }
        let c = self.centre(t);
        let inside = p.avoid.iter().any(|(at, r)| (0..3).map(|i| (at[i] - c[i]).powi(2)).sum::<f32>() <= r * r);
        if inside {
            base * p.avoid_cost
        } else {
            base
        }
    }

    /// Whether a path may go through door `d`: the door is in the world
    /// ([`NavGraph::disabled_doors`]: a disabled door is not there to use [hypothesis: the
    /// original's actors do not walk through a disabled load door; issue #2566]), its
    /// arrival is usable and the door is not locked, or the traveller holds its key or
    /// owns it, or may open locks. A Minimal Use door only with
    /// [`PathParams::through_minimal_use`].
    pub fn door_open(&self, d: &DoorEdge, p: &PathParams) -> bool {
        if (self.disabled_doors.contains(&d.door) && !p.through_disabled)
            || (self.minimal_use_doors.contains(&d.door) && !p.through_minimal_use)
            || !self.usable(d.to)
            || !p.opens_doors
            || p.refused_doors.contains(&d.door)
        {
            return false;
        }
        match self.door_locks.get(&d.door) {
            None => true,
            Some(_) if p.open_locked || p.owned_doors.contains(&d.door) => true,
            Some(l) => l.key.is_some_and(|k| p.keys.contains(&k)),
        }
    }

    /// The doors to go through, in order, to get from `from` to `to`: empty when both are
    /// in the same walkable area. A search over walkable areas joined by doors, costed by
    /// straight lines between doors; it answers "can this actor get there?" (through any
    /// number of interiors and worldspaces) without searching triangles. `Unreachable`
    /// when no chain of open doors joins the two areas.
    pub fn door_route(&self, from: Place, to: Place, p: &PathParams) -> Result<Vec<DoorEdge>, PathError> {
        match self.door_route_once(from, to, p) {
            Err(PathError::Unreachable { .. }) if self.minimal_use_fallback(p) => self.door_route_once(from, to, &PathParams { through_minimal_use: true, ..p.clone() }),
            found => found,
        }
    }

    /// Whether a search with `p` that found no way is to be asked again through the Minimal
    /// Use doors ([`PathParams::through_minimal_use`]).
    fn minimal_use_fallback(&self, p: &PathParams) -> bool {
        !p.through_minimal_use && !self.minimal_use_doors.is_empty()
    }

    fn door_route_once(&self, from: Place, to: Place, p: &PathParams) -> Result<Vec<DoorEdge>, PathError> {
        let (start, s_at) = self.nearest(from.space, from.pos, SNAP_RADIUS).ok_or(PathError::NoTriangle { which: "start", at: from.pos })?;
        let (goal, g_at) = self.nearest(to.space, to.pos, SNAP_RADIUS).ok_or(PathError::NoTriangle { which: "goal", at: to.pos })?;
        let route = self.route_between(start, s_at, goal, g_at, p, &[]).ok_or(PathError::Unreachable { expanded: 0 })?;
        Ok(route.iter().map(|&(f, i)| self.doors[&f][i]).collect())
    }

    /// Whether `to` can be reached from `from` ([`NavGraph::door_route`]).
    pub fn can_reach(&self, from: Place, to: Place, p: &PathParams) -> bool {
        self.door_route(from, to, p).is_ok()
    }

    /// Whether any chain of load doors joins the walkable areas of `from` and `to`,
    /// every door counted, locked or disabled (a script's state of the moment), for an
    /// actor that opens doors: `Some(false)` when the data gives no door between them at
    /// all (two navmesh islands of one cell, a holding cell no door leads to; the AI puts
    /// its actors out of sight at such a place instead, packages.md §11), `None` when
    /// either place has no navmesh near it.
    pub fn joined_by_doors(&self, from: Place, to: Place) -> Option<bool> {
        let any = PathParams { open_locked: true, through_disabled: true, through_minimal_use: true, ..PathParams::default() };
        match self.door_route(from, to, &any) {
            Ok(_) => Some(true),
            Err(PathError::NoTriangle { .. }) => None,
            Err(_) => Some(false),
        }
    }

    /// For a way `p` finds none of: the doors that close it. A path is looked for with
    /// every door open (locked ones, those that open in place, those whose script refused
    /// the actor; not doors that are not in the world), and the doors on it that `p`
    /// keeps closed are returned, in the order met. `None` when there is no way even so
    /// (no navmesh, no chain of doors, ...): no door is to blame. For telling an
    /// unreachable place apart in the logs (#2405: "0 triangles searched" read as no
    /// door at all, while a locked door in the same room closed the way).
    pub fn doors_closing(&self, from: Place, to: Place, p: &PathParams) -> Option<Vec<u32>> {
        // A Minimal Use door closes no way: a path takes one when it has to.
        let p = &PathParams { through_minimal_use: true, ..p.clone() };
        let all = PathParams {
            open_locked: true,
            through_minimal_use: true,
            opens_doors: true,
            refused_doors: Vec::new(),
            open_doors: self.in_place.keys().copied().collect(),
            ..p.clone()
        };
        let path = probe::diagnostic(|| self.find_path(from, to, &all)).ok()?;
        let mut out: Vec<u32> = Vec::new();
        for l in &path.legs {
            for s in &l.door_stops {
                if !self.in_place_door_open(s.door, p) && !out.contains(&s.door) {
                    out.push(s.door);
                }
            }
            if let Some(d) = l.door.filter(|d| !self.door_open(d, p) && !out.contains(&d.door)) {
                out.push(d.door);
            }
        }
        // None with a stop: one the corridor crosses beside the polyline (no stop) closed
        // it, refusing the triangles it stands on.
        if out.is_empty() {
            for d in path.legs.iter().flat_map(|l| &l.corridor).filter_map(|t| self.door_tris.get(t)).flatten() {
                if !self.in_place_door_open(*d, p) && !out.contains(d) {
                    out.push(*d);
                }
            }
        }
        Some(out)
    }

    /// Eligible outgoing doors for areas that can reach `goal`. Traverse the directed
    /// area graph backwards so a branch that cannot lead to the goal never enters
    /// the weighted door search.
    fn doors_towards_area(&self, goal: u32, p: &PathParams, excluded: &[(u32, usize)]) -> HashMap<u32, Vec<(u32, usize)>> {
        let mut outgoing: HashMap<_, Vec<_>> = HashMap::new();
        let mut reachable = HashSet::from([goal]);
        let mut pending = std::collections::VecDeque::from([goal]);
        while let Some(area) = pending.pop_front() {
            for &(f, i) in self.incoming_doors_by_area.get(&area).map_or(&[][..], Vec::as_slice) {
                let from = self.area[f as usize];
                if from == NONE || excluded.contains(&(f, i)) || !self.door_open(&self.doors[&f][i], p) {
                    continue;
                }
                outgoing.entry(from).or_default().push((f, i));
                if reachable.insert(from) {
                    pending.push_back(from);
                }
            }
        }
        outgoing
    }

    /// Doors (triangle, index) from the area of `start` to the area of `goal`, leaving
    /// out `excluded`; `Some(vec![])` within one area.
    fn route_between(&self, start: u32, s_at: [f32; 3], goal: u32, g_at: [f32; 3], p: &PathParams, excluded: &[(u32, usize)]) -> Option<Vec<(u32, usize)>> {
        let (a_s, a_g) = (self.area[start as usize], self.area[goal as usize]);
        if a_s == NONE || a_g == NONE {
            return None;
        }
        if a_s == a_g {
            return Some(Vec::new());
        }
        if !p.doors || !p.opens_doors || !self.incoming_doors_by_area.contains_key(&a_g) {
            return None;
        }

        // Dijkstra over doors; the goal is the node `None`.
        let mut best: HashMap<DoorKey, (f32, DoorKey)> = HashMap::new();
        let mut heap: BinaryHeap<(Reverse<OrdF>, DoorKey)> = BinaryHeap::new();
        let mut expanded_from: HashMap<_, f32> = HashMap::new();
        let mut outgoing = None;
        let mut door_checks = 0;
        let mut leave = |area: u32, at: [f32; 3], g: f32, prev: DoorKey, best: &mut HashMap<DoorKey, (f32, DoorKey)>, heap: &mut BinaryHeap<(Reverse<OrdF>, DoorKey)>| {
            // With a nonnegative door cost, any route through another door pays
            // at least this much. Keep the already-found goal and its predecessor.
            if p.door_cost >= 0.0 && best.get(&None).is_some_and(|b| g + p.door_cost > b.0) {
                return true;
            }
            // Doors that arrive at the same spot have identical onward walking costs.
            // At equal or greater cost, a repeated expansion cannot improve any door.
            let cheapest = expanded_from.entry((area, at.map(f32::to_bits))).or_insert(f32::INFINITY);
            if cheapest.is_finite() && *cheapest <= g {
                return true;
            }
            *cheapest = g;
            if outgoing.is_none() && door_checks >= REVERSE_DOOR_CHECK_AFTER {
                let viable = self.doors_towards_area(a_g, p, excluded);
                if !viable.contains_key(&a_s) {
                    return false;
                }
                outgoing = Some(viable);
            }
            let doors = outgoing.as_ref().unwrap_or(&self.area_doors).get(&area).map_or(&[][..], Vec::as_slice);
            door_checks += doors.len();
            for &(f, i) in doors {
                if outgoing.is_none() && (excluded.contains(&(f, i)) || !self.door_open(&self.doors[&f][i], p)) {
                    continue;
                }
                let c = g + dist(at, self.centre(f)) + p.door_cost;
                let k = Some((f, i));
                if best.get(&k).is_none_or(|b| c < b.0) {
                    best.insert(k, (c, prev));
                    heap.push((Reverse(OrdF(c)), k));
                }
            }
            true
        };
        leave(a_s, s_at, 0.0, None, &mut best, &mut heap);
        let mut done: std::collections::HashSet<DoorKey> = std::collections::HashSet::new();
        while let Some((Reverse(OrdF(c)), k)) = heap.pop() {
            if !done.insert(k) {
                continue;
            }
            let Some((f, i)) = k else {
                // The goal: walk back.
                let mut route = Vec::new();
                let mut at = best[&None].1;
                while let Some(d) = at {
                    route.push(d);
                    at = best[&Some(d)].1;
                }
                route.reverse();
                return Some(route);
            };
            let d = self.doors[&f][i];
            let a = self.area[d.to as usize];
            if a == a_g {
                let g = c + dist(d.arrival, g_at);
                if best.get(&None).is_none_or(|b| g < b.0) {
                    best.insert(None, (g, k));
                    heap.push((Reverse(OrdF(g)), None));
                }
            }
            if !leave(a, d.arrival, c, k, &mut best, &mut heap) {
                return None;
            }
        }
        None
    }

    /// Remember each search that found no way for `seconds` in this graph (0: none), in
    /// place of what [`set_failure_memory`] gave it when it was made.
    pub fn set_failure_memory(&mut self, seconds: f32) {
        let f = self.failures.get_mut().unwrap_or_else(|e| e.into_inner());
        f.keep = (seconds.is_finite() && seconds > 0.0).then(|| std::time::Duration::from_secs_f32(seconds));
        f.forget();
    }

    /// A path from `from` to `to` (each snapped onto the navmesh of its space within
    /// [`SNAP_RADIUS`]). Within one walkable area: A* over triangles. Across areas
    /// (other spaces, other islands): the door route first ([`NavGraph::door_route`]),
    /// then A* for each leg; a leg that cannot be walked takes its door out of the route
    /// and the route is planned again. With ledges allowed, A* runs over everything at
    /// once (ledges join areas the area labels keep apart).
    /// [design, #2532] With only `safe_drop_max`, try the ordinary route first and
    /// search using harmless downward links only when it is unreachable.
    pub fn find_path(&self, from: Place, to: Place, p: &PathParams) -> Result<Path, PathError> {
        // A span for profiling and a count for diagnostics ([`probe`]); the search is
        // the same.
        let _span = tracing::info_span!("nav::find_path").entered();
        let started = probe::begin();
        let found = match self.search_path(from, to, p) {
            Err(PathError::Unreachable { .. }) if self.minimal_use_fallback(p) => self.search_path(from, to, &PathParams { through_minimal_use: true, ..p.clone() }),
            found => found,
        };
        probe::searched(started, &found);
        found
    }

    /// [`NavGraph::find_path`]'s search.
    fn search_path(&self, from: Place, to: Place, p: &PathParams) -> Result<Path, PathError> {
        if !p.ledges && p.safe_drop_max.is_some() {
            // [design, #2532] Exclude safe drops from both ordinary A* and smoothing.
            // Retry only an unreachable route; retain search limits and snap errors.
            let ordinary = PathParams { safe_drop_max: None, ..p.clone() };
            match self.search_path(from, to, &ordinary) {
                Err(PathError::Unreachable { .. }) => {}
                result => return result,
            }
        }
        let (start, s_at) = self.nearest(from.space, from.pos, SNAP_RADIUS).ok_or(PathError::NoTriangle { which: "start", at: from.pos })?;
        let (goal, g_at) = self.nearest(to.space, to.pos, SNAP_RADIUS).ok_or(PathError::NoTriangle { which: "goal", at: to.pos })?;
        probe::pair(start, goal, p);
        // [design, #3273] The ordinary route found no way: before the retry searches
        // triangles, a goal no drop or door leads to at all (every one counted) is out of
        // reach at once, not after a search of everything round the start.
        if !p.ledges && p.safe_drop_max.is_some() && self.no_drop_or_door_reaches(start, goal) {
            return Err(PathError::Unreachable { expanded: 0 });
        }
        // [design, #2716] Test the points against every refusing oriented footprint,
        // then exempt only these two triangles throughout this path's leg searches.
        if !self.door_endpoint_open(start, s_at, p) || !self.door_endpoint_open(goal, g_at, p) {
            return Err(PathError::Unreachable { expanded: 0 });
        }
        let door_endpoints = [start, goal];
        // Water closed to it ([`PathParams::water`]): a goal in water is out of reach at
        // once, not after a search of everything round it; one that stands in water may
        // walk out through it [design].
        let wet = |t: u32| self.tris[t as usize].has(tri_flags::WATER);
        let lifted;
        let p = if p.water {
            p
        } else if wet(start) {
            lifted = PathParams { water: true, ..p.clone() };
            &lifted
        } else if wet(goal) {
            return Err(PathError::Unreachable { expanded: 0 });
        } else {
            p
        };
        // A failure remembered ([`set_failure_memory`]): the same answer at once.
        let failures = || self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let key = failures().keep.is_some().then(|| (start, goal, fingerprint(p)));
        if let Some(e) = key.and_then(|k| failures().recall(k)) {
            probe::remembered();
            return Err(e);
        }
        let (chain, expanded) = match self.chain_between(start, s_at, goal, g_at, to.space, p, &door_endpoints) {
            Ok(found) => found,
            Err(e) => {
                if let Some(k) = key {
                    failures().note(k, &e);
                }
                return Err(e);
            }
        };
        let legs = self.legs_of(&chain, s_at, g_at, from.space, to.space, p);
        // [design, #2716] Check the final geometry after funneling, shortcuts and door
        // approaches: exempt endpoint triangles can straddle the same closed door.
        if legs.iter().any(|l| !self.door_segments_open(&l.corridor, &l.points, p)) {
            return Err(PathError::Unreachable { expanded });
        }
        let length = legs.iter().map(|l| l.points.windows(2).map(|w| dist(w[0], w[1])).sum::<f32>()).sum();
        Ok(Path { legs, length, expanded, start_snap: dist(from.pos, s_at), goal_snap: dist(to.pos, g_at) })
    }

    /// The triangles of a way from `start` to `goal` (each snapped onto the navmesh) and
    /// how each was entered, with the triangles expanded: [`NavGraph::find_path`]'s
    /// search once its ends are known.
    #[allow(clippy::too_many_arguments)]
    fn chain_between(&self, start: u32, s_at: [f32; 3], goal: u32, g_at: [f32; 3], to_space: Space, p: &PathParams, door_endpoints: &[u32]) -> Result<(Vec<(u32, Via)>, usize), PathError> {
        if p.ledges || p.safe_drop_max.is_some() {
            self.search(start, s_at, goal, g_at, to_space, p, p.doors, door_endpoints)
        } else {
            let mut excluded: Vec<(u32, usize)> = Vec::new();
            let mut expanded = 0usize;
            loop {
                let Some(route) = self.route_between(start, s_at, goal, g_at, p, &excluded) else {
                    return Err(PathError::Unreachable { expanded });
                };
                let mut chain: Vec<(u32, Via)> = Vec::new();
                let (mut t, mut at) = (start, s_at);
                let mut entered_by: Option<(u32, usize)> = None;
                let mut failed = None;
                for &(f, i) in route.iter().chain(std::iter::once(&(NONE, 0))) {
                    let (target, target_at, space) = if f == NONE {
                        (goal, g_at, to_space)
                    } else {
                        (f, self.centre(f), self.space_of_tri(f).unwrap_or(to_space))
                    };
                    match self.search(t, at, target, target_at, space, p, false, door_endpoints) {
                        Ok((mut c, n)) => {
                            expanded += n;
                            // This leg starts by the door that ended the last one.
                            if let Some((lf, li)) = entered_by {
                                c[0].1 = Via::Door(lf, li);
                            }
                            chain.extend(c);
                        }
                        Err(PathError::TooFar { expanded: n }) => return Err(PathError::TooFar { expanded: expanded + n }),
                        Err(e) => {
                            // A leg searched and not found counts too (#2405): the count
                            // said 0 for every way a closed door in one area shut off,
                            // as if the door search had found nothing.
                            if let PathError::Unreachable { expanded: n } = e {
                                expanded += n;
                            }
                            failed = Some((f, i));
                            break;
                        }
                    }
                    if f != NONE {
                        let d = self.doors[&f][i];
                        (t, at) = (d.to, d.arrival);
                        entered_by = Some((f, i));
                    }
                }
                match failed {
                    None => break Ok((chain, expanded)),
                    // The leg to the goal itself cannot be walked: no door helps.
                    Some((NONE, _)) => return Err(PathError::Unreachable { expanded }),
                    Some(d) if excluded.len() < 16 => excluded.push(d),
                    Some(_) => return Err(PathError::Unreachable { expanded }),
                }
            }
        }
    }

    /// Whether `goal` provably cannot be reached from `start`: a backwards search from
    /// `goal` over the edges a forward walk could take (reciprocal triangle edges, one-way
    /// links through [`NavGraph::links_into`], and open doors through
    /// [`NavGraph::doors_into`]) explored the goal's whole region without meeting `start`.
    /// `false` when it met the start or the region was larger than `cap`, so A* goes on as
    /// before. A few thousand triangles here stand in for A*'s 400,000 when the goal sits on
    /// an island (#2870).
    pub(crate) fn cannot_reach_from_behind(&self, start: u32, goal: u32, p: &PathParams, doors: bool, door_endpoints: &[u32], cap: usize) -> bool {
        let mut seen: HashSet<u32> = HashSet::with_capacity(cap.min(4_096));
        let mut queue: Vec<u32> = Vec::with_capacity(cap.min(4_096));
        seen.insert(goal);
        queue.push(goal);
        let mut at = 0;
        while at < queue.len() {
            let v = queue[at];
            at += 1;
            if v == start {
                return false;
            }
            // Already-seen triangles are skipped before any edge work: most neighbours of
            // a triangle are seen, and `back_step` is the expensive part.
            let push = |u: u32, seen: &mut HashSet<u32>, queue: &mut Vec<u32>| {
                if !seen.contains(&u) && seen.len() < cap && seen.insert(u) {
                    queue.push(u);
                }
            };
            for e in 0..3 {
                let u = self.tris[v as usize].next[e];
                if u == NONE || seen.contains(&u) {
                    continue;
                }
                // A triangle can point at the same one twice (an internal edge and a ledge,
                // say): any of its edges that A* may take is enough.
                if (0..3).any(|k| self.tris[u as usize].next[k] == v && self.back_step(u, k, v, goal, p, door_endpoints)) {
                    push(u, &mut seen, &mut queue);
                }
            }
            for &(u, ue) in self.links_into.get(&v).map_or(&[][..], Vec::as_slice) {
                if !seen.contains(&u) && self.back_step(u, ue as usize, v, goal, p, door_endpoints) {
                    push(u, &mut seen, &mut queue);
                }
            }
            if doors {
                for &(u, i) in self.doors_into.get(&v).map_or(&[][..], Vec::as_slice) {
                    if !seen.contains(&u) && self.door_open(&self.doors[&u][i], p) {
                        push(u, &mut seen, &mut queue);
                    }
                }
            }
            if seen.len() >= cap {
                return false;
            }
        }
        true
    }

    /// Whether the forward step `u` along edge `ue` onto `v` is one A* may take: passable,
    /// and not an edge narrower than the actor between two outline vertices (A* exempts the
    /// goal, so this does too).
    fn back_step(&self, u: u32, ue: usize, v: u32, goal: u32, p: &PathParams, door_endpoints: &[u32]) -> bool {
        if self.passable_for_path(u, ue, p, door_endpoints).is_none() {
            return false;
        }
        let (l, r) = self.portal(u, ue);
        let tri = &self.tris[u as usize];
        let tight = self.boundary_vertex[tri.v[ue] as usize] && self.boundary_vertex[tri.v[(ue + 1) % 3] as usize];
        // The same narrow-edge rule `search` applies to each edge it takes.
        !(tight && dist(l, r) < p.radius && v != goal)
    }

    /// A* from triangle `start` (entered at `s_at`) to `goal` (`g_at`, in `goal_space`):
    /// the triangles and how each was entered, and how many were expanded.
    #[allow(clippy::too_many_arguments)]
    fn search(&self, start: u32, s_at: [f32; 3], goal: u32, g_at: [f32; 3], goal_space: Space, p: &PathParams, doors: bool, door_endpoints: &[u32]) -> Result<(Vec<(u32, Via)>, usize), PathError> {
        SCRATCH.with(|cell| match cell.try_borrow_mut() {
            Ok(mut nodes) => self.search_in(&mut nodes, start, s_at, goal, g_at, goal_space, p, doors, door_endpoints),
            // A search within a search (none today): arrays of its own.
            Err(_) => self.search_in(&mut Scratch::default(), start, s_at, goal, g_at, goal_space, p, doors, door_endpoints),
        })
    }

    /// [`NavGraph::search`] with its nodes in `nodes`.
    #[allow(clippy::too_many_arguments)]
    fn search_in(&self, nodes: &mut Scratch, start: u32, s_at: [f32; 3], goal: u32, g_at: [f32; 3], goal_space: Space, p: &PathParams, doors: bool, door_endpoints: &[u32]) -> Result<(Vec<(u32, Via)>, usize), PathError> {
        nodes.begin(self.tris.len());
        let min_factor = p.preferred_cost.min(1.0).min(p.water_cost).max(0.01);
        let h = |t: u32, at: [f32; 3]| {
            if self.space_of_tri(t) == Some(goal_space) {
                dist(at, g_at) * min_factor
            } else {
                0.0
            }
        };
        let mut open = BinaryHeap::new();
        nodes.insert(start, Node { g: 0.0, via: Via::Start, at: s_at, closed: false });
        open.push(Open(h(start, s_at), start));
        let mut expanded = 0usize;
        let mut pre_checked = false;
        let mut reverse_checked = false;
        let mut found = false;
        while let Some(Open(_, t)) = open.pop() {
            let node = *nodes.get(t).expect("open node");
            if node.closed {
                continue;
            }
            nodes.close(t);
            if t == goal {
                found = true;
                break;
            }
            expanded += 1;
            if expanded > p.max_expanded {
                return Err(PathError::TooFar { expanded });
            }
            if !pre_checked && expanded >= REVERSE_PRE_AFTER {
                pre_checked = true;
                if self.cannot_reach_from_behind(start, goal, p, doors, door_endpoints, REVERSE_PRE_CAP) {
                    return Err(PathError::Unreachable { expanded });
                }
            }
            if !reverse_checked && expanded >= REVERSE_CHECK_AFTER {
                reverse_checked = true;
                if self.cannot_reach_from_behind(start, goal, p, doors, door_endpoints, REVERSE_CHECK_CAP) {
                    return Err(PathError::Unreachable { expanded });
                }
            }
            let factor = self.cost_factor(t, p);
            let mut relax = |n: u32, via: Via, at: [f32; 3], step: f32, nodes: &mut Scratch| {
                let g = node.g + step;
                let better = nodes.get(n).is_none_or(|o| !o.closed && g < o.g);
                if better {
                    nodes.insert(n, Node { g, via, at, closed: false });
                    open.push(Open(g + h(n, at), n));
                }
            };
            for e in 0..3 {
                let Some(n) = self.passable_for_path(t, e, p, door_endpoints) else { continue };
                let (l, r) = self.portal(t, e);
                // Too narrow for the actor: an edge between two outline vertices that is
                // narrower than the actor's clearance radius. The backwards search applies
                // the same rule (`back_step`).
                let tri = &self.tris[t as usize];
                let width = dist(l, r);
                let tight = self.boundary_vertex[tri.v[e] as usize] && self.boundary_vertex[tri.v[(e + 1) % 3] as usize];
                if tight && width < p.radius && n != goal {
                    continue;
                }
                // Costs run between the middles of the portals (kept clear of outline
                // ends), so each triangle has one entry point whatever the way in and
                // the search is a plain graph search; the funnel and the shortcut pass
                // straighten the result.
                let (sl, sr) = self.shrunk_portal(t, e, p.radius);
                let at = lerp(sl, sr, 0.5);
                let step = dist(node.at, at) * factor;
                relax(n, Via::Edge(t, e as u8), at, step, nodes);
            }
            if doors {
                for (i, d) in self.doors.get(&t).map_or(&[][..], |v| v.as_slice()).iter().enumerate() {
                    if !self.door_open(d, p) {
                        continue;
                    }
                    let step = dist(node.at, self.centre(t)) * factor + p.door_cost;
                    relax(d.to, Via::Door(t, i), d.arrival, step, nodes);
                }
            }
        }
        if !found {
            return Err(PathError::Unreachable { expanded });
        }
        // Walk back: triangles and how each was entered.
        let mut chain: Vec<(u32, Via)> = Vec::new();
        let mut t = goal;
        loop {
            let via = nodes.get(t).expect("reached").via;
            chain.push((t, via));
            match via {
                Via::Start => break,
                Via::Edge(prev, _) | Via::Door(prev, _) => t = prev,
            }
        }
        chain.reverse();
        Ok((chain, expanded))
    }

    /// Split a chain of triangles into legs at doors, and pull each leg tight. A ledge
    /// link splits a leg into pieces pulled tight apart: one ends where the actor takes
    /// off, the next starts where it lands ([`LedgeHop`]).
    fn legs_of(&self, chain: &[(u32, Via)], s_at: [f32; 3], g_at: [f32; 3], from_space: Space, to_space: Space, p: &PathParams) -> Vec<Leg> {
        let mut legs = Vec::new();
        let mut leg = LegBuild::default();
        let mut piece = Piece { start: s_at, start_tri: chain.first().map_or(NONE, |c| c.0), first: 0 };
        let mut portals: Vec<([f32; 3], [f32; 3])> = Vec::new();
        for (i, &(t, _)) in chain.iter().enumerate() {
            leg.corridor.push(t);
            let next = chain.get(i + 1);
            match next.map(|n| n.1) {
                Some(Via::Edge(_, e)) => {
                    let kind = self.tris[t as usize].kind[e as usize];
                    if matches!(kind, EdgeKind::LedgeUp | EdgeKind::LedgeDown) {
                        let (off, land) = self.ledge_ends(t, e as usize, p.radius);
                        let space = self.space_of_tri(t).unwrap_or(from_space);
                        self.add_piece(&mut leg, space, &piece, off, &portals, p);
                        leg.hops.push(LedgeHop { point: leg.points.len() - 1, up: kind == EdgeKind::LedgeUp });
                        portals.clear();
                        let n = self.tris[t as usize].next[e as usize];
                        piece = Piece { start: land, start_tri: n, first: leg.corridor.len() };
                    } else {
                        portals.push(self.shrunk_portal(t, e as usize, p.radius));
                    }
                }
                Some(Via::Door(_, di)) => {
                    let d = self.doors[&t][di];
                    let end = self.door_approach(t, piece.start, p.radius);
                    let space = self.space_of_tri(t).unwrap_or(from_space);
                    self.add_piece(&mut leg, space, &piece, end, &portals, p);
                    let b = std::mem::take(&mut leg);
                    legs.push(Leg { space, points: b.points, corridor: b.corridor, door: Some(d), door_stops: b.stops, hops: b.hops });
                    portals.clear();
                    piece = Piece { start: d.arrival, start_tri: next.map_or(NONE, |n| n.0), first: 0 };
                }
                Some(Via::Start) => unreachable!("only the first triangle has no predecessor"),
                None => {
                    self.add_piece(&mut leg, to_space, &piece, g_at, &portals, p);
                    let b = std::mem::take(&mut leg);
                    legs.push(Leg { space: to_space, points: b.points, corridor: b.corridor, door: None, door_stops: b.stops, hops: b.hops });
                }
            }
        }
        legs
    }

    /// Pull one piece of a leg tight (from `piece.start` to `end` through `portals`) and
    /// add it to the leg, with the door stops on it.
    fn add_piece(&self, leg: &mut LegBuild, space: Space, piece: &Piece, end: [f32; 3], portals: &[([f32; 3], [f32; 3])], p: &PathParams) {
        let start_tri = if piece.start_tri != NONE { piece.start_tri } else { leg.corridor[piece.first] };
        let points = self.shortcut(space, start_tri, funnel(piece.start, end, portals), p);
        let (points, stops) = self.door_stops(space, &leg.corridor[piece.first..], points, p);
        let base = leg.points.len();
        leg.stops.extend(stops.into_iter().map(|s| DoorStop { door: s.door, point: s.point + base }));
        leg.points.extend(points);
    }

    /// Stops in front of the doors that open in place a leg's polyline enters, in order.
    /// For each door standing on a triangle of `corridor` whose bounds the polyline
    /// crosses, the polyline is made to cross it square through the middle of the opening
    /// (the navmesh's walkable stretch along the door's line, within its bounds): from a
    /// stop in front of the door, the opening's width plus the clearance away along its
    /// normal (less where the navmesh is shallower), to a point a clearance beyond it
    /// ([`NavGraph::square_approach`]). A hinged leaf swung open lies along that line at
    /// the hinge end, half the opening's width to the side, so the way through stays clear
    /// whichever way it opens. Where that cannot be walked, the stop is put on the
    /// polyline the stand-off before the crossing instead. Doors whose bounds the polyline
    /// passes beside get no stop. A door in [`PathParams::open_doors`] that the polyline
    /// reaches from a corner already within that approach (a path planned again on the
    /// way through: Follow packages replan every half second) has its stop at that corner
    /// and no back-off (owner's playtest 2026-10-17: a pack brahmin following its
    /// merchant through the open Novac motel gate walked back to the stop at each
    /// replan and never got through). Engine choices (docs/design/navmesh.md §6.1).
    pub fn door_stops(&self, space: Space, corridor: &[u32], mut points: Vec<[f32; 3]>, p: &PathParams) -> (Vec<[f32; 3]>, Vec<DoorStop>) {
        // A door not in the world gets no stop (`NavGraph::disabled_doors`).
        let mut doors: Vec<u32> = corridor.iter().filter_map(|t| self.door_tris.get(t)).flatten().copied().filter(|d| !self.disabled_doors.contains(d)).collect();
        if doors.is_empty() {
            return (points, Vec::new());
        }
        doors.sort_unstable();
        doors.dedup();
        let hd = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let mut stops: Vec<DoorStop> = Vec::new();
        let mut from = 0usize;
        loop {
            // The next door the polyline enters after the last stop: (distance along the
            // polyline, segment, door).
            let mut next: Option<(f32, usize, u32)> = None;
            for &d in &doors {
                let door = &self.in_place[&d];
                let mut s = 0.0;
                for i in 0..points.len().saturating_sub(1) {
                    let len = hd(points[i], points[i + 1]);
                    if i >= from {
                        if let Some(t) = door.entry(points[i], points[i + 1]) {
                            let at = s + t * len;
                            if next.is_none_or(|n| at < n.0 || (at == n.0 && d < n.2)) {
                                next = Some((at, i, d));
                            }
                            break;
                        }
                    }
                    s += len;
                }
            }
            let Some((enter, seg, door)) = next else { break };
            doors.retain(|&d| d != door);
            if let Some((pts, stop)) = self.square_approach(space, &points, seg, door, p) {
                points = pts;
                stops.push(DoorStop { door, point: stop });
                from = stop;
                continue;
            }
            // On the polyline, the stand-off before the crossing: an existing corner within
            // a unit of it, else a new one.
            let at = (enter - self.in_place[&door].stand_off(p.radius)).max(0.0);
            let mut s = 0.0;
            let mut index = points.len() - 1;
            for i in 0..points.len() - 1 {
                if (at - s).abs() <= 1.0 {
                    index = i;
                    break;
                }
                let len = hd(points[i], points[i + 1]);
                if at < s + len {
                    let u = (at - s) / len.max(1e-6);
                    points.insert(i + 1, lerp(points[i], points[i + 1], u));
                    index = i + 1;
                    break;
                }
                s += len;
            }
            let index = index.max(from);
            stops.push(DoorStop { door, point: index });
            from = index;
        }
        (points, stops)
    }

    /// Make `points` cross door `door` square through the middle of its opening, the
    /// polyline entering it on segment `seg`: (new points, index of the stop), or `None`
    /// when no such way can be walked (see [`NavGraph::door_stops`]).
    pub fn square_approach(&self, space: Space, points: &[[f32; 3]], seg: usize, door: u32, p: &PathParams) -> Option<(Vec<[f32; 3]>, usize)> {
        let d = &self.in_place[&door];
        let (c0, n0, half) = (d.centre(), d.normal(), d.half_thickness());
        let (w, reach) = d.width_axis();
        let (a, b0) = (points[seg], points[seg + 1]);
        let dir = [b0[0] - a[0], b0[1] - a[1]];
        let along = dir[0] * n0[0] + dir[1] * n0[1];
        if along.abs() < 1e-3 {
            return None;
        }
        let n = if along > 0.0 { n0 } else { [-n0[0], -n0[1]] };
        let clear = 0.75 * p.radius;
        // Where the polyline crosses the door's line, along its width; then the walkable
        // stretch of navmesh along that line around it, within the bounds: the opening.
        let t = ((c0[0] - a[0]) * n[0] + (c0[1] - a[1]) * n[1]) / (dir[0] * n[0] + dir[1] * n[1]);
        let x = lerp(a, b0, t.clamp(0.0, 1.0));
        let u0 = ((x[0] - c0[0]) * w[0] + (x[1] - c0[1]) * w[1]).clamp(-reach, reach);
        let open_at = |u: f32| {
            let q = [c0[0] + w[0] * u, c0[1] + w[1] * u, c0[2]];
            self.locate(space, q, 64.0).is_some_and(|t| self.door_tri_open(t, p))
        };
        if !open_at(u0) {
            return None;
        }
        let step = 4.0;
        let (mut lo, mut hi) = (u0, u0);
        while lo - step >= -reach && open_at(lo - step) {
            lo -= step;
        }
        while hi + step <= reach && open_at(hi + step) {
            hi += step;
        }
        let mid = 0.5 * (lo + hi);
        let c = [c0[0] + w[0] * mid, c0[1] + w[1] * mid, c0[2]];
        let opening = hi - lo;
        let ahead = |q: [f32; 3]| (q[0] - c[0]) * n[0] + (q[1] - c[1]) * n[1];
        let on_mesh = |x: f32, y: f32| self.nearest(space, [x, y, c[2]], 48.0);
        let walkable = |a: [f32; 3], b: [f32; 3]| {
            let t = self.locate(space, a, 128.0)?;
            self.walkable_line(space, t, a, b, clear, p)
        };
        let beyond = half + p.radius + crate::doors::STOP_MARGIN;
        let (_, b) = on_mesh(c[0] + n[0] * beyond, c[1] + n[1] * beyond)?;
        let full = half + p.radius + crate::doors::STOP_MARGIN.max(opening);
        let after: Vec<usize> = ((seg + 1)..points.len()).take(16).collect();
        let past = |k: &[usize]| {
            k.iter()
                .copied()
                .find(|&k| ahead(points[k]) >= beyond - 1.0 && walkable(b, points[k]).is_some())
                .or_else(|| k.iter().copied().find(|&k| walkable(b, points[k]).is_some()))
        };
        let hd = |a: [f32; 3], q: [f32; 3]| (a[0] - q[0]).hypot(a[1] - q[1]);
        // Through an open door from a corner within the approach: no back-off.
        if p.open_doors.contains(&door) {
            let near = (0..=seg).rev().take(16).find(|&h| (-full..0.0).contains(&ahead(points[h])) && walkable(points[h], b).is_some());
            if let (Some(h), Some(k)) = (near, past(&after)) {
                let mut out: Vec<[f32; 3]> = points[..=h].to_vec();
                out.push(b);
                if hd(b, points[k]) > 1.0 || k + 1 < points.len() {
                    out.extend_from_slice(&points[k..]);
                }
                return Some((out, h));
            }
        }
        for depth in [full, 0.75 * full, 0.5 * full, beyond] {
            let Some((_, s)) = on_mesh(c[0] - n[0] * depth, c[1] - n[1] * depth) else { continue };
            if walkable(s, b).is_none() {
                continue;
            }
            // Join the polyline: the nearest corner before the door that lies behind the
            // stop (else any before it, backing off to the stop), and the first corner
            // past the far point.
            let before: Vec<usize> = (0..=seg).rev().take(16).collect();
            let h = before
                .iter()
                .copied()
                .find(|&h| ahead(points[h]) <= -depth + 1.0 && walkable(points[h], s).is_some())
                .or_else(|| before.iter().copied().find(|&h| walkable(points[h], s).is_some()));
            let Some(h) = h else { continue };
            let Some(k) = past(&after) else { continue };
            let mut out: Vec<[f32; 3]> = points[..=h].to_vec();
            if hd(points[h], s) > 1.0 {
                out.push(s);
            }
            let stop = out.len() - 1;
            out.push(b);
            if hd(b, points[k]) > 1.0 || k + 1 < points.len() {
                out.extend_from_slice(&points[k..]);
            }
            return Some((out, stop));
        }
        None
    }

    /// The portal of edge `e` of `t`, with each end that is an outline vertex moved in
    /// by `radius` (at most to 45% of the width), so the path keeps clear of walls.
    pub fn shrunk_portal(&self, t: u32, e: usize, radius: f32) -> ([f32; 3], [f32; 3]) {
        let (l, r) = self.portal(t, e);
        let tri = &self.tris[t as usize];
        let len = dist(l, r);
        if len < 1e-3 || radius <= 0.0 {
            return (l, r);
        }
        let s = (radius / len).min(0.45);
        let towards = |a: [f32; 3], b: [f32; 3]| [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s, a[2] + (b[2] - a[2]) * s];
        // Ends of a portal that is not this triangle's own whole edge (a seam portal)
        // lie on the edge's interior and are not outline vertices; keep the test on the
        // edge's vertices, which is conservative.
        let right_out = self.boundary_vertex[tri.v[e] as usize];
        let left_out = self.boundary_vertex[tri.v[(e + 1) % 3] as usize];
        let nl = if left_out { towards(l, r) } else { l };
        let nr = if right_out { towards(r, l) } else { r };
        (nl, nr)
    }

    /// Where a leg ending at a door triangle stops: the triangle's point nearest to the
    /// door side, approximated by its centre (the door reference stands at the
    /// triangle's outer edge).
    fn door_approach(&self, t: u32, _from: [f32; 3], _radius: f32) -> [f32; 3] {
        self.centre(t)
    }

    /// Drop corners of a funnelled leg wherever the straight line from a corner to a
    /// later one is walkable ([`NavGraph::walkable_line`], keeping 3/4 of the clearance):
    /// the corridor A* found need not be the best one, and this straightens what the
    /// corridor bent. Looks at most 32 corners ahead.
    fn shortcut(&self, space: Space, start_tri: u32, pts: Vec<[f32; 3]>, p: &PathParams) -> Vec<[f32; 3]> {
        if pts.len() <= 2 {
            return pts;
        }
        let clear = p.radius * 0.75;
        let mut out = vec![pts[0]];
        let (mut i, mut ti) = (0usize, start_tri);
        while i + 1 < pts.len() {
            let mut next = (i + 1, NONE);
            for j in ((i + 2)..pts.len().min(i + 33)).rev() {
                if cuts_into_avoided(&pts[i..=j], p) {
                    continue;
                }
                if let Some(t) = self.walkable_line(space, ti, pts[i], pts[j], clear, p) {
                    next = (j, t);
                    break;
                }
            }
            i = next.0;
            out.push(pts[i]);
            ti = if next.1 != NONE { next.1 } else { self.locate(space, pts[i], 128.0).unwrap_or(ti) };
        }
        out
    }

    /// Whether an actor can walk the straight line from `a` (on triangle `t`) to `b`: it
    /// crosses only edges a path may cross, and keeps `clear` units (seen from above)
    /// from the edges it may not cross, of the triangles it passes and their neighbours.
    /// Returns the triangle under `b`.
    pub fn walkable_line(&self, space: Space, t: u32, a: [f32; 3], b: [f32; 3], clear: f32, p: &PathParams) -> Option<u32> {
        let cur = self.trace_line(space, t, a, b, clear, p)?;
        // The line walks one surface: where it reaches b's spot seen from above, b must
        // be on that surface. A b far above or below is on another level stacked over
        // this one (a catwalk over a floor): not walkable straight.
        ((self.height_on(cur, b[0], b[1]) - b[2]).abs() <= LEVEL_GAP).then_some(cur)
    }

    /// The surface walk of [`NavGraph::walkable_line`]: the triangle under `b`'s spot
    /// seen from above reached along the line from `a` on triangle `t`, whatever height
    /// `b` gives.
    pub(crate) fn trace_line(&self, space: Space, t: u32, a: [f32; 3], b: [f32; 3], clear: f32, p: &PathParams) -> Option<u32> {
        let (mut cur, mut prev) = (t, NONE);
        let mut checked = std::collections::HashSet::new();
        for _ in 0..4096 {
            // Clearance from the outline near this triangle.
            let tri = self.tris[cur as usize];
            for n in std::iter::once(cur).chain(tri.next.iter().copied().filter(|&n| n != NONE)) {
                if !checked.insert(n) {
                    continue;
                }
                let c = self.corners(n);
                for e in 0..3 {
                    if self.passable(n, e, p).is_none() && seg_seg_dist2d(a, b, c[e], c[(e + 1) % 3]) < clear {
                        return None;
                    }
                }
            }
            if self.contains_xy(cur, b[0], b[1]) {
                return Some(cur);
            }
            // Leave by the edge the line crosses furthest along (not back the way in).
            let c = self.corners(cur);
            let mut exit: Option<(f32, usize)> = None;
            for e in 0..3 {
                if prev != NONE && tri.next[e] == prev {
                    continue;
                }
                if let Some(s) = crossing(a, b, c[e], c[(e + 1) % 3]) {
                    if exit.is_none_or(|(best, _)| s > best) {
                        exit = Some((s, e));
                    }
                }
            }
            let (s, e) = exit?;
            let n = self.passable(cur, e, p)?;
            // Across a seam the linked triangle need not be the one facing the crossing:
            // continue on the triangle under the point just past it.
            // Its height is the surface's there, not the line's (which runs straight from
            // a to b, through the air if b is on another level).
            let ahead = (s + 1e-3).min(1.0);
            let mut x = lerp(a, b, ahead);
            x[2] = self.height_on(cur, x[0], x[1]);
            prev = cur;
            cur = if self.contains_xy(n, x[0], x[1]) { n } else { self.locate(space, x, 96.0).filter(|&t| t != prev)? };
        }
        None
    }
}

/// Where along segment a-b (0..1) it crosses segment c-d, seen from above.
fn crossing(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> Option<f32> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let q = [d[0] - c[0], d[1] - c[1]];
    let cross = |u: [f32; 2], v: [f32; 2]| u[0] * v[1] - u[1] * v[0];
    let den = cross(r, q);
    if den.abs() < 1e-9 {
        return None;
    }
    let w = [c[0] - a[0], c[1] - a[1]];
    let s = cross(w, q) / den;
    let u = cross(w, r) / den;
    let eps = 1e-4;
    ((-eps..=1.0 + eps).contains(&s) && (-eps..=1.0 + eps).contains(&u)).then_some(s)
}

/// Distance between segments a-b and c-d, seen from above.
fn seg_seg_dist2d(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> f32 {
    if crossing(a, b, c, d).is_some() {
        return 0.0;
    }
    let pt_seg = |p: [f32; 3], s0: [f32; 3], s1: [f32; 3]| {
        let (dx, dy) = (s1[0] - s0[0], s1[1] - s0[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 < 1e-12 { 0.0 } else { (((p[0] - s0[0]) * dx + (p[1] - s0[1]) * dy) / l2).clamp(0.0, 1.0) };
        (p[0] - s0[0] - t * dx).hypot(p[1] - s0[1] - t * dy)
    };
    pt_seg(a, c, d).min(pt_seg(b, c, d)).min(pt_seg(c, a, b)).min(pt_seg(d, a, b))
}

/// The funnel ("string pulling") algorithm over portals given as (left, right) seen
/// along the path, in the horizontal plane; corner heights come from the portal ends.
/// After Mikko Mononen's "Simple Stupid Funnel Algorithm" (2010, public description).
pub fn funnel(start: [f32; 3], end: [f32; 3], mut portals: &[([f32; 3], [f32; 3])]) -> Vec<[f32; 3]> {
    // A start (or end) lying on a portal would open the funnel to 180 degrees, which the
    // algorithm cannot represent: such a portal is already passed (or reached).
    let on = |p: [f32; 3], (l, r): ([f32; 3], [f32; 3])| {
        let len = (l[0] - r[0]).hypot(l[1] - r[1]);
        len < 1e-4 || area2(l, r, p).abs() <= 1e-3 * len
    };
    while let Some((&first, rest)) = portals.split_first() {
        if !on(start, first) {
            break;
        }
        portals = rest;
    }
    while let Some((&last, rest)) = portals.split_last() {
        if !on(end, last) {
            break;
        }
        portals = rest;
    }
    let mut pts = vec![start];
    let mut all: Vec<([f32; 3], [f32; 3])> = Vec::with_capacity(portals.len() + 2);
    all.push((start, start));
    all.extend_from_slice(portals);
    all.push((end, end));
    let same = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
    // area2(apex, a, b) > 0 when b is to the left of apex→a (counter-clockwise).
    let (mut apex, mut left, mut right) = (start, start, start);
    let (mut left_i, mut right_i) = (0usize, 0usize);
    let mut i = 1;
    while i < all.len() {
        let (l, r) = all[i];
        // Right side: r must not cross to the right of the current right edge.
        if area2(apex, right, r) >= 0.0 {
            if same(apex, right) || area2(apex, left, r) < 0.0 {
                right = r;
                right_i = i;
            } else {
                // r crosses over the left edge: left becomes a corner.
                pts.push(left);
                apex = left;
                right = apex;
                right_i = left_i;
                i = left_i + 1;
                continue;
            }
        }
        if area2(apex, left, l) <= 0.0 {
            if same(apex, left) || area2(apex, right, l) > 0.0 {
                left = l;
                left_i = i;
            } else {
                pts.push(right);
                apex = right;
                left = apex;
                left_i = right_i;
                i = right_i + 1;
                continue;
            }
        }
        i += 1;
    }
    if !same(*pts.last().expect("start"), end) || pts.len() == 1 {
        pts.push(end);
    }
    pts
}

/// Whether the straight line from the first of `way` to its last enters a place to avoid
/// ([`PathParams::avoid`], seen from above) that the way itself keeps out of: the
/// shortcut pass may not undo the search's way round it.
fn cuts_into_avoided(way: &[[f32; 3]], p: &PathParams) -> bool {
    let (a, b) = (way[0], way[way.len() - 1]);
    p.avoid.iter().any(|(c, r)| {
        let near = |q: [f32; 3]| (q[0] - c[0]).hypot(q[1] - c[1]) <= *r;
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let s = if len2 > 1e-8 { (((c[0] - a[0]) * dx + (c[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        near([a[0] + dx * s, a[1] + dy * s, 0.0]) && !way.iter().any(|&q| near(q))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn door_fixture(area_count: u32, links: &[(u32, u32, [f32; 3])]) -> NavGraph {
        use crate::record::{DoorLink, NavMeshRecord, Triangle};

        let mut meshes: Vec<_> = (0..area_count)
            .map(|area| NavMeshRecord {
                form_id: area + 1,
                vertices: vec![[0.0; 3], [192.0, 0.0, 0.0], [0.0, 192.0, 0.0]],
                triangles: vec![Triangle { v: [0, 1, 2], edges: [-1; 3], flags: 0, cover: 0 }],
                ..Default::default()
            })
            .collect();
        for (i, &(from, _, _)) in links.iter().enumerate() {
            meshes[from as usize].door_links.push(DoorLink { door: i as u32 + 1, triangle: 0 });
        }
        let input: Vec<_> = meshes.iter().map(|m| (m, Some(m.form_id), Some(Space::Interior(m.form_id)))).collect();
        let mut graph = NavGraph::assemble(&input);
        graph.join_doors(&input, |door| {
            let (_, to, arrival) = links[(door - 1) as usize];
            Some((0, arrival, 0.0, Space::Interior(to + 1)))
        });
        graph
    }

    fn door_hub() -> NavGraph {
        let centre = [64.0, 64.0, 0.0];
        let links: Vec<_> = (1..=500).flat_map(|area| [(0, area, centre), (area, 0, centre)]).collect();
        door_fixture(502, &links)
    }

    #[test]
    fn one_door_route_skips_five_hundred_disconnected_doors() {
        let centre = [64.0, 64.0, 0.0];
        let links: Vec<_> = std::iter::once((0, 1, centre))
            .chain((2..502).map(|a| (a, a + 1, centre)))
            .collect();
        let mut graph = door_fixture(503, &links);
        let params = PathParams::default();
        let route = || Some(vec![(0, 0)]);
        assert_eq!(graph.route_between(0, centre, 1, centre, &params, &[]), route());

        // A tripwire in the unrelated outgoing index catches a global query scan.
        let unrelated = graph.area[2];
        graph.area_doors.get_mut(&unrelated).unwrap().push((u32::MAX, 0));
        assert_eq!(graph.route_between(0, centre, 1, centre, &params, &[]), route());
        assert_eq!(
            graph.doors_towards_area(graph.area[1], &params, &[]),
            HashMap::from([(graph.area[0], vec![(0, 0)])]),
        );
    }

    #[test]
    fn door_hub_cannot_reach_isolated_area() {
        let graph = door_hub();
        let centre = [64.0, 64.0, 0.0];
        let params = PathParams::default();
        assert_eq!(graph.route_between(0, centre, 501, centre, &params, &[]), None);
    }

    #[test]
    fn door_route_preserves_shortest_legs_in_a_directed_cycle() {
        let centre = [64.0, 64.0, 0.0];
        let far = [16.0, 64.0, 0.0];
        let near = [48.0, 64.0, 0.0];
        let graph = door_fixture(5, &[
            (0, 1, far), (0, 1, near), (0, 1, near), (1, 2, near),
            (1, 0, centre), (0, 3, centre), (3, 4, centre),
        ]);
        let params = PathParams::default();
        let start = Place { space: Space::Interior(1), pos: near };
        let goal = Place { space: Space::Interior(3), pos: centre };
        // Equal-cost arrivals at the middle area retain the heap's tie-break.
        let path = graph.find_path(start, goal, &params).unwrap();
        assert_eq!(path.length, 48.0);
        assert!(path.legs.iter().all(|leg| leg.points == [near, centre]));
        assert_eq!(path.legs.iter().map(|l| l.space).collect::<Vec<_>>(), [
            Space::Interior(1), Space::Interior(2), Space::Interior(3),
        ]);
        assert_eq!(path.legs.iter().filter_map(|l| l.door.map(|d| d.door)).collect::<Vec<_>>(), [3, 4]);
        assert_eq!(graph.route_between(0, near, 2, centre, &params, &[(0, 2)]), Some(vec![(0, 1), (1, 0)]));
        assert_eq!(graph.route_between(2, centre, 0, near, &params, &[]), None);
        assert_eq!(graph.route_between(0, near, 0, centre, &params, &[]), Some(vec![]));
    }

    #[test]
    fn door_reachability_uses_current_permissions_and_exclusions() {
        let centre = [64.0, 64.0, 0.0];
        let mut graph = door_fixture(3, &[(0, 1, centre), (1, 2, centre)]);
        let mut params = PathParams::default();
        let reverse_reaches = |g: &NavGraph, p: &PathParams, excluded| {
            g.doors_towards_area(g.area[2], p, excluded).contains_key(&g.area[0])
        };
        graph.set_door_lock(1, Some(crate::graph::DoorLock { level: 25, key: Some(42) }));
        assert_eq!(graph.route_between(0, centre, 2, centre, &params, &[]), None);
        assert!(!reverse_reaches(&graph, &params, &[]));
        params.keys.push(42);
        assert_eq!(graph.route_between(0, centre, 2, centre, &params, &[]), Some(vec![(0, 0), (1, 0)]));
        assert_eq!(graph.route_between(0, centre, 2, centre, &params, &[(1, 0)]), None);
        assert!(reverse_reaches(&graph, &params, &[]));
        assert!(!reverse_reaches(&graph, &params, &[(1, 0)]));
        graph.sync_door_presence([(2, false)]);
        assert_eq!(graph.route_between(0, centre, 2, centre, &params, &[]), None);
        assert!(!reverse_reaches(&graph, &params, &[]));
        params.through_disabled = true;
        assert_eq!(graph.route_between(0, centre, 2, centre, &params, &[]), Some(vec![(0, 0), (1, 0)]));
        assert!(reverse_reaches(&graph, &params, &[]));
        params.refused_doors.push(2);
        assert_eq!(graph.route_between(0, centre, 2, centre, &params, &[]), None);
        assert!(!reverse_reaches(&graph, &params, &[]));
    }

    /// A Minimal Use door is left out of a way while another leads there, however longer,
    /// and used when none does (#7377) [documented: GECK wiki, Door].
    #[test]
    fn a_minimal_use_door_is_used_only_when_no_other_way_leads_there() {
        let centre = [64.0, 64.0, 0.0];
        // Door 1 goes straight from area 0 to area 2; doors 2 and 3 go round by area 1.
        let mut graph = door_fixture(3, &[(0, 2, centre), (0, 1, centre), (1, 2, centre)]);
        let params = PathParams::default();
        let (from, to) = (Place { space: Space::Interior(1), pos: centre }, Place { space: Space::Interior(3), pos: centre });
        let doors = |g: &NavGraph| g.door_route(from, to, &params).unwrap().iter().map(|d| d.door).collect::<Vec<_>>();
        let walked = |g: &NavGraph| g.find_path(from, to, &params).unwrap().legs.iter().filter_map(|l| l.door.map(|d| d.door)).collect::<Vec<_>>();
        assert_eq!(doors(&graph), [1], "the short way");
        graph.minimal_use_authored.insert(1);
        assert!(graph.sync_minimal_use([]));
        assert_eq!(doors(&graph), [2, 3], "round, not through the Minimal Use door");
        assert_eq!(walked(&graph), [2, 3]);
        assert!(graph.doors_closing(from, to, &params).is_some_and(|d| d.is_empty()), "a Minimal Use door closes no way");
        // The way round is Minimal Use too (a script's SetMinimalUse): the short way again.
        assert!(graph.sync_minimal_use([(3, true)]));
        assert_eq!(doors(&graph), [1]);
        assert_eq!(walked(&graph), [1]);
        // SetMinimalUse 0 on the authored one: an ordinary door.
        assert!(graph.sync_minimal_use([(1, false)]));
        assert_eq!(doors(&graph), [1]);
        assert!(!graph.sync_minimal_use([(1, false)]), "nothing changed");
        assert!(graph.sync_minimal_use([]));
        assert_eq!(doors(&graph), [2, 3]);
    }

    #[test]
    fn straight_corridor_is_one_segment() {
        // Portals across the x axis at x = 1, 2, 3 (left is +y when walking along +x).
        let portals: Vec<_> = (1..4).map(|x| ([x as f32, 1.0, 0.0], [x as f32, -1.0, 0.0])).collect();
        let p = funnel([0.0, 0.0, 0.0], [4.0, 0.0, 0.0], &portals);
        assert_eq!(p, vec![[0.0, 0.0, 0.0], [4.0, 0.0, 0.0]]);
    }

    #[test]
    fn corner_is_pulled_to_the_inside_vertex() {
        // Walk east, then north round a corner at (2, 1): portals east up to x = 2, then
        // portals north from y = 1.
        let portals = vec![
            ([1.0, 1.0, 0.0], [1.0, -1.0, 0.0]),
            ([2.0, 1.0, 5.0], [2.0, -1.0, 0.0]),
            ([2.0, 1.0, 5.0], [4.0, 1.0, 0.0]),
            ([2.0, 2.0, 0.0], [4.0, 2.0, 0.0]),
        ];
        let p = funnel([0.0, 0.0, 0.0], [3.0, 4.0, 0.0], &portals);
        assert_eq!(p.len(), 3, "{p:?}");
        assert_eq!(p[1], [2.0, 1.0, 5.0]);
    }

    #[test]
    fn empty_corridor() {
        assert_eq!(funnel([0.0; 3], [1.0, 1.0, 1.0], &[]), vec![[0.0; 3], [1.0, 1.0, 1.0]]);
        assert_eq!(funnel([1.0; 3], [1.0; 3], &[]), vec![[1.0; 3], [1.0; 3]]);
    }
}
