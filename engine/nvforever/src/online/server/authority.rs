//! An online server checks what its players do before it takes it (private fork,
//! docs/design/online-server.md §9.3, §21.5, phase P6): a hit that fails is dropped, a
//! move faster than a player can run is not taken; each refusal is logged (at most once a
//! second a player and kind, with a count).
//!
//! - **Hits** a client's game sent for its player ([`Authority::check_hit`]): the weapon is
//!   a weapon of the load order and the one the player is seen holding (a thrown weapon
//!   or a mine may have left the hand), the target is within its reach (melee) or range
//!   (a gun), the hits come no faster than the weapon fires (its shots a second times its
//!   projectiles, with a margin), and the damage is not above what the weapon can deal
//!   (its damage and critical damage with a margin for skills, perks, ammunition and
//!   sneak criticals; for a blast its explosion's damage too, which may strike many at once
//!   and whose launcher may have been put away meanwhile). A hit these take is then judged
//!   by the server's own rules (`hits`, §26.22: the target in sight, the ammunition paid,
//!   the damage the game's rules give the player's character).
//! - **Moves** ([`Authority::check_move`]): in the same space, a player's speed over a
//!   sample is not above [`MAX_SPEED`], and the move does not go through a wall of the
//!   server's own collision (P8: [`through_wall`], a ray at chest height from where the
//!   player last was right, in its area's physics space; doors, clutter and props left
//!   out, as the server's copies of those may stand otherwise); a single jump of more than
//!   [`TELEPORT`] units is a door's or a fast travel's and is taken, and so is every move
//!   for [`SETTLE`] seconds after it (the player's body settling where it landed).
//!   Upwards (§26.31): a rise over a sample of more than a jump ([`JUMP_RISE`]) and a climb
//!   ([`CLIMB_SPEED`]) is refused, and so is a player [`HANGING`] seconds in the air
//!   (nothing under its feet in the server's physics space within [`GROUND_GAP`]) that has
//!   not fallen [`HANG_DROP`] below where it left the ground; in water, or where the
//!   server has no collision under it at all, it is let be. Falling is free. A taken
//!   move's fall is kept for the server's fall damage ([`Authority::falls`]). A move refused leaves the player's actor on
//!   the server where it last was right (its hits and reach are judged from there), and
//!   refused for [`PULL_AFTER`] seconds on end, the player is put back there on its own
//!   screen too ([`Authority::pull_backs`], P8), with a notice.
//!   **What is not a player's doing is not held against it** (§26.262):
//!   its feet are on something when anything stands under its body's footprint
//!   ([`propped`]), not under its centre alone (a ledge's or a crate's edge, another
//!   actor); a move is through a wall only when no way round that wall fits in the time it
//!   took ([`through_wall`]); a player in a seat, or just off it, goes through the seat's
//!   own collision ([`Footing::seated`]); and the time in which nothing new is heard from
//!   its game (a loading screen, a menu that stops its world, a lost link) does not count
//!   ([`Authority::pause`]). A player put somewhere is judged again once it has arrived,
//!   which its game's states still on the way from where it was are not
//!   ([`Authority::awaited`]).
//! - **Changes of place** (§26.6, [`Authority::judge_place`]): a state in another place, or
//!   a jump of more than [`TELEPORT`] units that a run does not explain, is taken only by a
//!   way the world has (`passages`: a door, a fast travel, a script's move) or where the
//!   server itself put the player ([`Authority::expect`]: a join, a respawn, a pull back).
//!   Any other is not taken at all: the server goes on as if it had not come (its area, its
//!   stand-in, what the others are sent), and the player is put back. A player's first
//!   state is where the server sends its character. The server's own netbots are let be.
//!   **A way within one place** (§26.296, [`Passages::across`]): a gate or a ladder that ends
//!   a few hundred units from where it begins is no run, no climb, no way through a wall
//!   and no fall: the move is taken as any other trip's ([`Authority::crossing`]).
//!   Test aid `NVF_SERVER_TEST_ANY_MOVE` (the server's): every change of place is taken,
//!   for checks that move a player by its game's test aids.
//!
//! **An admin flying** (`roles`, §26.154): its moves and its states' places are taken as
//! they come ([`Authority::flying`], [`Authority::fly_move`], [`Authority::fly_place`]),
//! and for [`FLY_GRACE`] seconds after it stops (its game's states still flying until it
//! hears so); no fall is kept from a flight.
//!
//! **Lag compensation** (§18.2, P6): a hit's reach or range is judged against where its
//! target stood over the last [`LAG_BACK`] seconds as well as now (the NPCs' places noted
//! each frame, [`Authority::note_npcs`]; a player's from its last states), so a shooter's
//! hit on a target that moved since the shooter saw it is not refused for the distance.
//!
//! Not yet [design, P6's later steps]: a refused move kept from the other players (it
//! still reaches them through the host), the server's own inventories. Test aid
//! `NVF_ONLINE_TEST_FORGE=damage:<times>|speed:<units a second>|rise:<units a second>` makes
//! a client's game forge its hits or its moves (sideways or up), for the checks. Log: `authority: ...`.

use bevy::prelude::*;
use fnv_sim::FormId;
use super::passages::{near, Passages, ARRIVE};
use nvf_net::net::Place;
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, VecDeque};

/// The fastest a player may move, game units a second [design: a sprinting player with
/// speed perks and chems stays under it; the original's run is a few hundred units a
/// second].
pub const MAX_SPEED: f32 = 1200.0;
/// A jump farther than this in one sample is a door's or a fast travel's (units).
pub const TELEPORT: f32 = 4000.0;
/// Seconds after such a jump in which any move is taken [design: the body pushed out of
/// what it landed in, or falling to the ground, is faster than a run; a jump is taken
/// anyway].
pub const SETTLE: f32 = 1.5;
/// A player whose moves are refused this long on end is put back where it last was right
/// (P8: its game is told, `Life::SpawnAt`), at most once in [`PULL_EVERY`] [design;
/// §26.222: 0.75 s and 2 s pulled honest players back for a lag spike or a bump into a
/// wall's corner, so a refusal must last 2 s on end now].
pub const PULL_AFTER: f32 = 2.0;
pub const PULL_EVERY: f32 = 4.0;
/// How far a sample may be beyond [`MAX_SPEED`] over its time (units) [design, §26.222:
/// states that arrive bunched after a lag spike carry a run's distance in almost no time;
/// it was 50].
const SPEED_SLACK: f32 = 200.0;
/// How long a joining player may be heard where its game started before it is sent again
/// to where the server has its character, and how often one is put back for a change of
/// place refused (its loading screen takes a while) [design].
const FIRST_PLACE: f32 = 8.0;
const RETURN_EVERY: f32 = 5.0;
/// The most a player rises in one sample above a climb (units) [design: the game's jump
/// apex is 61.6 above the standing feet (physics.md §6.3); three times that for jump
/// perks and chems].
pub const JUMP_RISE: f32 = 185.0;
/// How fast a player climbs on its feet (units a second) [design: stairs and slopes at a
/// sprint; FNV has no ladders, and lifts and scripts move the player by passages].
pub const CLIMB_SPEED: f32 = 600.0;
/// Feet farther than this above the ground are in the air (units) [design: a step's
/// height and the ray's start above the feet].
pub const GROUND_GAP: f32 = 48.0;
/// Seconds in the air after which a player must have fallen, and how far below where it
/// left the ground [design: a jump lands in 0.85 s (physics.md §6.3); in 2 s a fall from
/// rest drops over 1300 units].
pub const HANGING: f32 = 2.0;
pub const HANG_DROP: f32 = 200.0;
/// How far down the ground is looked for under a player (units): nothing within it is
/// "no collision loaded here", and the player is let be [design].
pub const GROUND_LOOK: f32 = 30_000.0;
/// How high above the feet a move is checked against walls ([`through_wall`]): a
/// player's chest, clear of steps and kerbs [design].
const CHEST: f32 = 64.0;
/// A wall closer than the move's length by less than this is the one the player stands
/// against, not one it went through [design, §26.222: 40, it was 16; a corner or a
/// slope's edge brushed at a run was taken as a wall gone through].
const WALL_SLACK: f32 = 40.0;
/// The collision layers that stop a player walking [design: the solid ones; doors
/// (animated statics), clutter, props and the rest may stand otherwise on the server].
const WALL_LAYERS: [u8; 4] = [fnv_phys::layers::STATIC, fnv_phys::layers::TREES, fnv_phys::layers::INVISIBLE_WALL, fnv_phys::layers::COLLISION_BOX];
/// A player's body for [`propped`]: what lies under it within this of its centre holds it
/// (units) [design: the character's radius, 22 (`fnv_phys` `CharacterParams`), and a
/// little for the pose's blending], looked for from this far above its feet [design: a
/// body whose rounded bottom rests on an edge has its feet up to 30 below that edge].
const FOOTPRINT: f32 = 24.0;
const PROP_ABOVE: f32 = 40.0;
/// The least upward part of the normal of a surface that holds a player [design: a wall
/// beside it does not].
const PROP_NORMAL: f32 = 0.5;
/// A propped player rising or falling slower than this stands (units a second) [design: a
/// fall passes it in a tenth of a second, a walk along a ledge stays under it].
const PROP_STILL: f32 = 120.0;
/// How far aside of a wall a way round it is looked for (units, [`through_wall`]) [design].
const ROUND: [f32; 4] = [48.0, 96.0, 192.0, 384.0];
/// How far from its feet the furniture a player says it uses may be (units) [design].
pub const SEAT_REACH: f32 = 256.0;
/// A player not heard for this long (seconds) is silent: its last state is not judged
/// again [design: ten states at `net::SEND_HZ`].
pub const SILENT: f32 = 0.5;
/// How long on end a player's own word that its game stands still
/// (`net::more_flag::STILL`) is taken for (seconds) [design: a menu left open in mid-jump;
/// longer, it is judged as anyone in the air].
const STILL_MOST: f32 = 60.0;
/// How long the server waits for a player it put somewhere to arrive before its moves are
/// judged again (seconds) [design: a loading screen; 6.7 s was seen].
const AWAIT: f32 = 15.0;
/// How much a hit may be above the weapon's damage and critical damage, for skills,
/// perks, ammunition and sneak criticals [design: generous; it stops a forged hit, not a
/// rounding].
const DAMAGE_MARGIN: f32 = 6.0;
const DAMAGE_FLOOR: f32 = 50.0;
/// The most a body part multiplies a hit by, and the most DT or DR the attacker's side
/// may take off a target [design: generous; the load order's are a few and tens].
const PART_MULT_MAX: f32 = 10.0;
const ARMOUR_TAKEN_MAX: f32 = 200.0;
/// A melee hit's reach margin and a gun's range floor (units): as far as a player's shot
/// flies ([`nvf_play::combat::ONLINE_SHOT_RANGE`]), and what the two may have moved apart
/// while it did [design, §26.309; it was 12,000].
const REACH_MARGIN: f32 = 300.0;
const GUN_RANGE: f32 = nvf_play::combat::ONLINE_SHOT_RANGE + 3000.0;
/// The hits a second a weapon whose shots explode may make besides its shots': one blast
/// strikes everyone near it [design].
const BLAST_TARGETS: f32 = 20.0;
/// How far back a hit's target is looked for (seconds) [design: §18.2, "at most 200 ms
/// back (a setting)"].
pub const LAG_BACK: f32 = 0.2;
/// The NPCs' places are noted at most this often (seconds) for [`LAG_BACK`].
const TRAIL_EVERY: f32 = 0.05;

/// Seconds after an admin stops flying in which its moves are still taken as a flight's
/// [design: its game's states on the way before it hears it, and its landing].
pub const FLY_GRACE: f32 = 3.0;

/// The forging test aid (module notes).
pub const FORGE_ENV: &str = "NVF_ONLINE_TEST_FORGE";

/// The forging test aid's numbers: (damage times, speed).
pub fn forged() -> (Option<f32>, Option<f32>) {
    let Some(v) = nvf_play::online_aid(FORGE_ENV) else { return (None, None) };
    let mut out = (None, None);
    for part in v.split(',') {
        match part.split_once(':') {
            Some(("damage", n)) => out.0 = n.trim().parse().ok(),
            Some(("speed", n)) => out.1 = n.trim().parse().ok(),
            _ => {}
        }
    }
    out
}

/// The forging test aid's rise (`rise:<units a second>`): the client's state rises by it
/// from its first state on (§26.31).
pub fn forged_rise() -> Option<f32> {
    let v = nvf_play::online_aid(FORGE_ENV)?;
    v.split(',').find_map(|part| part.split_once(':').filter(|(k, _)| *k == "rise").and_then(|(_, n)| n.trim().parse().ok()))
}

/// A player's last right move: where, when.
#[derive(Clone, Copy)]
struct Move {
    place: Place,
    feet: [f32; 3],
    at: f32,
    /// Moves are taken until then: it came after a jump (or a change of space).
    settle_until: f32,
    /// Until then it is in a seat or getting off it ([`Footing::seated`]).
    seat_until: f32,
}

/// Where the server put a player ([`Authority::expect`]): there, when, and where it stood
/// then if that was in the same place.
#[derive(Clone, Copy)]
struct Put {
    place: Place,
    feet: [f32; 3],
    at: f32,
    from: Option<[f32; 3]>,
}

impl Put {
    /// Whether feet at `feet` in `place` are the arrival, not a state still on the way
    /// from where the player was: nearer to where it was put than to there (§26.262: such
    /// states were taken as the arrival, and the player judged from the spot it had just
    /// been taken from, and pulled back there again).
    fn arrived(&self, place: Place, feet: [f32; 3]) -> bool {
        let off = |a: [f32; 3]| (a[0] - feet[0]).hypot(a[1] - feet[1]).hypot(a[2] - feet[2]);
        // Not one that arrives higher than a jump above where it was put (§26.31: a flight
        // up is not taken as an arrival).
        near((self.place, self.feet), (place, feet), ARRIVE) && feet[2] - self.feet[2] <= JUMP_RISE && self.from.is_none_or(|f| off(self.feet) <= off(f))
    }
}

/// What holds a player's feet, for [`Authority::check_move`].
#[derive(Clone, Copy, Default)]
pub(in crate::online) struct Footing {
    /// How far above the ground its feet are ([`floor_below`]), `None` in water or where
    /// that is not known.
    pub floor: Option<f32>,
    /// Something holds it beside its centre ([`propped`]).
    pub propped: bool,
    /// It is in a seat ([`SEAT_REACH`] of its feet), or getting on it.
    pub seated: bool,
}

impl From<Option<f32>> for Footing {
    fn from(floor: Option<f32>) -> Footing {
        Footing { floor, ..Default::default() }
    }
}

/// A player in the air: since when, its feet's height when it left the ground, and the
/// highest they were since.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Air {
    since: f32,
    from: f32,
    top: f32,
    /// Where it last stood (its last taken move before it left the ground): where a
    /// player refused for hanging is pulled back to, not a spot up in the air.
    ground: [f32; 3],
}

/// The server's checks (module notes).
#[derive(Default)]
pub struct Authority {
    /// Each player's hits in the last second (when), and its last right move.
    hits: BTreeMap<SessionId, VecDeque<f32>>,
    moves: BTreeMap<SessionId, Move>,
    /// Players whose moves are being refused: since when, and when last pulled back.
    held: BTreeMap<SessionId, (f32, f32)>,
    /// Each player's last state taken (§26.6), where the server last put it and when, and
    /// those whose state is refused: since when, and when last put back.
    at: BTreeMap<SessionId, (Place, [f32; 3], f32)>,
    expected: BTreeMap<SessionId, Put>,
    /// Players whose last state came by a way within its place: which place, and when it
    /// was heard ([`Authority::crossing`]).
    across: BTreeMap<SessionId, (Place, f32)>,
    astray: BTreeMap<SessionId, (f32, f32)>,
    /// Refusals by player and kind: how many, and when last logged.
    refused: BTreeMap<(SessionId, &'static str), (u32, f32)>,
    /// The NPCs' recent places (when, feet), for lag compensation, and when last noted.
    trail: std::collections::HashMap<u32, VecDeque<(f32, [f32; 3])>>,
    trail_at: f32,
    /// Players in the air, and the falls ended (player, height) not yet taken
    /// ([`Authority::falls`]).
    air: BTreeMap<SessionId, Air>,
    landed: Vec<(SessionId, f32)>,
    /// Admins flying, or flying until then ([`FLY_GRACE`]).
    fly_until: BTreeMap<SessionId, f32>,
    /// How long each player's word that its game stands still was taken for since it last
    /// stood on the ground ([`STILL_MOST`]).
    stilled: BTreeMap<SessionId, f32>,
    /// Where each player last was when nothing new was heard from it ([`Authority::pause`]).
    paused: BTreeMap<SessionId, (Place, [f32; 3])>,
}

impl Authority {
    /// Forget players that left.
    pub(in crate::online) fn keep(&mut self, here: impl Fn(SessionId) -> bool) {
        self.hits.retain(|id, _| here(*id));
        self.moves.retain(|id, _| here(*id));
        self.held.retain(|id, _| here(*id));
        self.refused.retain(|(id, _), _| here(*id));
        self.at.retain(|id, _| here(*id));
        self.expected.retain(|id, _| here(*id));
        self.across.retain(|id, _| here(*id));
        self.astray.retain(|id, _| here(*id));
        self.air.retain(|id, _| here(*id));
        self.landed.retain(|(id, _)| here(*id));
        self.fly_until.retain(|id, _| here(*id));
        self.stilled.retain(|id, _| here(*id));
        self.paused.retain(|id, _| here(*id));
    }

    /// Whether player `id`'s moves are a flight's now (module notes): `flies`, whether the
    /// server has it flying (`roles::fly_speed`); a flight just ended is one for
    /// [`FLY_GRACE`] more seconds.
    pub(in crate::online) fn flying(&mut self, id: SessionId, flies: bool, now: f32) -> bool {
        if flies {
            self.fly_until.insert(id, now + FLY_GRACE);
            return true;
        }
        match self.fly_until.get(&id) {
            Some(&until) if now < until => true,
            Some(_) => {
                self.fly_until.remove(&id);
                info!("authority: player {} flies no more: its moves are checked again", id.slot() + 1);
                false
            }
            None => false,
        }
    }

    /// A flying player's move to `feet` in `place` (module notes): taken, and the moves
    /// after it are judged from there, on the ground (no fall from where it flew).
    pub(in crate::online) fn fly_move(&mut self, id: SessionId, place: Place, feet: [f32; 3], now: f32) {
        self.air.remove(&id);
        self.moves.insert(id, Move { place, feet, at: now, settle_until: now, seat_until: now });
        if let Some(h) = self.held.get_mut(&id) {
            h.0 = f32::MAX;
        }
    }

    /// A flying player's state at `feet` in `place` (module notes): taken as where it is,
    /// the changes of place after it judged from there.
    pub(in crate::online) fn fly_place(&mut self, id: SessionId, place: Place, feet: [f32; 3], now: f32) {
        if feet.iter().all(|x| x.is_finite()) {
            self.at.insert(id, (place, feet, now));
            self.astray.remove(&id);
        }
    }

    /// The server puts player `id` at `feet` in `place` (module notes): its arrival there
    /// is right.
    pub(in crate::online) fn expect(&mut self, id: SessionId, place: Place, feet: [f32; 3], now: f32) {
        let from = self.at.get(&id).filter(|a| a.0 == place).map(|a| a.1);
        self.expected.insert(id, Put { place, feet, at: now, from });
    }

    /// Whether the server waits for player `id`, now in `place`, to arrive where it put it
    /// in that same place ([`Put::arrived`]), for at most [`AWAIT`] seconds: its states are
    /// the ones of before, and are not judged; it is held where it last was right.
    pub(in crate::online) fn awaited(&mut self, id: SessionId, place: Place, now: f32) -> bool {
        if !self.expected.get(&id).is_some_and(|e| e.place == place && e.from.is_some() && now - e.at < AWAIT) {
            return false;
        }
        if let Some(m) = self.moves.get_mut(&id) {
            m.at = now;
        }
        self.air.remove(&id);
        if let Some(h) = self.held.get_mut(&id) {
            h.0 = f32::MAX;
        }
        true
    }

    /// A trip by a way within `place` (module notes) that player `id`'s states made: `None`,
    /// none is under way. The stand-in follows the states `delay` seconds behind and may be
    /// drawn between a trip's two ends meanwhile, so till then its moves are not judged and
    /// it is held where it was (`Some(false)`); then it is at `feet`, where the way led, and
    /// that is taken like any other trip's arrival (`Some(true)`).
    pub(in crate::online) fn crossing(&mut self, id: SessionId, place: Place, feet: [f32; 3], delay: f32, now: f32) -> Option<bool> {
        let &(to, at) = self.across.get(&id)?;
        if to != place {
            // Elsewhere since: that is judged by itself.
            self.across.remove(&id);
            return None;
        }
        if now < at + delay {
            return Some(false);
        }
        self.across.remove(&id);
        self.air.remove(&id);
        self.moves.insert(id, Move { place, feet, at: now, settle_until: now + SETTLE, seat_until: now });
        if let Some(h) = self.held.get_mut(&id) {
            h.0 = f32::MAX;
        }
        Some(true)
    }

    /// Player `id`, at `feet` in `place`, was not heard anew for `dt` more seconds (module
    /// notes): they count neither as time in the air nor as time its moves were refused, and
    /// what was judged there stands: whether it was taken. `said`: only its own game says so
    /// (`net::more_flag::STILL`), which is taken for [`STILL_MOST`] seconds. `None`: it is to
    /// be judged ([`Authority::check_move`]), as it is somewhere new or said so for too long.
    pub(in crate::online) fn pause(&mut self, id: SessionId, place: Place, feet: [f32; 3], dt: f32, said: bool) -> Option<bool> {
        if self.paused.insert(id, (place, feet)) != Some((place, feet)) {
            return None;
        }
        if said {
            let t = self.stilled.entry(id).or_insert(0.0);
            if *t >= STILL_MOST {
                return None;
            }
            *t += dt;
        }
        if let Some(a) = self.air.get_mut(&id) {
            a.since += dt;
        }
        if let Some(h) = self.held.get_mut(&id).filter(|h| h.0 != f32::MAX) {
            h.0 += dt;
        }
        Some(self.last(id) == Some((place, feet)))
    }

    /// How far (units) player `id` may have come since it last was right.
    pub(in crate::online) fn room(&self, id: SessionId, now: f32) -> f32 {
        self.moves.get(&id).map_or(0.0, |m| MAX_SPEED * (now - m.at).max(1e-3) + SPEED_SLACK)
    }

    /// Whether the server takes player `id`'s state at `feet` in `place` (module notes).
    /// `passable`: whether the player may pass a door that leads elsewhere (unlocked here,
    /// or its key held: `checks::passable`); `travels`: whether it may fast travel (an
    /// admin, §26.212).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::online) fn judge_place(&mut self, ways: Option<&Passages>, passable: &dyn Fn(FormId) -> bool, travels: bool, id: SessionId, place: Place, feet: [f32; 3], now: f32) -> bool {
        if !feet.iter().all(|x| x.is_finite()) {
            return false;
        }
        let to = (place, feet);
        let mut how = None;
        if self.expected.get(&id).is_some_and(|e| e.arrived(place, feet)) {
            self.expected.remove(&id);
            // The trip's own settling, also a short one in the same place (a pull back).
            self.moves.insert(id, Move { place, feet, at: now, settle_until: now + SETTLE, seat_until: now });
            how = Some("the server put it there");
        }
        let ok = how.is_some()
            || match self.at.get(&id) {
                // The first one: where the server sends it, once it said.
                None => !self.expected.contains_key(&id),
                Some(&(p, f, at)) => {
                    let d = (f[0] - feet[0]).hypot(f[1] - feet[1]);
                    let run = p == place && (d < TELEPORT || d <= MAX_SPEED * (now - at));
                    if let Some(w) = ways.filter(|_| run) {
                        how = w.across((p, f), to, passable);
                        if how.is_some() {
                            self.across.insert(id, (place, now));
                        }
                    }
                    run || {
                        let others: Vec<(Place, [f32; 3])> = self.at.iter().filter(|(o, _)| **o != id).map(|(_, a)| (a.0, a.1)).collect();
                        how = match ways {
                            Some(w) => w.way((p, f), to, &others, passable, travels),
                            None => Some("the world is not read yet"),
                        };
                        how.is_some()
                    }
                }
            };
        if ok {
            if let Some(how) = how {
                info!("authority: player {} is in {place:?} at ({:.0}, {:.0}, {:.0}): {how}", id.slot() + 1, feet[0], feet[1], feet[2]);
            }
            self.at.insert(id, (place, feet, now));
            self.astray.remove(&id);
            return true;
        }
        let from = self.at.get(&id).map_or("nowhere yet".to_string(), |a| format!("{:?} ({:.0}, {:.0}, {:.0})", a.0, a.1[0], a.1[1], a.1[2]));
        let locked = match (ways, self.at.get(&id)) {
            (Some(w), Some(a)) => w.locked_door((a.0, a.1), to, passable),
            _ => false,
        };
        self.refuse(id, "change of place", &format!("{place:?} ({:.0}, {:.0}, {:.0}) from {from}: {}", feet[0], feet[1], feet[2], if locked { "its door is locked, its key not held" } else { "no way there" }), now);
        self.astray.entry(id).or_insert((now, f32::MIN));
        false
    }

    /// Whether player `id`'s states are being refused for where they are.
    pub(in crate::online) fn is_astray(&self, id: SessionId) -> bool {
        self.astray.contains_key(&id)
    }

    /// The players to put back for a change of place refused ([`Authority::judge_place`]):
    /// where the server last had them, or where it is sending them.
    pub(in crate::online) fn returns(&mut self, now: f32) -> Vec<(SessionId, Place, [f32; 3])> {
        let mut out = Vec::new();
        for (&id, (since, put)) in self.astray.iter_mut() {
            // A joining player's game says where it started until the trip is made.
            let (wait, to) = match (self.at.get(&id), self.expected.get(&id)) {
                (Some(a), _) => (PULL_AFTER, (a.0, a.1)),
                (None, Some(e)) => (FIRST_PLACE, (e.place, e.feet)),
                (None, None) => continue,
            };
            if now - *since >= wait && now - *put >= RETURN_EVERY {
                *put = now;
                out.push((id, to.0, to.1));
            }
        }
        for (id, place, feet) in &out {
            self.expect(*id, *place, *feet, now);
        }
        out
    }

    /// Log a refusal (once a second a player and kind, with how many since).
    fn refuse(&mut self, id: SessionId, kind: &'static str, why: &str, now: f32) {
        let e = self.refused.entry((id, kind)).or_insert((0, f32::MIN));
        e.0 += 1;
        if now - e.1 >= 1.0 {
            warn!("authority: player {}'s {kind} refused ({} so far): {why}", id.slot() + 1, e.0);
            e.1 = now;
        }
    }

    /// The NPCs' places now (the server's NPC states), kept [`LAG_BACK`] for lag
    /// compensation (module notes).
    pub(in crate::online) fn note_npcs(&mut self, npcs: &[nvf_net::net::NpcState], now: f32) {
        if now - self.trail_at < TRAIL_EVERY {
            return;
        }
        self.trail_at = now;
        for n in npcs {
            let t = self.trail.entry(n.reference).or_default();
            t.push_back((now, n.feet));
            while t.front().is_some_and(|(at, _)| now - at > LAG_BACK + TRAIL_EVERY) {
                t.pop_front();
            }
        }
        self.trail.retain(|_, t| t.back().is_some_and(|(at, _)| now - at <= LAG_BACK + TRAIL_EVERY));
    }

    /// Where NPC `r` stood over the last [`LAG_BACK`] seconds.
    pub(in crate::online) fn past(&self, r: u32, now: f32) -> Vec<[f32; 3]> {
        self.trail.get(&r).map_or_else(Vec::new, |t| t.iter().filter(|(at, _)| now - at <= LAG_BACK).map(|(_, p)| *p).collect())
    }

    /// Whether player `id`'s hit `h` (sent by its game; `by` its actor here, `shown` the
    /// weapon its state shows in hand, 0 for none; `past` where its target stood over the
    /// last [`LAG_BACK`]) may be taken (module notes).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::online) fn check_hit(&mut self, c: &nvf_play::combat::Combat, world: &fnv_sim::World<'_>, id: SessionId, by: FormId, shown: u32, h: &nvf_play::combat::RelayedHit, past: &[[f32; 3]], now: f32) -> bool {
        match judge_hit(c, world, by, shown, h, past, self.hits.entry(id).or_default(), now) {
            Ok(()) => true,
            Err(why) => {
                self.refuse(id, "hit", &why, now);
                false
            }
        }
    }

    /// Whether player `id`'s move to `feet` in `place` at `now` may be taken (module
    /// notes); a refused one leaves its actor where it last was right.
    /// `walled`: whether the move goes through a wall from where the player last was
    /// right ([`through_wall`], [`Authority::last`]); `footing`: what holds its feet in
    /// the server's physics space.
    pub(in crate::online) fn check_move(&mut self, id: SessionId, place: Place, feet: [f32; 3], now: f32, walled: bool, footing: impl Into<Footing>) -> bool {
        let Footing { floor, propped, seated: in_seat } = footing.into();
        let last = self.moves.get(&id).copied();
        let seated = in_seat || last.is_some_and(|m| m.place == place && now < m.seat_until);
        // On an edge or on someone: on the ground when it keeps its height there; passing
        // it in a fall it is not, and only its time in the air starts over.
        let stands = propped && last.is_some_and(|m| m.place == place && (feet[2] - m.feet[2]).abs() <= PROP_STILL * (now - m.at).max(1e-3));
        // In the air since when (the place's own, a jump or change of place starts over).
        let aloft = !seated && !stands && floor.is_some_and(|f| f > GROUND_GAP);
        let air = match (self.air.get(&id).copied(), aloft) {
            (_, false) => None,
            (Some(a), true) if propped && last.is_some_and(|m| m.place == place) => Some(Air { since: now, from: feet[2], top: a.top.max(feet[2]), ground: feet }),
            (Some(a), true) if last.is_some_and(|m| m.place == place && now >= m.settle_until) => Some(Air { top: a.top.max(feet[2]), ..a }),
            (_, true) => Some(Air { since: now, from: feet[2], top: feet[2], ground: last.filter(|m| m.place == place).map_or(feet, |m| m.feet) }),
        };
        // (taken, a jump, why not)
        let (ok, jump, why) = match last {
            None => (true, true, ""),
            Some(m) if m.place != place => (true, true, ""),
            Some(m) => {
                let d = (feet[0] - m.feet[0]).hypot(feet[1] - m.feet[1]);
                let dt = (now - m.at).max(1e-3);
                let walled = walled && !seated;
                let free = d >= TELEPORT || now < m.settle_until;
                let fast = d > MAX_SPEED * dt + SPEED_SLACK;
                // A rise is judged while settling too (only a teleport's jump is free of
                // it): otherwise each pull back would let a flight up on for SETTLE seconds.
                let rise = d < TELEPORT && feet[2] - m.feet[2] > JUMP_RISE + CLIMB_SPEED * dt;
                let hang = air.is_some_and(|a| now - a.since >= HANGING && feet[2] > a.from - HANG_DROP);
                let why = if free {
                    "rise"
                } else if fast {
                    "fast"
                } else if walled {
                    "wall"
                } else if rise {
                    "rise"
                } else {
                    "hang"
                };
                ((free && !rise) || (!fast && !walled && !rise && !hang), d >= TELEPORT, why)
            }
        };
        if ok {
            // A fall ended (more than a jump's): kept for the server's fall damage; a
            // change of place forgets it.
            match (self.air.get(&id).copied(), air) {
                (Some(a), None) if !jump && floor.is_some() && a.top - feet[2] > JUMP_RISE => self.landed.push((id, a.top - feet[2])),
                _ => {}
            }
            match air {
                Some(a) if !jump => self.air.insert(id, a),
                _ => self.air.remove(&id),
            };
            if air.is_none() {
                self.stilled.remove(&id);
            }
            let settle_until = if jump { now + SETTLE } else { last.map_or(0.0, |m| m.settle_until) };
            let seat_until = if in_seat { now + SETTLE } else { last.map_or(0.0, |m| m.seat_until) };
            self.moves.insert(id, Move { place, feet, at: now, settle_until, seat_until });
            if let Some(h) = self.held.get_mut(&id) {
                h.0 = f32::MAX;
            }
        } else if let Some(m) = last {
            let h = self.held.entry(id).or_insert((now, f32::MIN));
            if h.0 == f32::MAX {
                h.0 = now;
            }
            let d = (feet[0] - m.feet[0]).hypot(feet[1] - m.feet[1]);
            let what = match why {
                "wall" => format!("{d:.0} units through a wall"),
                "rise" => format!("{:.0} units up in {:.2} s, more than a jump and a climb", feet[2] - m.feet[2], now - m.at),
                "hang" => format!("{:.1} s in the air, {:.0} units above the ground, not falling", air.map_or(0.0, |a| now - a.since), floor.unwrap_or(0.0)),
                _ => format!("{d:.0} units in {:.2} s, faster than {MAX_SPEED}", now - m.at),
            };
            // Where, so a log says what stands there (§26.262).
            let what = format!("{what}; {place:?} ({:.0}, {:.0}, {:.0}) from ({:.0}, {:.0}, {:.0})", feet[0], feet[1], feet[2], m.feet[0], m.feet[1], m.feet[2]);
            self.refuse(id, "move", &what, now);
            // Hanging: what was taken while it rose is not right either, so it goes back
            // to where it left the ground (a flight up taken bit by bit is undone whole).
            if let (Some(a), "hang") = (air, why) {
                if let Some(m) = self.moves.get_mut(&id) {
                    m.feet = a.ground;
                }
            }
        }
        ok
    }
}

impl Authority {
    /// The falls the players' taken moves ended (player, height from the top of the fall
    /// to where it landed), for the server's fall damage (`hits::falls`).
    pub(in crate::online) fn falls(&mut self) -> Vec<(SessionId, f32)> {
        std::mem::take(&mut self.landed)
    }

    /// Where player `id` last was right (its place and feet), if anywhere yet.
    pub(in crate::online) fn last(&self, id: SessionId) -> Option<(Place, [f32; 3])> {
        self.moves.get(&id).map(|m| (m.place, m.feet))
    }

    /// The players to pull back (module notes, P8): moves refused for [`PULL_AFTER`] seconds
    /// on end, at most once every [`PULL_EVERY`]: where each last was right (its place and
    /// feet), where the server holds its actor.
    pub(in crate::online) fn pull_backs(&mut self, now: f32) -> Vec<(SessionId, Place, [f32; 3])> {
        let mut out = Vec::new();
        for (&id, h) in self.held.iter_mut() {
            if h.0 != f32::MAX && now - h.0 >= PULL_AFTER && now - h.1 >= PULL_EVERY {
                if let Some(m) = self.moves.get(&id) {
                    out.push((id, m.place, m.feet));
                    *h = (f32::MAX, now);
                }
            }
        }
        out
    }
}

/// Whether a move from `from` to `to` goes through a wall of the server's collision in
/// physics space `space` (module notes): a ray at [`CHEST`] height between them, against
/// [`WALL_LAYERS`] alone, meets one short of the end by more than [`WALL_SLACK`], and so
/// does every way round ([`ways_round`]) no longer than `room`, how far the player may
/// have come ([`Authority::room`]). Where the server has no collision loaded, nothing is
/// in the way.
pub(in crate::online) fn through_wall(phys: &mut nvf_play::phys::PhysState, space: u8, from: [f32; 3], to: [f32; 3], room: f32) -> bool {
    let up = |p: [f32; 3]| [p[0], p[1], p[2] + CHEST];
    let (a, b) = (up(from), up(to));
    let mut clear = |a, b, slack| !walled(phys, space, a, b, slack, true, None);
    // To a corner next to no slack: the way goes on from it.
    !clear(a, b, WALL_SLACK) && !ways_round(a, b, room).into_iter().any(|c| clear(a, c, 1.0) && clear(c, b, WALL_SLACK))
}

/// The corners a player may have turned between `a` and `b`, the way over each no longer
/// than `room` across: above or below one of the ends (a drop off a ledge, a jump onto
/// one: straight between them the ledge itself is in the way), and beside the way at its
/// start, middle and end ([`ROUND`]): a state late or lost, or one refused before, leaves a
/// building's corner between where the player last was right and where it is now, and it
/// was refused from then on however it went (§26.262).
fn ways_round(a: [f32; 3], b: [f32; 3], room: f32) -> Vec<[f32; 3]> {
    let across = |p: [f32; 3], q: [f32; 3]| (p[0] - q[0]).hypot(p[1] - q[1]);
    let d = across(a, b);
    let mut out = vec![[b[0], b[1], a[2]], [a[0], a[1], b[2]]];
    if d >= 1.0 {
        let side = [(a[1] - b[1]) / d, (b[0] - a[0]) / d];
        for off in ROUND.into_iter().flat_map(|r| [r, -r]) {
            out.extend([0.0, 0.5, 1.0].map(|t| [a[0] + (b[0] - a[0]) * t + side[0] * off, a[1] + (b[1] - a[1]) * t + side[1] * off, a[2] + (b[2] - a[2]) * t]));
        }
    }
    out.retain(|c| across(a, *c) + across(*c, b) <= room.max(d));
    out
}

/// Whether a wall of the server's collision in physics space `space` stands between `a`
/// and `b` ([`WALL_LAYERS`] alone, doors, clutter and props left out), short of `b` by
/// more than `slack`; `terrain`: the ground leaves nothing in the way (a move's ray at
/// chest height), else the ground counts too (a shot over a hill: `hits`). Where the
/// server has no collision loaded, nothing is in the way. `aimed`: the reference looked
/// for at `b`, whose own collision is no wall before it.
pub(in crate::online) fn walled(phys: &mut nvf_play::phys::PhysState, space: u8, a: [f32; 3], b: [f32; 3], slack: f32, no_terrain: bool, aimed: Option<FormId>) -> bool {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len < slack {
        return false;
    }
    let dir = [d[0] / len, d[1] / len, d[2] / len];
    let others: Vec<u8> = (0..=u8::MAX).filter(|l| !WALL_LAYERS.contains(l)).collect();
    let exclude = aimed.map(|r| fnv_phys::Key::Ref(r.0)).into_iter().collect();
    let filter = fnv_phys::Filter { exclude, no_terrain, no_dynamic: true, no_actors: true, exclude_layers: fnv_phys::layers::LayerSet::from_layers(&others), space };
    phys.world.update_queries();
    phys.world.queries().ray(a, dir, len, &filter).is_some_and(|h| h.distance < len - slack)
}

/// How far above the ground of the server's physics space `space` feet at `feet` are
/// (module notes): a ray down from a little above them against everything solid but
/// actors (a crate stood on counts, the ground too). `None` in water (its surface above
/// the feet less [`GROUND_GAP`]) or with nothing below within [`GROUND_LOOK`]: no
/// collision loaded there.
pub(in crate::online) fn floor_below(phys: &mut nvf_play::phys::PhysState, space: u8, feet: [f32; 3]) -> Option<f32> {
    let filter = fnv_phys::Filter { no_actors: true, space, ..Default::default() };
    phys.world.update_queries();
    let q = phys.world.queries();
    if q.water_surface_for(feet).is_some_and(|w| w > feet[2] - GROUND_GAP) {
        return None;
    }
    const ABOVE: f32 = 20.0;
    q.ray([feet[0], feet[1], feet[2] + ABOVE], [0.0, 0.0, -1.0], GROUND_LOOK, &filter).map(|h| (h.distance - ABOVE).max(0.0))
}

/// Whether something holds a player at `feet` in physics space `space` beside its centre
/// (module notes): a surface facing up ([`PROP_NORMAL`]) within [`GROUND_GAP`] under its
/// feet, or up to [`PROP_ABOVE`] over them, anywhere in its [`FOOTPRINT`]; another actor
/// counts, its own (`own`: the references it is known by here) does not. A character
/// stands on an edge with its centre in the air, where the ray of [`floor_below`] goes past
/// what it stands on [observed: `tests::a_character_on_an_edge_is_held`]. `turn`
/// (radians) turns the rays, so one frame's gaps between them are not the next's.
pub(in crate::online) fn propped(phys: &mut nvf_play::phys::PhysState, space: u8, feet: [f32; 3], own: &[u32], turn: f32) -> bool {
    let exclude = own.iter().flat_map(|&r| [fnv_phys::Key::Character(r), fnv_phys::Key::Actor(r)]).collect();
    let filter = fnv_phys::Filter { exclude, exclude_layers: fnv_phys::layers::character_ignores(), space, ..Default::default() };
    phys.world.update_queries();
    let q = phys.world.queries();
    footprint(turn).any(|[x, y]| {
        // A hit at the ray's start is a solid it starts in (a wall beside the player).
        q.ray([feet[0] + x, feet[1] + y, feet[2] + PROP_ABOVE], [0.0, 0.0, -1.0], PROP_ABOVE + GROUND_GAP, &filter).is_some_and(|h| h.distance > 0.01 && h.normal[2] >= PROP_NORMAL)
    })
}

/// Points over a player's [`FOOTPRINT`], from its centre: the centre and three rings.
fn footprint(turn: f32) -> impl Iterator<Item = [f32; 2]> {
    const AROUND: u8 = 16;
    let rings = (1..=3u8).flat_map(move |ring| {
        let r = FOOTPRINT * f32::from(ring) / 3.0;
        (0..AROUND).map(move |i| {
            let (s, c) = (turn + std::f32::consts::TAU * f32::from(i) / f32::from(AROUND)).sin_cos();
            [r * c, r * s]
        })
    });
    std::iter::once([0.0, 0.0]).chain(rings)
}

/// The most damage the explosion of a shot or throw of `w` does, with any ammunition it
/// takes; `None` when nothing it fires explodes.
fn blast_damage(forms: &fnv_combat::data::CombatForms, w: &fnv_combat::data::WeaponStats) -> Option<f32> {
    let of = |ammo| forms.chain_with(FormId(0), w, ammo).explosion.and_then(|e| forms.explosions.get(&e)).map(|x| x.damage.max(0.0));
    forms.ammo_choices(w).into_iter().map(Some).chain([None]).filter_map(of).reduce(f32::max)
}

/// [`Authority::check_hit`]'s rules; `times` the player's recent hits.
#[allow(clippy::too_many_arguments)]
fn judge_hit(c: &nvf_play::combat::Combat, world: &fnv_sim::World<'_>, by: FormId, shown: u32, h: &nvf_play::combat::RelayedHit, past: &[[f32; 3]], times: &mut VecDeque<f32>, now: f32) -> Result<(), String> {
    let weapon = h.weapon.or(c.fists_id());
    let Some(ws) = weapon.and_then(|w| c.forms.weapons.get(&w)) else {
        return Err(format!("{:?} is no weapon", h.weapon));
    };
    let anim = ws.anim_type.as_deref().unwrap_or("");
    // "Grenade Throw (1 Hand)", "Land Mine (1 Hand)", "Mine Drop (1 Hand)", "Thrown (1 Hand)".
    let thrown = anim.contains("Throw") || anim.contains("Mine");
    // The blast of what it fires or throws: next to all of a grenade's damage is its
    // explosion's, not the weapon's own, and a blast strikes no body part (location -1).
    let burst = blast_damage(&c.forms, ws).filter(|_| h.location == -1);
    let melee = anim.contains("Melee") || anim.contains("HandToHand") || h.weapon.is_none();
    // The weapon in hand (a thrown weapon or a mine may have left it).
    let in_hand = Some(shown).filter(|&s| s != 0).map(FormId).or(c.fists_id());
    // A rocket may still fly when its launcher has been put away: carried is enough then.
    let carried = || weapon.is_some_and(|w| world.peek(by).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.count(w) > 0));
    if !thrown && weapon != in_hand && !(burst.is_some() && carried()) {
        return Err(format!("hit with {weapon:?}, holding {in_hand:?}"));
    }
    // Damage.
    if !h.dealt.is_finite() || h.dealt < 0.0 {
        return Err(format!("damage {}", h.dealt));
    }
    let most = (ws.base_damage.max(0) as f32 + ws.crit_damage as f32 + burst.unwrap_or(0.0)) * DAMAGE_MARGIN + DAMAGE_FLOOR;
    if h.dealt > most {
        return Err(format!("{:.0} damage, more than {most:.0} for {weapon:?}", h.dealt));
    }
    // Its armour step: no more before armour than the damage could be, a body part's
    // multiplier and the armour the attacker's side takes away within reason.
    if let Some(a) = &h.armour {
        if a.raw * a.part_mult.max(1.0) > most || a.floor_base > most || !(0.0..=PART_MULT_MAX).contains(&a.part_mult) {
            return Err(format!("{:.0} before armour (×{:.1}), more than {most:.0} for {weapon:?}", a.raw, a.part_mult));
        }
        if !(0.0..=ARMOUR_TAKEN_MAX).contains(&a.dt_ignored) || a.dt_mod.add < -ARMOUR_TAKEN_MAX || a.dr_mod.add < -ARMOUR_TAKEN_MAX || a.dt_mod.mul < 0.0 || a.dr_mod.mul < 0.0 {
            return Err(format!("armour taken away: {} DT ignored, DT {:?}, DR {:?}", a.dt_ignored, a.dt_mod, a.dr_mod));
        }
    }
    // Reach or range, from where its actor is here, to where the target is or stood over
    // the last LAG_BACK (lag compensation).
    let at = |r: FormId| world.peek(r).and_then(|s| Some((s.cell?, s.pos))).or_else(|| world.placed.get(r).and_then(|p| Some((p.cell?, p.pos))));
    let space = |c: FormId| world.placed.world_of(c).unwrap_or(c);
    match (at(by), at(h.target)) {
        (Some((c1, p1)), Some((c2, p2))) if space(c1) == space(c2) => {
            let dist = |p2: [f32; 3]| (p1[0] - p2[0]).hypot(p1[1] - p2[1]).hypot(p1[2] - p2[2]);
            let d = past.iter().copied().map(dist).fold(dist(p2), f32::min);
            let reach = if melee { fnv_combat::damage::melee_reach(&c.rules, ws, 1.0) + REACH_MARGIN } else { (ws.max_range * 2.0).max(GUN_RANGE) };
            if d > reach {
                return Err(format!("{} is {d:.0} units away, beyond {reach:.0}", h.target));
            }
        }
        (Some(_), Some(_)) => return Err(format!("{} is in another space", h.target)),
        _ => return Err(format!("{} is not here", h.target)),
    }
    // Rate: shots a second times projectiles, with a margin.
    while times.front().is_some_and(|t| now - t > 1.0) {
        times.pop_front();
    }
    let shots = if ws.automatic && ws.fire_rate > 0.0 { ws.fire_rate } else if ws.attack_shots_per_sec > 0.0 { ws.attack_shots_per_sec } else { 3.0 };
    let most = shots * ws.projectile_count.max(1) as f32 * 2.0 + 3.0 + if burst.is_some() { BLAST_TARGETS } else { 0.0 };
    if times.len() as f32 >= most {
        return Err(format!("{} hits in a second, more than {most:.0}", times.len() + 1));
    }
    times.push_back(now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(n: u8) -> SessionId {
        SessionId::new(n, 1)
    }

    #[test]
    fn a_flight_is_taken_and_checked_again_after_its_grace() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        assert!(a.check_move(who(0), p, [0.0, 0.0, 0.0], 0.0, false, Some(0.0)));
        // Flying: far, fast and high, all taken.
        assert!(a.flying(who(0), true, 1.0));
        a.fly_move(who(0), p, [3000.0, 0.0, 5000.0], 1.0);
        a.fly_place(who(0), p, [3000.0, 0.0, 5000.0], 1.0);
        // Stopped: still a flight for FLY_GRACE seconds, then checked again from where it
        // was last taken, landed with no fall kept.
        assert!(a.flying(who(0), false, 1.0 + FLY_GRACE - 0.5));
        a.fly_move(who(0), p, [3000.0, 0.0, 0.0], 1.0 + FLY_GRACE - 0.5);
        assert!(!a.flying(who(0), false, 1.0 + FLY_GRACE + 0.1));
        assert!(a.check_move(who(0), p, [3100.0, 0.0, 0.0], 1.0 + FLY_GRACE + 0.5, false, Some(0.0)), "a run from where it landed");
        assert!(!a.check_move(who(0), p, [5000.0, 0.0, 0.0], 1.0 + FLY_GRACE + 0.6, false, Some(0.0)), "no flight now");
        assert!(a.falls().is_empty());
    }

    #[test]
    fn a_run_is_taken_a_rush_refused_a_door_taken() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        assert!(a.check_move(who(0), p, [0.0, 0.0, 0.0], 0.0, false, None));
        assert!(a.check_move(who(0), p, [300.0, 0.0, 0.0], 1.0, false, None), "a run");
        assert!(a.check_move(who(0), p, [450.0, 0.0, 0.0], 1.01, false, None), "states bunched after a lag spike (§26.222)");
        assert!(!a.check_move(who(0), p, [2300.0, 0.0, 0.0], 2.0, false, None), "2000 units in a second");
        // Refused: judged from the last right place.
        assert!(a.check_move(who(0), p, [700.0, 0.0, 0.0], 3.0, false, None));
        assert!(a.check_move(who(0), p, [90_000.0, 0.0, 0.0], 3.1, false, None), "a fast travel's jump");
        assert!(a.check_move(who(0), Place::Interior(7), [5.0, 5.0, 0.0], 3.2, false, None), "another place");
        // Settling after the jump: taken for SETTLE seconds, then judged again.
        assert!(a.check_move(who(0), Place::Interior(7), [400.0, 5.0, 0.0], 3.25, false, None), "pushed out where it landed");
        assert!(!a.check_move(who(0), Place::Interior(7), [3400.0, 5.0, 0.0], 5.0, false, None), "a rush once settled");
        // Through a wall (P8): refused at a walking pace too, but not while settling.
        assert!(!a.check_move(who(0), Place::Interior(7), [500.0, 5.0, 0.0], 5.2, true, None), "through a wall");
        assert_eq!(a.last(who(0)), Some((Place::Interior(7), [400.0, 5.0, 0.0])), "held where it last was right");
        assert!(a.check_move(who(0), Place::Interior(8), [0.0, 0.0, 0.0], 5.3, true, None), "another place is a door's trip");
        assert!(a.check_move(who(0), Place::Interior(8), [100.0, 0.0, 0.0], 5.4, true, None), "settling after it");
        assert!(!a.check_move(who(0), Place::Interior(8), [100.0, 0.0, 2000.0], 5.5, false, None), "but not flown up while settling (§26.31)");
    }

    /// A change of place is taken by a way there or the server's word only (§26.6).
    #[test]
    fn a_change_of_place_needs_a_way() {
        let (out, shop) = (Place::Exterior(1), Place::Interior(7));
        let ways = Passages::of(vec![((out, [0.0; 3]), (shop, [50.0, 0.0, 0.0]))], Vec::new(), Vec::new());
        let mut a = Authority::default();
        // Its character's place first: the game's own start is not taken.
        a.expect(who(0), out, [100.0, 0.0, 0.0], 0.0);
        assert!(!a.judge_place(Some(&ways), &|_| true, true, who(0), out, [-60_000.0, 0.0, 0.0], 0.1));
        assert!(a.returns(1.0).is_empty(), "its trip is under way");
        assert_eq!(a.returns(9.0), vec![(who(0), out, [100.0, 0.0, 0.0])], "sent again");
        assert!(a.judge_place(Some(&ways), &|_| true, true, who(0), out, [120.0, 0.0, 0.0], 9.5));
        assert!(!a.is_astray(who(0)));
        // A run, then the door.
        assert!(a.judge_place(Some(&ways), &|_| true, true, who(0), out, [400.0, 0.0, 0.0], 10.0));
        assert!(a.judge_place(Some(&ways), &|_| true, true, who(0), shop, [50.0, 0.0, 0.0], 12.0), "the door");
        // Elsewhere with no way: refused, and put back where it was.
        assert!(!a.judge_place(Some(&ways), &|_| true, true, who(0), Place::Interior(9), [0.0; 3], 13.0));
        assert!(!a.judge_place(Some(&ways), &|_| true, true, who(0), Place::Interior(9), [0.0; 3], 14.0));
        assert!(a.returns(14.0).is_empty(), "not yet (PULL_AFTER)");
        assert_eq!(a.returns(15.0), vec![(who(0), shop, [50.0, 0.0, 0.0])]);
        assert!(a.returns(16.0).is_empty(), "not again so soon");
        assert!(a.judge_place(Some(&ways), &|_| true, true, who(0), shop, [55.0, 0.0, 0.0], 16.0), "back");
        // A jump in one place, then one long silence a run explains.
        assert!(!a.judge_place(Some(&ways), &|_| true, true, who(0), shop, [9_000.0, 0.0, 0.0], 16.1));
        assert!(a.judge_place(Some(&ways), &|_| true, true, who(0), shop, [9_000.0, 0.0, 0.0], 25.0));
        assert!(!a.judge_place(Some(&ways), &|_| true, true, who(0), shop, [f32::NAN, 0.0, 0.0], 26.0));
    }

    /// A ladder whose two ends are in one place (§26.296): taken, no fall down it, and the
    /// same move with no ladder there refused.
    #[test]
    fn a_door_within_one_place_is_taken() {
        let dam = Place::Exterior(1);
        let (foot, top) = ([0.0, 0.0, 0.0], [180.0, 0.0, 1310.0]);
        let ways = Passages::of(vec![((dam, foot), (dam, top)), ((dam, top), (dam, foot))], Vec::new(), Vec::new());
        let mut a = Authority::default();
        let go = |a: &mut Authority, ways: &Passages, feet, now| a.judge_place(Some(ways), &|_| true, false, who(0), dam, feet, now);
        assert!(go(&mut a, &ways, foot, 0.0));
        assert_eq!(a.crossing(who(0), dam, foot, 0.1, 0.0), None);
        assert!(a.check_move(who(0), dam, foot, 0.0, false, Some(0.0)));
        // Up.
        assert!(go(&mut a, &ways, top, 5.0));
        assert_eq!(a.crossing(who(0), dam, [90.0, 0.0, 600.0], 0.1, 5.05), Some(false), "on its way");
        assert_eq!(a.last(who(0)), Some((dam, foot)), "held there");
        assert_eq!(a.crossing(who(0), dam, top, 0.1, 5.11), Some(true));
        assert_eq!(a.crossing(who(0), dam, top, 0.1, 5.15), None, "once");
        assert!(go(&mut a, &ways, [200.0, 0.0, 1310.0], 5.2));
        assert!(a.check_move(who(0), dam, [200.0, 0.0, 1310.0], 5.2, true, Some(0.0)), "judged from its top on");
        // Down again: no fall.
        assert!(go(&mut a, &ways, foot, 9.0));
        assert_eq!(a.crossing(who(0), dam, foot, 0.1, 9.11), Some(true));
        assert!(a.check_move(who(0), dam, foot, 9.2, false, Some(0.0)));
        assert!(a.falls().is_empty());
        // No ladder there: from the foot, a tenth of a second before.
        assert!(a.check_move(who(0), dam, foot, 12.0, false, Some(0.0)));
        assert!(go(&mut a, &Passages::default(), top, 12.0));
        assert_eq!(a.crossing(who(0), dam, top, 0.1, 12.11), None);
        assert!(!a.check_move(who(0), dam, top, 12.11, false, Some(0.0)));
    }

    /// A door that leads elsewhere is no way while it is locked to the player (§26.20).
    #[test]
    fn a_locked_door_is_no_way() {
        let (out, shop) = (Place::Exterior(1), Place::Interior(7));
        let ways = Passages::of(vec![((out, [0.0; 3]), (shop, [50.0, 0.0, 0.0]))], Vec::new(), Vec::new());
        let mut a = Authority::default();
        assert!(a.judge_place(Some(&ways), &|_| false, true, who(0), out, [100.0, 0.0, 0.0], 0.0));
        assert!(!a.judge_place(Some(&ways), &|_| false, true, who(0), shop, [50.0, 0.0, 0.0], 1.0), "locked, no key");
        assert!(a.judge_place(Some(&ways), &|_| true, true, who(0), shop, [50.0, 0.0, 0.0], 2.0), "unlocked, or its key held");
    }

    /// A grenade's damage is its explosion's, the weapon's own is 1 (§26.9).
    #[test]
    fn a_grenades_damage_is_its_explosions() {
        use fnv_combat::data::{CombatForms, ExplosionStats, ProjectileStats, WeaponStats};
        let mut f = CombatForms::default();
        f.explosions.insert(FormId(3), ExplosionStats { damage: 125.0, ..Default::default() });
        f.projectiles.insert(FormId(2), ProjectileStats { explosion: Some(FormId(3)), flags: vec!["Explosion".into()], ..Default::default() });
        f.projectiles.insert(FormId(4), ProjectileStats::default());
        let grenade = WeaponStats { base_damage: 1, projectile: Some(FormId(2)), ..Default::default() };
        assert_eq!(blast_damage(&f, &grenade), Some(125.0));
        assert_eq!(blast_damage(&f, &WeaponStats { projectile: Some(FormId(4)), ..Default::default() }), None, "a gun's shot does not explode");
    }

    /// Lag compensation: the NPCs' places of the last LAG_BACK seconds are kept, no older.
    #[test]
    fn an_npcs_recent_places_are_kept_for_a_hits_target() {
        let mut a = Authority::default();
        let npc = |x: f32| nvf_net::net::NpcState { reference: 0x1234, feet: [x, 0.0, 0.0], heading: 0.0, pitch: 0.0, flags: 0, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space: 0, health: 100 };
        for (i, t) in [0.0f32, 0.06, 0.12, 0.18, 0.24, 0.30].into_iter().enumerate() {
            a.note_npcs(&[npc(i as f32 * 100.0)], t);
        }
        a.note_npcs(&[npc(999.0)], 0.31);
        let past = a.past(0x1234, 0.30);
        assert!(past.contains(&[200.0, 0.0, 0.0]) && past.contains(&[500.0, 0.0, 0.0]), "{past:?}");
        assert!(!past.contains(&[0.0, 0.0, 0.0]), "older than LAG_BACK: {past:?}");
        assert!(!past.contains(&[999.0, 0.0, 0.0]), "noted at most every TRAIL_EVERY");
        assert!(a.past(0x9999, 0.30).is_empty());
    }

    /// Upwards (§26.31): a jump and a climb taken, a flight up refused, hanging in the air
    /// refused, a fall taken and kept for its damage.
    #[test]
    fn a_rise_beyond_a_jump_and_hanging_in_the_air_are_refused() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        assert!(a.check_move(who(0), p, [0.0, 0.0, 0.0], 0.0, false, Some(0.0)));
        assert!(a.check_move(who(0), p, [0.0, 0.0, 60.0], 2.0, false, Some(60.0)), "a jump");
        assert!(a.check_move(who(0), p, [0.0, 0.0, 0.0], 2.5, false, Some(0.0)), "landed");
        assert!(a.check_move(who(0), p, [200.0, 0.0, 150.0], 3.0, false, Some(0.0)), "up the stairs");
        assert!(!a.check_move(who(0), p, [200.0, 0.0, 1150.0], 3.1, false, Some(1000.0)), "flown up");
        assert_eq!(a.last(who(0)), Some((p, [200.0, 0.0, 150.0])));
        // A slow rise, then hanging: taken until HANGING seconds in the air.
        assert!(a.check_move(who(0), p, [200.0, 0.0, 300.0], 3.5, false, Some(150.0)));
        assert!(a.check_move(who(0), p, [200.0, 0.0, 400.0], 4.5, false, Some(250.0)));
        assert!(!a.check_move(who(0), p, [200.0, 0.0, 400.0], 5.6, false, Some(250.0)), "hanging");
        assert_eq!(a.last(who(0)), Some((p, [200.0, 0.0, 150.0])), "pulled back to where it left the ground");
        // Falling is free, and the fall is kept: from its top (400) to the ground (-500).
        assert!(a.check_move(who(0), p, [250.0, 0.0, -100.0], 6.0, false, Some(400.0)));
        assert!(a.check_move(who(0), p, [260.0, 0.0, -500.0], 6.3, false, Some(0.0)));
        assert_eq!(a.falls(), vec![(who(0), 900.0)]);
        assert!(a.falls().is_empty());
        // In water or with no ground known: let be.
        assert!(a.check_move(who(0), p, [260.0, 0.0, -400.0], 6.5, false, None));
        assert!(a.check_move(who(0), p, [260.0, 0.0, -400.0], 9.5, false, None));
    }

    #[test]
    fn a_player_whose_moves_stay_refused_is_pulled_back_once_in_a_while() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        assert!(a.check_move(who(0), p, [0.0, 0.0, 0.0], 0.0, false, None));
        assert!(a.check_move(who(0), p, [100.0, 0.0, 0.0], 2.0, false, None));
        // Rushing on from 2.0: refused, and pulled back once it has been refused long enough.
        assert!(!a.check_move(who(0), p, [3000.0, 0.0, 0.0], 2.1, false, None));
        assert!(a.pull_backs(3.5).is_empty(), "not yet: a refusal of 1.4 s is a lag spike's (§26.222)");
        assert!(!a.check_move(who(0), p, [3200.0, 0.0, 0.0], 4.0, false, None));
        assert_eq!(a.pull_backs(4.1), vec![(who(0), p, [100.0, 0.0, 0.0])]);
        assert!(!a.check_move(who(0), p, [4050.0, 0.0, 0.0], 5.0, false, None), "farther than a run of 3 s");
        assert!(a.pull_backs(7.5).is_empty(), "not again so soon");
        // Back where it was right: taken, and nothing to pull.
        assert!(a.check_move(who(0), p, [110.0, 0.0, 0.0], 8.0, false, None));
        assert!(a.pull_backs(14.0).is_empty());
    }

    /// Standing on an edge is standing, falling past one is not (§26.262).
    #[test]
    fn a_player_on_an_edge_does_not_hang() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        let edge = Footing { floor: Some(57.0), propped: true, seated: false };
        assert!(a.check_move(who(0), p, [0.0; 3], 0.0, false, Some(0.0)));
        for i in 1..200 {
            assert!(a.check_move(who(0), p, [10.0, 0.0, 57.0], 0.5 + i as f32 * 0.05, false, edge), "{i}");
        }
        assert!(a.pull_backs(20.0).is_empty() && a.falls().is_empty());
        // Off it, past another edge at a fall's speed: one fall, from the first edge.
        assert!(a.check_move(who(0), p, [40.0, 0.0, 57.0], 10.5, false, Some(557.0)));
        assert!(a.check_move(who(0), p, [40.0, 0.0, -200.0], 11.0, false, edge));
        assert!(a.check_move(who(0), p, [40.0, 0.0, -500.0], 11.3, false, Some(0.0)));
        assert_eq!(a.falls(), vec![(who(0), 557.0)]);
        // In a seat, its own collision is no wall, nor just after it.
        let seat = Footing { floor: Some(60.0), propped: false, seated: true };
        assert!(a.check_move(who(0), p, [100.0, 0.0, -500.0], 11.5, true, seat));
        assert!(a.check_move(who(0), p, [130.0, 0.0, -500.0], 12.0, true, Some(0.0)), "getting off");
        assert!(!a.check_move(who(0), p, [160.0, 0.0, -500.0], 14.0, true, Some(0.0)), "a wall again");
    }

    /// The time nothing new is heard in is no time in the air, but not for ever on the
    /// player's own word (§26.262).
    #[test]
    fn a_silent_player_does_not_hang() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        assert!(a.check_move(who(0), p, [0.0; 3], 0.0, false, Some(0.0)));
        assert!(a.check_move(who(0), p, [0.0, 0.0, 57.0], 0.4, false, Some(57.0)));
        let up = [0.0, 0.0, 57.0];
        assert_eq!(a.pause(who(0), p, up, 0.05, true), None, "judged once more, as the pose may be new");
        for _ in 0..200 {
            assert_eq!(a.pause(who(0), p, up, 0.05, true), Some(true));
        }
        assert!(a.check_move(who(0), p, [0.0, 0.0, 50.0], 10.5, false, Some(50.0)), "the jump goes on");
        let taken = (0..2000).filter(|_| a.pause(who(0), p, up, 0.05, true).is_some()).count();
        assert!((990..=1010).contains(&taken), "a minute in all: {taken}");
        assert_eq!(a.pause(who(0), p, up, 0.05, false), Some(false), "silent: nothing to judge");
        assert_eq!(a.pause(who(0), p, [900.0, 0.0, 0.0], 0.05, false), None, "somewhere new is judged");
    }

    /// A player pulled back is judged again where it arrives, not by its states still on
    /// the way (§26.262).
    #[test]
    fn states_on_the_way_are_no_arrival() {
        let mut a = Authority::default();
        let p = Place::Exterior(1);
        let judge = |a: &mut Authority, feet, now| a.judge_place(None, &|_| true, true, who(0), p, feet, now);
        let (edge, ground) = ([130.0, 0.0, 57.0], [0.0, 0.0, 0.0]);
        assert!(judge(&mut a, edge, 0.0));
        assert!(a.check_move(who(0), p, ground, 0.0, false, Some(0.0)));
        a.expect(who(0), p, ground, 1.0);
        assert!(judge(&mut a, edge, 1.1), "heard, but no arrival");
        assert!(a.awaited(who(0), p, 1.1) && a.awaited(who(0), p, 7.0));
        assert_eq!(a.last(who(0)), Some((p, ground)));
        assert!(judge(&mut a, [5.0, 0.0, 0.0], 7.5));
        assert!(!a.awaited(who(0), p, 7.5), "arrived");
        // One that never goes there is judged again.
        a.expect(who(0), p, [500.0, 0.0, 0.0], 10.0);
        assert!(a.awaited(who(0), p, 10.0 + AWAIT - 0.1) && !a.awaited(who(0), p, 10.0 + AWAIT));
    }

    /// A physics world of upright boxes standing on a floor at 0: each its centre across,
    /// its half width and depth, and its height.
    fn boxes(of: &[([f32; 2], [f32; 2], f32)]) -> nvf_play::phys::PhysState {
        use fnv_collide::{CollisionObject, Iso, Motion, Shape};
        let mut phys = nvf_play::phys::PhysState::default();
        let mut add = |form_id: u32, at: [f32; 3], half_extents: [f32; 3]| {
            let shape = Shape::Box { half_extents }.into();
            let o = CollisionObject { node: None, node_block: 0, node_transform: Iso::IDENTITY, body_transform: Iso::IDENTITY, motion: Motion::Static, layer: fnv_phys::layers::STATIC, mass: 0.0, friction: 0.5, restitution: 0.4, shape, shell: 0.0, material: None, wind: false };
            phys.world.add_ref(&fnv_phys::RefPose { form_id, position: at, rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 }, &[o]);
        };
        add(1, [0.0, 0.0, -10.0], [2000.0, 2000.0, 10.0]);
        for (i, (at, half, height)) in (2u32..).zip(of) {
            add(i, [at[0], at[1], height / 2.0], [half[0], half[1], height / 2.0]);
        }
        phys
    }

    /// The game's own character stands on a crate's edge with its centre past it, where
    /// the ray under its centre finds only the floor: something holds it (§26.262). A wall
    /// beside a player in the air does not.
    #[test]
    fn a_character_on_an_edge_is_held() {
        // A crate 57 high whose edge is at x 0, and a wall 300 high from x 500.
        let mut phys = boxes(&[([-50.0, 0.0], [50.0, 200.0], 57.0), ([510.0, 0.0], [10.0, 200.0], 300.0)]);
        let mut c = phys.world.add_character(7, fnv_phys::CharacterParams::default(), [5.0, 0.0, 60.0]);
        for _ in 0..240 {
            phys.world.move_character(&mut c, fnv_phys::CharacterInput::default());
            phys.world.step();
        }
        assert!(c.grounded && c.feet[2] > GROUND_GAP, "stands on the edge: {:?}", c.feet);
        assert!(floor_below(&mut phys, 0, c.feet).is_some_and(|f| f > GROUND_GAP), "its centre is over the floor");
        for turn in 0..20 {
            assert!(propped(&mut phys, 0, c.feet, &[7], turn as f32 * 0.05), "{turn}");
        }
        assert!(!propped(&mut phys, 0, [478.5, 0.0, 100.0], &[7], 0.0), "beside a wall");
        assert!(!propped(&mut phys, 0, [200.0, 0.0, 100.0], &[7], 0.0), "in the air");
        // Its own character does not hold it, someone else's does.
        let over = [c.feet[0], c.feet[1], c.feet[2] + c.params.height + 5.0];
        assert!(!propped(&mut phys, 0, over, &[7], 0.0) && propped(&mut phys, 0, over, &[8], 0.0));
    }

    /// A wall is gone through when no way round it fits in the time (§26.262).
    #[test]
    fn a_corner_is_gone_round_a_wall_is_not() {
        // A wall across x 0, from y -1000 to y 100.
        let mut phys = boxes(&[([0.0, -450.0], [10.0, 550.0], 300.0)]);
        let (from, to) = ([-60.0, 60.0, 0.0], [60.0, 60.0, 0.0]);
        assert!(through_wall(&mut phys, 0, from, to, 130.0), "no time for its corner");
        assert!(!through_wall(&mut phys, 0, from, to, 400.0), "round its corner");
        assert!(through_wall(&mut phys, 0, [-60.0, -500.0, 0.0], [60.0, -500.0, 0.0], 400.0), "its corner too far");
        // Off a ledge: down past its edge, not through it.
        let mut phys = boxes(&[([-500.0, 0.0], [500.0, 500.0], 200.0)]);
        assert!(!through_wall(&mut phys, 0, [-60.0, 0.0, 200.0], [30.0, 0.0, 20.0], 240.0));
        // Ways round: none longer than the player may have come.
        let (a, b) = ([0.0, 0.0, CHEST], [100.0, 0.0, CHEST]);
        assert!(ways_round(a, b, 100.0).iter().all(|c| c[1] == 0.0), "straight on only");
        assert!(ways_round(a, b, 300.0).iter().any(|c| c[1].abs() == 96.0));
        assert!(!ways_round(a, b, 300.0).iter().any(|c| c[1].abs() >= 192.0));
        // The footprint: inside its radius, all round.
        let pts: Vec<[f32; 2]> = footprint(0.3).collect();
        assert!(pts.iter().all(|p| p[0].hypot(p[1]) <= FOOTPRINT + 0.01) && pts.len() == 49);
        assert!(pts.iter().any(|p| p[0] > 20.0) && pts.iter().any(|p| p[0] < -20.0));
    }

    /// A big thing (a wreck) is no wall before itself, seen from the front or over its top,
    /// and is looked for all over it; a wall before all of it is one (§26.283).
    #[test]
    fn a_big_thing_is_no_wall_before_itself() {
        use crate::online::server::hits::{blast_walled, out_of_sight};
        // A wreck 600 long, 240 deep and 120 high, and a wall 300 high 100 before one half.
        let mut phys = boxes(&[([0.0, 0.0], [300.0, 120.0], 120.0), ([-200.0, -300.0], [200.0, 10.0], 300.0)]);
        let (wreck, placed) = (FormId(2), [0.0, 0.0, 0.0]);
        let shooter = [100.0, -600.0, 0.0];
        assert!(out_of_sight(&mut phys, 0, shooter, FormId(9), &[placed]), "something else inside it is behind it");
        assert!(!out_of_sight(&mut phys, 0, shooter, wreck, &[placed]));
        assert!(!blast_walled(&mut phys, 0, [100.0, -200.0, 10.0], wreck, &[placed]), "a blast before it");
        // Its middle is hidden, its other half is not.
        assert!(!out_of_sight(&mut phys, 0, [-20.0, -400.0, 0.0], wreck, &[placed]));
        // Wholly behind a wall.
        let mut phys = boxes(&[([0.0, 0.0], [300.0, 120.0], 120.0), ([0.0, -300.0], [900.0, 10.0], 600.0)]);
        assert!(out_of_sight(&mut phys, 0, shooter, wreck, &[placed]));
        assert!(blast_walled(&mut phys, 0, [100.0, -400.0, 10.0], wreck, &[placed]));
    }

    #[test]
    #[cfg_attr(not(feature = "online-test-aids"), ignore = "a build without the online test aids reads none")]
    fn the_forging_aid_reads_its_numbers() {
        std::env::set_var(FORGE_ENV, "damage:50,speed:3000");
        assert_eq!(forged(), (Some(50.0), Some(3000.0)));
        std::env::remove_var(FORGE_ENV);
        assert_eq!(forged(), (None, None));
    }
}
