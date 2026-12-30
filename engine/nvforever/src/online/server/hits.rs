//! An online server judges a player's own hits by its own rules (private fork,
//! docs/design/online-server.md §26.22). Before, a client's game reckoned each hit and the
//! server took its damage up to six times what the weapon deals (`authority`), with its
//! range and rate checked: a forged client dealt six times the damage, shot through walls
//! and fired with no ammunition. Now, after `authority`'s checks [design]:
//!
//! - **Line of sight.** A hit's target is seen from the shooter's eyes, where the server
//!   holds its actor, by a ray against the server's own collision in the player's area (its
//!   walls, rocks and the ground; doors, clutter and props left out, as `authority`'s moves:
//!   the server's copies of those may stand otherwise): to the target's body now or where it
//!   stood over the last moments (lag compensation), from standing or crouching height.
//!   From where the shooter stands now, or stood when the shot must have left (its way
//!   over its projectile's speed, [`Hits::shot_from`], §26.314): a far shot flies for
//!   seconds, and a player who had stepped behind cover meanwhile lost its hit.
//!   A blow is the same at its short range. A blast's hit (location -1) carries where it
//!   went off (§26.37): the target near it (its explosion's radius) and not walled off
//!   from it; a shot's blast (not a throw's or a mine's) where the shooter's shot could
//!   reach from where it stood lately or when it fired. A thing (a car, a barrel) is looked
//!   for all over its collision and is no wall before itself ([`aims`], §26.283).
//! - **Ammunition.** A shot's hit (a gun's: not a blow, not a throw) costs its share of the
//!   weapon's Ammo Use (its rounds over its projectiles). It is paid out of what the player
//!   spent, as its intents told the server (`characters`, which takes it off the stand-in);
//!   a hit not paid so (it comes before its intents, which wait a second, `holdings::HOLD`)
//!   the server spends off the stand-in itself at once (and the player's intents of those
//!   rounds, when they come, do not take them again); with none paid and none held, the hit
//!   is refused. So each hit costs a round the player holds, told or not. A blast's hits cost
//!   nothing more (one shot strikes many) but need the ammunition held or paid. A thrown
//!   weapon or a mine: held, or spent within [`THROWN_WINDOW`]. A player in godmode, now or
//!   a moment ago (`Kept::god_lately`), pays nothing: its game spends no rounds, and the
//!   ones the server took for its hits parted the two inventories (§26.281).
//! - **Damage by the game's rules** on the player's character as the game's player
//!   (`characters::as_character`, `nvf_play::combat::rules_hit`): the weapon's damage, its
//!   condition on the stand-in, the character's skill, Strength, Luck, arms and perks, the
//!   ammunition's effects (the most of the kinds held), the body part at the hit's location
//!   (the target's own, else the most of that location), a power attack's multiplier when
//!   the state shows one and the swing is fresh (one power swing each [`POWER_GAP`], its
//!   hits within a second), a sneak attack's when the player sneaked a while
//!   ([`SNEAK_SETTLE`]) and its target does not know of it ([`Hits::knows_of`]: the server's
//!   detection, or a fight lately; the player's game is told the same, `noticed`), §26.37,
//!   and is no player: another player is never sneak attacked (owner, 2026-12-23,
//!   §26.252). The
//!   weapon's figures are with the mods the stand-in's unit has (`intent::MODS`), the
//!   ammunition the kind spent last unless the player reloaded since. The client's hit before
//!   armour, body part multiplier, DT ignored and limb damage are taken up to that, with
//!   [`DAMAGE_SLACK`] for what the server does not see (weapon mods, effects); its health
//!   damage is then the server's own armour step on its actor (`RemoteHit::by_rules`).
//! - **Criticals are the server's** (§26.85). It rolls each hit's itself ([`Hits::roll`],
//!   [`crit_rolled`]) at the chance the game's rules give the character (Luck, its critical
//!   chance effects, the weapon's critical multiplier, an automatic weapon's fire rate, the
//!   attacker's and the target's perks; VATS' bonus not counted, the server cannot tell a
//!   VATS shot); a sneak attack it takes is always one, a weapon of critical multiplier 0
//!   never. Each hit (each pellet of a shotgun's, as the player's game relays them) rolls
//!   on its own, as a game's own shots. The client's figure is put to the server's roll
//!   ([`recrit`]): its critical bonus taken out when its game claimed one, then cut to the
//!   rules' non-critical damage, then the rules' bonus added when the server rolled one.
//!
//! Each refusal is logged (`hits: player N's ... refused`, at most once a second a player and
//! kind) and audited (`refused-hit`); a hit taken with less damage than its game reckoned
//! is logged (`hits: ... damage cut`). The server's own netbots are let be, as in
//! `authority`.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_play::combat::RelayedHit;
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, VecDeque};

/// A shooter's eyes above its feet, standing and crouching, and a target's body above its
/// feet (units) [design: about a person's; a ray to any of them is enough].
pub const EYES: [f32; 2] = [110.0, 60.0];
pub const BODY: [f32; 2] = [60.0, 100.0];
/// A wall closer to the target than this is the target's own cover edge, not one between
/// [design].
const SIGHT_SLACK: f32 = 32.0;
/// How far from the middle of a thing's collision box to its sides it is looked for
/// ([`aims`]) [design: near its edges, which may be all of it that is in sight].
const THING_EDGE: f32 = 0.8;
/// How far above the server's own reckoning a hit's damage is taken, and a floor
/// [design: effects the server sees a moment late (a chem whose use is told after the
/// hit), rounding; weapon mods are the stand-in's since §26.37; it stops a forged hit].
pub const DAMAGE_SLACK: f32 = 1.25;
pub const DAMAGE_FLOOR: f32 = 3.0;
/// The most a body part multiplies by where the server knows no part [design].
const PART_MULT_MAX: f32 = 3.0;
/// How many magazines of rounds spent and not hit (misses) are kept to pay later hits
/// [design].
const PAID_CLIPS: f32 = 2.0;
/// A thrown weapon's or mine's hit may come this long after the last one was spent
/// (seconds) [design: a grenade's fuse, a mine lying in wait].
pub const THROWN_WINDOW: f32 = 120.0;
/// A blast's reach over its explosion's radius, and a body's breadth (units) [design:
/// generous; a perk may widen the radius].
const BLAST_REACH_MULT: f32 = 1.5;
const BLAST_REACH_SLACK: f32 = 96.0;
/// A blast's point is moved this far towards what it looks at before its ray, off the
/// surface it went off on (units) [design].
const BLAST_NUDGE: f32 = 24.0;
/// How long a player's places are kept, for its shots still in flight (seconds) [design:
/// the slowest rocket, 1,550 units a second, over `ONLINE_SHOT_RANGE`: 11.6 s], and how
/// often one is noted.
const STOOD_FOR: f32 = 13.0;
const STOOD_EVERY: f32 = 0.25;
/// How far off the reckoned time of a shot a place may be (seconds) [design: the link's
/// delay, the clip's own].
const SHOT_AGE_SLACK: f32 = 0.5;
/// Places nearer to each other than this are one to look from (units) [design].
const SAME_SPOT: f32 = 32.0;
/// A sneak attack: sneaking at least this long before it (seconds) [design: not crouched
/// for the one hit].
pub const SNEAK_SETTLE: f32 = 0.5;
/// A player who struck the other or was struck by it this lately knows of it: no sneak
/// attack on it (seconds) [design].
const FIGHT_MEMORY: f32 = 10.0;
/// The hits on one target this soon after a sneak attack on it are of the same shot (a
/// shotgun's pellets, which come one by one): sneak attacks too (seconds) [design: under the
/// time between two shots of most guns].
const SAME_SHOT: f32 = 0.15;
/// Power attacks: one swing's hits come within [`SAME_SWING`] of its first; swings at most
/// one each [`POWER_GAP`]; a power hit within [`POWER_FRESH`] of its swing's beginning
/// (seconds) [design: about a power swing's length].
const SAME_SWING: f32 = 1.0;
pub const POWER_GAP: f32 = 0.8;
const POWER_FRESH: f32 = 2.5;

/// Where someone stood, and when.
type Trail = VecDeque<(f32, [f32; 3])>;

/// Each player's paid rounds and the server's critical rolls (module notes).
#[derive(Default)]
pub struct Hits {
    /// The server's own dice for the players' criticals (§26.85).
    rng: super::loot::Rng,
    /// Rounds (or throws) paid by the player's spending and not yet hit, by player and
    /// form; below 0, hits not yet paid.
    paid: BTreeMap<(SessionId, u32), f32>,
    /// When a form was last spent by a player.
    spent_at: BTreeMap<(SessionId, u32), f32>,
    /// Refusals by player and kind: how many, and when last logged.
    refused: BTreeMap<(SessionId, &'static str), (u32, f32)>,
    /// Each player's states as they come (§26.37): sneaking since when; its newest attack
    /// (counter, kind, when it began) and reload (counter, when).
    sneak_since: BTreeMap<SessionId, f32>,
    swings: BTreeMap<SessionId, (u16, u8, f32)>,
    reloads: BTreeMap<SessionId, (u16, f32)>,
    /// Each player's power swing last taken: its counter, when it began, its first hit and
    /// the targets it struck.
    power: BTreeMap<SessionId, (u16, f32, f32, Vec<u32>)>,
    /// Hits taken, by (attacker, target) actor: when last.
    struck: BTreeMap<(u32, u32), f32>,
    /// Sneak attacks taken, by (attacker, target) actor: when the last began ([`SAME_SHOT`]).
    sneaked: BTreeMap<(u32, u32), f32>,
    /// Where each player stood over the last [`STOOD_FOR`] seconds, as the server took its
    /// moves (oldest first; [`Hits::stood`]).
    stood: BTreeMap<SessionId, (nvf_net::net::Place, Trail)>,
}

impl Hits {
    /// Forget players that left.
    pub(in crate::online) fn keep(&mut self, here: impl Fn(SessionId) -> bool) {
        self.paid.retain(|(id, _), _| here(*id));
        self.spent_at.retain(|(id, _), _| here(*id));
        self.refused.retain(|(id, _), _| here(*id));
        self.sneak_since.retain(|id, _| here(*id));
        self.swings.retain(|id, _| here(*id));
        self.reloads.retain(|id, _| here(*id));
        self.power.retain(|id, _| here(*id));
        self.stood.retain(|id, _| here(*id));
    }

    /// Player `id` stands at `feet` in `place` at `now`: a move the server took (one refused
    /// is no place to shoot from). Another place starts over.
    pub(in crate::online) fn stood(&mut self, id: SessionId, place: nvf_net::net::Place, feet: [f32; 3], now: f32) {
        let (was, list) = self.stood.entry(id).or_insert_with(|| (place, VecDeque::new()));
        if *was != place {
            *was = place;
            list.clear();
        }
        if list.back().is_none_or(|(t, _)| now - t >= STOOD_EVERY) {
            list.push_back((now, feet));
        }
        while list.front().is_some_and(|(t, _)| now - t > STOOD_FOR) {
            list.pop_front();
        }
    }

    /// Where player `id` stood when a shot of `speeds` (slowest and fastest, units a second)
    /// that reached `point` at `now` left it, newest first: each place its way from which
    /// takes about the time since it was there. None for a shot of no known speed.
    fn shot_from(&self, id: SessionId, point: [f32; 3], speeds: Option<(f32, f32)>, now: f32) -> Vec<[f32; 3]> {
        let (Some((slow, fast)), Some((_, list))) = (speeds, self.stood.get(&id)) else { return Vec::new() };
        list.iter()
            .rev()
            .filter(|(t, p)| {
                let (age, way) = (now - t, dist(*p, point));
                age >= way / fast - SHOT_AGE_SLACK && age <= way / slow + SHOT_AGE_SLACK
            })
            .map(|(_, p)| *p)
            .collect()
    }

    /// Player `id`'s state as it came (§26.37): when it began sneaking, its newest attack
    /// and reload.
    pub(in crate::online) fn observe(&mut self, id: SessionId, s: &nvf_net::net::PlayerState, now: f32) {
        if s.has(nvf_net::net::flag::SNEAKING) {
            self.sneak_since.entry(id).or_insert(now);
        } else {
            self.sneak_since.remove(&id);
        }
        match self.swings.get(&id) {
            Some(&(c, _, _)) if c == s.attacks => {}
            // The first state heard: an attack under way is not known to have begun now.
            None => {
                self.swings.insert(id, (s.attacks, s.attack_kind, f32::MIN));
            }
            Some(_) => {
                self.swings.insert(id, (s.attacks, s.attack_kind, now));
            }
        }
        if self.reloads.get(&id).is_none_or(|&(c, _)| c != s.reloads) {
            self.reloads.insert(id, (s.reloads, now));
        }
    }

    /// Whether player `id`'s power attack is taken for a hit at `now`: a fresh swing
    /// marked a power attack, not sooner than [`POWER_GAP`] after its last (module notes).
    pub(in crate::online) fn power_swing(&mut self, id: SessionId, target: FormId, now: f32) -> Result<(), String> {
        use nvf_net::net::attack;
        let Some(&(c, kind, began)) = self.swings.get(&id) else { return Err("no attack seen".into()) };
        if kind < attack::POWER {
            return Err("its newest attack is no power attack".into());
        }
        if now - began > POWER_FRESH {
            return Err(format!("its power attack began {:.1} s before the hit", (now - began).min(99.0)));
        }
        match self.power.get_mut(&id) {
            Some((pc, _, first, struck)) if *pc == c => {
                if now - *first > SAME_SWING {
                    return Err(format!("one power attack's hits {:.1} s apart", now - *first));
                }
                if struck.contains(&target.0) {
                    return Err("a second hit of one power attack on the same target".into());
                }
                struck.push(target.0);
                Ok(())
            }
            Some((_, was, _, _)) if began - *was < POWER_GAP => Err(format!("power attacks {:.2} s apart, at least {POWER_GAP} s", began - *was)),
            _ => {
                self.power.insert(id, (c, began, now, vec![target.0]));
                Ok(())
            }
        }
    }

    /// How long player `id` has been sneaking at `now` (0: not).
    pub(in crate::online) fn sneaking_for(&self, id: SessionId, now: f32) -> f32 {
        self.sneak_since.get(&id).map_or(0.0, |t| now - t)
    }

    /// Whether `a` struck `b` or `b` struck `a` within [`FIGHT_MEMORY`] of `now`.
    pub(in crate::online) fn fighting(&self, a: FormId, b: FormId, now: f32) -> bool {
        [(a, b), (b, a)].iter().any(|(x, y)| self.struck.get(&(x.0, y.0)).is_some_and(|t| now - t <= FIGHT_MEMORY))
    }

    /// Whether NPC `target` knows of player actor `by`, so that no hit of its on it is a
    /// sneak attack: why, if so.
    pub(in crate::online) fn knows_of(&self, g: &fnv_game::Game, target: FormId, by: FormId, now: f32) -> Option<String> {
        if self.fighting(by, target, now) {
            Some(format!("{target} fought the player in the last {FIGHT_MEMORY:.0} s"))
        } else if g.detection.get(target, by).is_some_and(|d| d.band == fnv_game::detection::Band::Detected) {
            Some(format!("{target} detects the player"))
        } else {
            None
        }
    }

    /// The actors `a` struck or was struck by within [`FIGHT_MEMORY`] of `now`.
    pub(in crate::online) fn foes(&self, a: FormId, now: f32) -> impl Iterator<Item = FormId> + '_ {
        self.struck.iter().filter(move |(_, t)| now - **t <= FIGHT_MEMORY).filter_map(move |(&(x, y), _)| if x == a.0 { Some(FormId(y)) } else { (y == a.0).then_some(FormId(x)) })
    }

    /// Whether a hit at `now` belongs to a sneak attack taken already ([`SAME_SHOT`]).
    fn same_shot(&self, by: FormId, target: FormId, now: f32) -> bool {
        self.sneaked.get(&(by.0, target.0)).is_some_and(|t| now - t <= SAME_SHOT)
    }

    /// Whether `a` struck anyone or was struck by a player within [`FIGHT_MEMORY`] of `now`
    /// (`offline_body`: a fight holds a body in the world).
    pub(in crate::online) fn fought_lately(&self, a: FormId, now: f32) -> bool {
        self.struck.iter().any(|((x, y), t)| (*x == a.0 || *y == a.0) && now - t <= FIGHT_MEMORY)
    }

    /// The kind of `choices` player `id`'s gun is loaded with, as far as the server knows:
    /// the one it spent last, unless it reloaded since (module notes).
    pub(in crate::online) fn loaded(&self, id: SessionId, choices: &[u32]) -> Option<u32> {
        let (form, at) = choices.iter().filter_map(|f| self.spent_at.get(&(id, *f)).map(|t| (*f, *t))).max_by(|a, b| a.1.total_cmp(&b.1))?;
        // Its spend is told a moment after the shots ([`super::holdings::HOLD`]): a reload
        // since the shots it tells may have put in another kind.
        let reloaded = self.reloads.get(&id).is_some_and(|&(_, r)| r > at - super::holdings::HOLD - 0.5);
        (!reloaded).then_some(form)
    }

    /// What the players spent, as their intents told (`Kept::spent_in`).
    pub(in crate::online) fn spent(&mut self, list: Vec<(SessionId, u32, i32)>, now: f32) {
        for (id, form, n) in list {
            *self.paid.entry((id, form)).or_default() += n as f32;
            self.spent_at.insert((id, form), now);
        }
    }

    /// Log and audit a refusal (once a second a player and kind, with how many since).
    pub(in crate::online) fn refuse(&mut self, store: Option<&nvf_store::StoreThread>, id: SessionId, who: &str, kind: &'static str, why: &str, now: f32) {
        let e = self.refused.entry((id, kind)).or_insert((0, f32::MIN));
        e.0 += 1;
        if now - e.1 >= 1.0 {
            warn!("hits: player {} ({who})'s {kind} refused ({} so far): {why}", id.slot() + 1, e.0);
            if let Some(s) = store {
                s.audit("refused-hit", who, &format!("{kind}: {why}"));
            }
            e.1 = now;
        }
    }

    /// A roll for a critical, 0.0 to 100.0 (§26.85).
    pub(in crate::online) fn roll(&mut self) -> f32 {
        self.rng.percent()
    }

    /// Pay a shot's hit: `choices` the weapon's ammunition, each with what the stand-in
    /// holds; `cost` rounds; `cap` the most rounds spent and not hit kept to pay later.
    /// The rounds to take off the stand-in (form, count), or why it is refused.
    /// `loaded` is the kind the weapon holds as far as the server knows (its game's word,
    /// else the kind spent last): that one pays while it can, so a player holding two
    /// kinds is not charged the one it has more of.
    pub(in crate::online) fn pay(&mut self, id: SessionId, choices: &[(u32, i32)], loaded: Option<u32>, cost: f32, cap: f32) -> Result<Option<(u32, i32)>, String> {
        let paid = |h: &Hits, f: u32| h.paid.get(&(id, f)).copied().unwrap_or(0.0);
        let can = |h: &Hits, c: &(u32, i32)| paid(h, c.0) >= cost || c.1 > 0;
        // The kind loaded, else the kind paid most, else one held.
        let of_loaded = choices.iter().find(|c| Some(c.0) == loaded && can(self, c));
        let Some(&(form, held)) = of_loaded.or_else(|| choices.iter().filter(|c| can(self, c)).max_by(|a, b| paid(self, a.0).total_cmp(&paid(self, b.0)).then(a.1.cmp(&b.1)))) else {
            return Err(format!("no ammunition: none of its {} kinds held or spent", choices.len()));
        };
        let p = self.paid.entry((id, form)).or_default();
        *p = p.min(cap) - cost;
        if *p >= -0.001 {
            return Ok(None);
        }
        // Ahead of its spending told: the server spends the rounds itself, at once (a
        // round left unspent would pay a forged hit again).
        let take = ((-*p).ceil() as i32).min(held);
        if take <= 0 {
            *p += cost;
            return Err(format!("no ammunition: {held} of {form:#010X} held, {:.0} rounds hit and not spent", -*p));
        }
        *p += take as f32;
        Ok(Some((form, take)))
    }

    /// Whether a blast's or a throw's hit is paid: `choices` held or spent lately.
    pub(in crate::online) fn has_spent(&self, id: SessionId, choices: &[(u32, i32)], now: f32, window: f32) -> bool {
        choices.iter().any(|(f, n)| *n > 0 || self.paid.get(&(id, *f)).is_some_and(|p| *p > 0.0) || self.spent_at.get(&(id, *f)).is_some_and(|t| now - t <= window))
    }
}

/// Judge player `id`'s hit `h` by the server's rules (module notes), `by` its actor here,
/// `state` its newest state, `history` its states lately (oldest first), `space` the
/// physics space it is in here, `past` where its target stood lately: `Ok` taken (`h` cut
/// to the rules), else the kind and why.
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn judge(
    hits: &mut Hits,
    kept: &mut crate::online::server::characters::Kept,
    c: &nvf_play::combat::Combat,
    sim: &mut nvf_play::sim::SimState,
    rt: &mut nvf_play::script::Runtime,
    mut phys: Option<&mut nvf_play::phys::PhysState>,
    parts: Option<&nvf_play::hitvol::ActorParts>,
    space: Option<u8>,
    (session, by, history): (SessionId, FormId, &[(f32, nvf_net::net::PlayerState)]),
    h: &mut RelayedHit,
    past: &[[f32; 3]],
    now: f32,
) -> Result<(), (&'static str, String)> {
    use nvf_net::net::{attack, flag};
    // Its character is kept by its session (`characters`).
    let id = session;
    let state = history.last().map(|(_, s)| *s);
    let weapon = h.weapon.or(c.fists_id()).ok_or(("hit", "no weapon".to_string()))?;
    let base = c.forms.weapons.get(&weapon).ok_or(("hit", format!("{weapon} is no weapon")))?.clone();
    let name = base.edid.clone().unwrap_or_else(|| "?".into());
    let anim = base.anim_type.as_deref().unwrap_or("");
    let thrown = anim.contains("Throw") || anim.contains("Mine");
    let melee = anim.contains("Melee") || anim.contains("Hand to Hand") || anim.contains("HandToHand") || h.weapon.is_none();
    let blast = h.location == -1;
    let object = h.location == nvf_play::combat::OBJECT_LOCATION;
    // Its mods, as the server's stand-in has them (told by `intent::MODS`, §26.37): the
    // weapon's figures with them on.
    let mods = crate::online::server::characters::mods_held(kept, Some(by), &sim.world, id, weapon);
    let ws = if mods != 0 { base.modded(mods) } else { base.clone() };
    let at = |r: FormId| sim.world.peek(r).map(|s| s.pos).or_else(|| sim.world.placed.get(r).map(|p| p.pos));
    let mut places: Vec<[f32; 3]> = past.to_vec();
    places.extend(at(h.target));
    let shooter_at = at(by);
    if blast {
        // A blast (§26.37): where it went off, near the target and not walled off from it;
        // a shot's (not a throw's or a mine's) where the shooter's shot could reach.
        let Some(point) = h.blast_at else {
            return Err(("hit", format!("blast of {name} on {}: where it went off not told", h.target)));
        };
        if let Some(radius) = blast_radius(&c.forms, &base).filter(|r| *r > 0.0) {
            let reach = radius * BLAST_REACH_MULT + BLAST_REACH_SLACK;
            // A thing's nearest side, not the middle it was placed by.
            let side = phys.as_deref().and_then(|p| p.world.ref_collision_box(h.target.0)).map(|(lo, hi)| dist(std::array::from_fn(|i| point[i].clamp(lo[i], hi[i])), point));
            let far = places.iter().map(|t| dist([t[0], t[1], t[2] + BODY[0]], point)).chain(side).reduce(f32::min);
            if let Some(far) = far.filter(|f| *f > reach) {
                return Err(("hit", format!("blast of {name} on {}: {far:.0} units from it, its reach {reach:.0}", h.target)));
            }
        }
        if let (Some(phys), Some(space)) = (phys.as_deref_mut(), space) {
            if !places.is_empty() && blast_walled(phys, space, point, h.target, &places) {
                return Err(("hit", format!("blast of {name} on {}: a wall between the blast and it", h.target)));
            }
            if !thrown {
                let mut from: Vec<[f32; 3]> = shooter_at.into_iter().chain(history.iter().rev().map(|(_, s)| s.feet)).collect();
                from.extend(hits.shot_from(session, point, shot_speeds(&c.forms, &ws), now));
                let from = spots(from);
                let reached = from.iter().any(|f| EYES.iter().any(|e| !super::authority::walled(phys, space, [f[0], f[1], f[2] + e], point, SIGHT_SLACK, false, Some(h.target))));
                if !from.is_empty() && !reached {
                    return Err(("hit", format!("blast of {name} on {}: it went off where the player's shot could not reach", h.target)));
                }
            }
        }
    } else if let (Some(phys), Some(space), Some(from)) = (phys, space, shooter_at) {
        // Sight: from its eyes to the target's body, now or lately; a shot at an actor also
        // from where it stood when it fired.
        let mut from = vec![from];
        if let (false, false, Some(t)) = (melee, object, places.last()) {
            from.extend(hits.shot_from(session, *t, shot_speeds(&c.forms, &ws), now));
        }
        if !places.is_empty() && spots(from).into_iter().all(|f| out_of_sight(phys, space, f, h.target, &places)) {
            return Err(("hit", format!("{} with {name}: a wall between the player and it", h.target)));
        }
    }
    // Ammunition (a shot's), or the thing thrown.
    let held = |f: u32| crate::online::server::characters::held_by(kept, Some(by), &sim.world, id, f).unwrap_or(0);
    let kinds: Vec<FormId> = c.forms.ammo_choices(&ws);
    if kept.god_lately(id) {
        // Its game spends nothing (module notes).
    } else if thrown {
        let choices = [(weapon.0, held(weapon.0))];
        if !hits.has_spent(session, &choices, now, THROWN_WINDOW) {
            return Err(("hit", format!("thrown {name}: none held or thrown lately")));
        }
    } else if !melee {
        let choices: Vec<(u32, i32)> = kinds.iter().map(|a| (a.0, held(a.0))).collect();
        if !choices.is_empty() {
            if blast {
                if !hits.has_spent(session, &choices, now, THROWN_WINDOW) {
                    return Err(("hit", format!("blast of {name}: no ammunition held or spent")));
                }
            } else {
                let cost = ws.ammo_use.max(1) as f32 / ws.projectile_count.max(1) as f32;
                let cap = ws.clip_size.max(1) as f32 * PAID_CLIPS;
                // The kind loaded: its game's word (§26.77), else the kind spent last.
                let raw: Vec<u32> = choices.iter().map(|c| c.0).collect();
                let named = state.filter(|s| s.weapon == weapon.0).map_or(0, |s| s.ammo);
                let loaded = told_kind(named, &raw).or_else(|| hits.loaded(session, &raw));
                match hits.pay(session, &choices, loaded, cost, cap) {
                    Ok(None) => {}
                    Ok(Some((form, n))) => {
                        // Off its stand-in at once (one side only: the shot spends it; kept
                        // with the character's own save, not an operation of its own).
                        if let Some(inv) = kept.inventory_mut(&mut sim.world, id, Some(by)) {
                            inv.remove(FormId(form), n);
                        }
                        *kept.advanced.entry((id, form)).or_default() += n;
                        // The usual order (a hit comes before its game's word of the shot,
                        // which then counts against this: `Kept::advanced`), so not a warning.
                        debug!("hits: player {} hit with {name} ahead of its game's word of the shot: the server spends {n} of {form:#010X} off its stand-in", id.slot() + 1);
                    }
                    Err(why) => return Err(("hit", format!("{} with {name}: {why}", h.target))),
                }
            }
        }
    }
    hits.struck.retain(|_, t| now - *t <= FIGHT_MEMORY);
    hits.sneaked.retain(|_, t| now - *t <= SAME_SHOT);
    // Damage by the game's rules on its character (not a blast's: its explosion's damage
    // is bounded by `authority`).
    if blast {
        hits.struck.insert((by.0, h.target.0), now);
        return Ok(());
    }
    let side = nvf_play::combat::remote_side(c, parts, sim, by, weapon, h.target, h.location);
    // A sneak attack (§26.37, §26.252): on an NPC, never on a player; sneaking a while, on
    // one that does not know of the player.
    let sneaking = if !rt.game.is_online_actor(h.target) && state.is_some_and(|s| s.has(flag::SNEAKING)) {
        let why = if hits.sneaking_for(session, now) < SNEAK_SETTLE {
            Some(format!("sneaking {:.2} s, at least {SNEAK_SETTLE} s", hits.sneaking_for(session, now)))
        } else if hits.same_shot(by, h.target, now) {
            None
        } else {
            let why = hits.knows_of(&rt.game, h.target, by, now);
            if why.is_none() {
                hits.sneaked.insert((by.0, h.target.0), now);
            }
            why
        };
        // Nothing refused: a hit made crouched is no claim of a sneak attack. One whose
        // damage is above the rules' for it is cut and said so below (`recrit`).
        if let Some(why) = &why {
            debug!("hits: player {}'s hit on {} with {name}, crouched, is no sneak attack: {why}", id.slot() + 1, h.target);
        }
        why.is_none()
    } else {
        false
    };
    // A power attack (§26.37): a fresh swing marked so, not sooner than the last.
    let power = if melee && state.is_some_and(|s| s.attack_kind >= attack::POWER) {
        match hits.power_swing(session, h.target, now) {
            Ok(()) => nvf_play::combat::power_most(c, &ws),
            Err(why) => {
                hits.refuse(kept.store(), session, &kept.name_of(id), "power attack", &format!("on {} with {name}: {why}", h.target), now);
                1.0
            }
        }
    } else {
        1.0
    };
    hits.struck.insert((by.0, h.target.0), now);
    // The ammunition: the kind its game says the weapon loads (its state, §26.77), if that
    // is one of the weapon's and held or paid; else the kind loaded as far as the server
    // knows (the kind spent last, not reloaded since, §26.37); else every kind held or
    // paid, which the hit is fitted to (`fit_kind`).
    let ammo: Vec<Option<FormId>> = {
        let held = |f: u32| crate::online::server::characters::held_by(kept, Some(by), &sim.world, id, f).unwrap_or(0);
        let usable: Vec<FormId> = kinds.iter().copied().filter(|a| held(a.0) > 0 || hits.paid.get(&(session, a.0)).is_some_and(|p| *p > -1.0)).collect();
        let raw: Vec<u32> = usable.iter().map(|a| a.0).collect();
        let named = state.filter(|s| s.weapon == weapon.0).map_or(0, |s| s.ammo);
        match (told_kind(named, &raw), hits.loaded(session, &raw)) {
            (Some(t), _) => vec![Some(FormId(t))],
            (None, Some(l)) => {
                if named != 0 {
                    debug!("hits: player {}'s game names {named:#010X} loaded in {name}, not one held: judged by the kind spent last", id.slot() + 1);
                }
                vec![Some(FormId(l))]
            }
            (None, None) if usable.is_empty() => vec![None],
            (None, None) => usable.into_iter().map(Some).collect(),
        }
    };
    // What its game claimed: a critical of its own roll (an older game's; a game that
    // knows §26.85 rolls none for the hits it relays).
    let claimed = h.critical;
    // One reckoning a kind of ammunition it may have loaded (§26.77); a sneak attack's
    // multiplier in both, the critical only in the critical one.
    let reckon = |critical: bool, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime| -> Result<Vec<fnv_combat::damage::Damage>, String> {
        crate::online::server::characters::as_character(kept, id, Some(by), rt, sim, |g| ammo.iter().map(|&a| nvf_play::combat::rules_hit(c, g, weapon, &ws, &side, h.target, a, critical, sneaking, power)).collect::<Vec<_>>())
            .and_then(|d| if d.is_empty() { Err("no reckoning".to_string()) } else { Ok(d) })
    };
    let plains = reckon(false, sim, rt).map_err(|e| ("hit", e))?;
    // The critical chance does not hang on the ammunition: the most generous kind's.
    let plain = plains[most_generous(&plains)].clone();
    // The server's roll (§26.85).
    let critical = crit_rolled(plain.crit_chance, sneaking, ws.crit_mult, plain.miss, hits.roll());
    let crits = if critical || claimed { Some(reckon(true, sim, rt).map_err(|e| ("hit", e))?) } else { None };
    let part = side.part.as_ref().map(|p| if p.damage_mult > 0.0 { p.damage_mult } else { 1.0 }).or(object.then_some(1.0));
    // The kind loaded unknown (a reload since its last spend told): the kind the client's
    // hit fits, as its game reckoned it (with its own critical if it claimed one), its
    // damage and its armour changes both that kind's; fitting none, the most generous,
    // which `bound` cuts to (§26.77).
    let k = fit_kind(h, if claimed { crits.as_deref().unwrap_or(&plains[..]) } else { &plains[..] }, part, ws.limb_dmg_mult);
    if plains.len() > 1 {
        debug!("hits: player {}'s hit on {} with {name}: the kind loaded is not known; judged as {} of {} kinds", id.slot() + 1, h.target, ammo[k].map_or_else(|| "none".to_string(), |a| a.to_string()), plains.len());
    }
    let crit = crits.as_ref().map(|all| &all[k]);
    if let Some(why) = recrit(h, &plains[k], crit, critical, part, ws.limb_dmg_mult) {
        let who = kept.name_of(id);
        hits.refuse(kept.store(), session, &who, "damage", &format!("on {} with {name}: taken, cut to the rules' damage with their slack ({why})", h.target), now);
    }
    if critical {
        debug!("hits: player {}'s critical on {} with {name}, the server's roll ({:.1} % chance{}{})", id.slot() + 1, h.target, plain.crit_chance, if sneaking { ", a sneak attack" } else { "" }, if claimed { "" } else { "; its game rolled none" });
    }
    let d = match crit.filter(|_| critical) {
        Some(c) => c.clone(),
        None => plains[k].clone(),
    };
    // The limb's damage is the server's (§26.31): its rules' at the body part, as much of
    // it as of the damage taken; the client's is not used.
    let share = h.armour.map_or(1.0, |a| (a.raw / d.armour_in.raw.max(1e-3)).clamp(0.0, 1.0));
    let ours = server_limb(nvf_play::combat::rules_limb(side.part.as_ref(), &d, &ws), share);
    if h.limb.map(|l| (l.condition, l.damage.round())) != ours.map(|l| (l.condition, l.damage.round())) {
        debug!("hits: player {}'s limb damage on {} is the server's: {:?} (its game said {:?})", id.slot() + 1, h.target, ours.map(|l| (l.condition, l.damage)), h.limb.map(|l| (l.condition, l.damage)));
    }
    h.limb = ours;
    Ok(())
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// `all` without those within [`SAME_SPOT`] of one before them: no ray is cast twice from
/// where a player stood still.
fn spots(all: Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    let mut out: Vec<[f32; 3]> = Vec::new();
    for p in all {
        if out.iter().all(|o| dist(*o, p) >= SAME_SPOT) {
            out.push(p);
        }
    }
    out
}

/// The slowest and the fastest (units a second) a shot of `w` flies, with any ammunition it
/// takes and its mods; `None` when it fires nothing of a known speed.
fn shot_speeds(forms: &fnv_combat::data::CombatForms, w: &fnv_combat::data::WeaponStats) -> Option<(f32, f32)> {
    let of = |ammo| forms.chain_with(FormId(0), w, ammo).projectile.and_then(|p| forms.projectiles.get(&p)).map(|p| p.speed).filter(|s| *s > 0.0);
    let (slow, fast) = forms.ammo_choices(w).into_iter().map(Some).chain([None]).filter_map(of).fold((f32::INFINITY, 0.0f32), |(a, b), s| (a.min(s), b.max(s)));
    let mult = w.projectile_speed_mult.unwrap_or(1.0);
    (fast > 0.0).then_some((slow * mult.min(1.0), fast * mult.max(1.0)))
}

/// The widest explosion of what `w` fires or throws, with any ammunition it takes.
fn blast_radius(forms: &fnv_combat::data::CombatForms, w: &fnv_combat::data::WeaponStats) -> Option<f32> {
    let of = |ammo| forms.chain_with(FormId(0), w, ammo).explosion.and_then(|e| forms.explosions.get(&e)).map(|x| x.radius.max(0.0));
    forms.ammo_choices(w).into_iter().map(Some).chain([None]).filter_map(of).reduce(f32::max)
}

/// Where a hit's target is looked for (module notes): a body [`BODY`] above each of its
/// places (`to`, feet); a thing all over its collision's box (its middle, sides, edges and
/// corners, [`THING_EDGE`] of the way), as it may be placed by a point far from what is
/// seen of it (a wreck's middle in the ground, a sign's foot).
fn aims(phys: &nvf_play::phys::PhysState, target: FormId, to: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let bodies = to.iter().flat_map(|t| BODY.map(|b| [t[0], t[1], t[2] + b]));
    let Some((lo, hi)) = phys.world.ref_collision_box(target.0) else { return bodies.collect() };
    let at = |i: usize, k: f32| (lo[i] + hi[i]) / 2.0 + (hi[i] - lo[i]) / 2.0 * k;
    const ACROSS: [f32; 3] = [0.0, THING_EDGE, -THING_EDGE];
    let sides = ACROSS.into_iter().flat_map(|z| ACROSS.into_iter().flat_map(move |y| ACROSS.into_iter().map(move |x| [x, y, z])));
    sides.map(|[x, y, z]| [at(0, x), at(1, y), at(2, z)]).chain(bodies).collect()
}

/// Whether a wall stands between a blast at `point` and all of its `target` (at `to`,
/// feet), in physics space `space` (module notes).
pub(in crate::online) fn blast_walled(phys: &mut nvf_play::phys::PhysState, space: u8, point: [f32; 3], target: FormId, to: &[[f32; 3]]) -> bool {
    !aims(phys, target, to).into_iter().any(|aim| {
        let len = dist(point, aim).max(1e-3);
        let k = (BLAST_NUDGE / len).min(0.5);
        let from = [point[0] + (aim[0] - point[0]) * k, point[1] + (aim[1] - point[1]) * k, point[2] + (aim[2] - point[2]) * k];
        !super::authority::walled(phys, space, from, aim, SIGHT_SLACK, false, Some(target))
    })
}

/// The server's limb hit (`rules`, its rules' at the part) for a hit taken at `share` of
/// the rules' damage.
pub fn server_limb(rules: Option<fnv_game::combat::LimbHit>, share: f32) -> Option<fnv_game::combat::LimbHit> {
    rules.map(|l| fnv_game::combat::LimbHit { damage: l.damage * f64::from(share.clamp(0.0, 1.0)), ..l })
}

/// Whether the server's roll (`roll`, 0 to 100) makes a hit a critical (§26.85): a weapon
/// of critical multiplier 0 never, nor a miss; a sneak attack always; else a roll under
/// the chance (`chance`, percent), as `damage::hit` rolls one.
pub fn crit_rolled(chance: f32, sneaking: bool, crit_mult: f32, miss: bool, roll: f32) -> bool {
    !miss && crit_mult > 0.0 && (sneaking || roll < chance)
}

/// Puts the server's critical (`critical`) into the client's hit `h` (§26.85). `plain` and
/// `crit` are the rules' reckonings of the kind loaded without and with a critical (`crit`
/// `None` when neither the client nor the server has one). Its critical bonus before armour
/// is `crit.raw - plain.raw` (the bonus scaled by the ammunition's Damage Mod, as
/// `damage::hit` adds it), before the ammunition `crit.floor_base - plain.floor_base`.
/// Its game's own bonus (it claimed a critical) is taken out, the rest is cut to the
/// rules' non-critical damage ([`bound`]), then the server's bonus is added. A hit with no
/// armour step (`h.dealt` health damage before armour) takes the bonus times the part's
/// multiplier. `h.critical` is the server's. Why it was cut, if it was.
pub fn recrit(h: &mut RelayedHit, plain: &fnv_combat::damage::Damage, crit: Option<&fnv_combat::damage::Damage>, critical: bool, part: Option<f32>, limb_mult: f32) -> Option<String> {
    let (raw, floor) = crit.map_or((0.0, 0.0), |c| ((c.armour_in.raw - plain.armour_in.raw).max(0.0), (c.armour_in.floor_base - plain.armour_in.floor_base).max(0.0)));
    let pm = part.unwrap_or(1.0);
    let shift = |h: &mut RelayedHit, sign: f32| {
        match h.armour.as_mut() {
            Some(a) => {
                let before = a.raw;
                a.raw = (a.raw + sign * raw).max(0.0);
                a.floor_base = (a.floor_base + sign * floor).max(0.0);
                // The health damage it reckoned goes with it (the server's armour step
                // reckons it again from `raw`).
                if before > 1e-3 {
                    h.dealt *= a.raw / before;
                }
            }
            None => h.dealt = (h.dealt + sign * raw * pm).max(0.0),
        }
    };
    if h.critical {
        shift(h, -1.0);
    }
    let why = bound(h, plain, part, limb_mult);
    if critical {
        shift(h, 1.0);
    }
    h.critical = critical && crit.is_some_and(|c| c.critical);
    why
}

/// Whether a wall stands between the shooter at `from` (feet) and all of its `target` (at
/// `to`, feet), in physics space `space` (module notes).
pub(in crate::online) fn out_of_sight(phys: &mut nvf_play::phys::PhysState, space: u8, from: [f32; 3], target: FormId, to: &[[f32; 3]]) -> bool {
    !aims(phys, target, to).into_iter().any(|aim| EYES.iter().any(|e| !super::authority::walled(phys, space, [from[0], from[1], from[2] + e], aim, SIGHT_SLACK, false, Some(target))))
}

/// The kind of ammunition a player's game names loaded (`named`, its state's; 0: none), if
/// it is one of `usable` (the weapon's kinds the player holds or paid for lately, §26.77).
pub fn told_kind(named: u32, usable: &[u32]) -> Option<u32> {
    (named != 0 && usable.contains(&named)).then_some(named)
}

/// Of `all` (a reckoning a kind of ammunition), the one with the most damage before armour.
pub fn most_generous(all: &[fnv_combat::damage::Damage]) -> usize {
    all.iter().enumerate().max_by(|a, b| a.1.armour_in.raw.total_cmp(&b.1.armour_in.raw)).map_or(0, |(i, _)| i)
}

/// Which of `all` (a reckoning a kind of ammunition the player may have loaded) to judge
/// hit `h` by (§26.77): the first the hit fits whole ([`bound`] cuts nothing: its damage
/// within that kind's and its armour changes no kinder than that kind's), else the most
/// generous ([`most_generous`]), which the hit is then cut to. So an armour-piercing
/// round is never given a hollow point's DT, nor a hollow point an armour-piercing
/// round's.
pub fn fit_kind(h: &RelayedHit, all: &[fnv_combat::damage::Damage], part: Option<f32>, limb_mult: f32) -> usize {
    if all.len() <= 1 {
        return 0;
    }
    all.iter().position(|d| bound(&mut h.clone(), d, part, limb_mult).is_none()).unwrap_or_else(|| most_generous(all))
}

/// The hit `h` the client sent, taken up to the server's own reckoning `d` (module notes):
/// before armour, the body part's multiplier (`part`: the server's, if it knows the part),
/// DT ignored and limb damage. What was cut, in words, if anything.
pub fn bound(h: &mut RelayedHit, d: &fnv_combat::damage::Damage, part: Option<f32>, limb_mult: f32) -> Option<String> {
    let most = |v: f32| v * DAMAGE_SLACK + DAMAGE_FLOOR;
    let mut cut = Vec::new();
    if let Some(a) = h.armour.as_mut() {
        let raw = most(d.armour_in.raw);
        if a.raw > raw || !a.raw.is_finite() {
            cut.push(format!("{:.0} before armour cut to {raw:.0} (the rules give {:.0})", a.raw, d.armour_in.raw));
            a.raw = raw;
        }
        a.floor_base = a.floor_base.min(a.raw);
        let pm = part.unwrap_or(PART_MULT_MAX);
        if a.part_mult > pm * 1.01 || !a.part_mult.is_finite() {
            cut.push(format!("body part ×{:.1}, the part's ×{pm:.1}", a.part_mult));
            a.part_mult = pm;
        }
        if a.dt_ignored > d.armour_in.dt_ignored + 0.5 {
            cut.push(format!("{:.0} DT ignored, the perks ignore {:.0}", a.dt_ignored, d.armour_in.dt_ignored));
            a.dt_ignored = d.armour_in.dt_ignored;
        }
        // The ammunition's DT and DR changes: no more off the armour than its own.
        if a.dt_mod.mul < d.armour_in.dt_mod.mul || a.dt_mod.add < d.armour_in.dt_mod.add || a.dr_mod.mul < d.armour_in.dr_mod.mul || a.dr_mod.add < d.armour_in.dr_mod.add {
            cut.push("its ammunition's armour changes".into());
            (a.dt_mod, a.dr_mod) = (d.armour_in.dt_mod, d.armour_in.dr_mod);
        }
        if a.ignores_armour && !d.armour_in.ignores_armour {
            cut.push("ignores armour".into());
            a.ignores_armour = false;
        }
    }
    // Health damage before armour, the body part's multiplier in (a far hit's or one on
    // an object, with no armour step).
    let dealt = most(d.armour_in.raw * part.unwrap_or(PART_MULT_MAX));
    if h.dealt > dealt || !h.dealt.is_finite() {
        cut.push(format!("{:.0} dealt cut to {dealt:.0} (the rules give at most {:.0})", h.dealt, d.armour_in.raw * part.unwrap_or(PART_MULT_MAX)));
        h.dealt = dealt;
    }
    if let Some(l) = h.limb.as_mut() {
        let limb = most(d.armour_in.raw * limb_mult.max(0.0));
        if l.damage > limb as f64 || !l.damage.is_finite() {
            cut.push(format!("{:.0} limb damage, the rules give {:.0}", l.damage, d.armour_in.raw * limb_mult));
            l.damage = limb as f64;
        }
    }
    (!cut.is_empty()).then(|| cut.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(n: u8) -> SessionId {
        SessionId::new(n, 1)
    }

    /// The server's roll (§26.85): chance 0 never, 100 always, a sneak attack always, a
    /// weapon of critical multiplier 0 never, a miss never.
    #[test]
    fn criticals_are_the_servers_roll() {
        assert!(!crit_rolled(0.0, false, 1.0, false, 0.0), "chance 0: never");
        assert!(crit_rolled(100.0, false, 1.0, false, 99.99), "chance 100: always");
        assert!(crit_rolled(5.0, false, 1.0, false, 4.9) && !crit_rolled(5.0, false, 1.0, false, 5.1));
        assert!(crit_rolled(0.0, true, 1.0, false, 99.0), "a sneak attack: always");
        assert!(!crit_rolled(100.0, true, 0.0, false, 0.0), "critical multiplier 0: never");
        assert!(!crit_rolled(100.0, true, 1.0, true, 0.0), "a miss: never");
        let mut h = Hits::default();
        let n = (0..10_000).filter(|_| crit_rolled(20.0, false, 1.0, false, h.roll())).count();
        assert!((1_700..2_300).contains(&n), "20 % of 10000 rolls: {n}");
    }

    /// The client's figure put to the server's roll (§26.85): a 30 plain hit whose
    /// critical adds 20 (52.5 → with hollow point ×1.75: 35 bonus).
    #[test]
    fn the_hit_takes_the_servers_critical_either_way() {
        use fnv_combat::damage::{ArmourIn, Damage};
        let reckoned = |raw: f32, floor: f32, critical: bool| Damage {
            kind: fnv_combat::damage::AttackKind::Gun,
            base: 30.0,
            modified: 30.0,
            sneak_mult: 1.0,
            part_mult: 1.0,
            crit_chance: 5.0,
            critical,
            crit_bonus: if critical { 20.0 } else { 0.0 },
            raw,
            dt: 0.0,
            dr: 0.0,
            dealt: raw,
            miss: false,
            armour_in: ArmourIn { raw, floor_base: floor, part_mult: 1.0, ..Default::default() },
        };
        let (plain, crit) = (reckoned(52.5, 30.0, false), reckoned(87.5, 50.0, true));
        let shot = |raw: f32, floor: f32, critical: bool| RelayedHit { target: FormId(7), dealt: raw, weapon: None, location: 0, critical, limb: None, armour: Some(ArmourIn { raw, floor_base: floor, part_mult: 1.0, ..Default::default() }), taken: false, blast_at: None };
        // Its game rolled none, the server one: the bonus added.
        let mut h = shot(52.5, 30.0, false);
        assert!(recrit(&mut h, &plain, Some(&crit), true, Some(1.0), 1.0).is_none());
        let a = h.armour.unwrap();
        assert!(h.critical && (a.raw - 87.5).abs() < 1e-3 && (a.floor_base - 50.0).abs() < 1e-3, "{a:?}");
        // Its game rolled one, the server none: the bonus taken out.
        let mut h = shot(87.5, 50.0, true);
        assert!(recrit(&mut h, &plain, Some(&crit), false, Some(1.0), 1.0).is_none());
        let a = h.armour.unwrap();
        assert!(!h.critical && (a.raw - 52.5).abs() < 1e-3 && (a.floor_base - 30.0).abs() < 1e-3, "{a:?}");
        // A forged figure is cut to the plain rules first, then the server's bonus added:
        // 200 claimed with no critical → 52.5 × 1.25 + 3 = 68.6, + 35.
        let mut h = shot(200.0, 200.0, false);
        assert!(recrit(&mut h, &plain, Some(&crit), true, Some(1.0), 1.0).is_some());
        assert!((h.armour.unwrap().raw - (52.5 * DAMAGE_SLACK + DAMAGE_FLOOR + 35.0)).abs() < 1e-2);
        // Neither: as it was.
        let mut h = shot(52.5, 30.0, false);
        assert!(recrit(&mut h, &plain, None, false, Some(1.0), 1.0).is_none());
        assert!(!h.critical && (h.armour.unwrap().raw - 52.5).abs() < 1e-3);
    }

    #[test]
    fn a_limbs_damage_is_the_servers() {
        let rules = fnv_game::combat::LimbHit { condition: 29, health_percent: 0.0, damage: 40.0, points: false };
        assert_eq!(server_limb(Some(rules), 0.5).map(|l| (l.condition, l.damage)), Some((29, 20.0)));
        assert_eq!(server_limb(Some(rules), 3.0).map(|l| l.damage), Some(40.0), "never above the rules'");
        assert!(server_limb(None, 1.0).is_none(), "no part, no limb, whatever the client said");
    }

    #[test]
    fn a_shot_is_paid_by_what_was_spent_then_by_the_stand_in_then_refused() {
        let mut h = Hits::default();
        let ammo = 0xA0;
        // Spent 2, two hits paid.
        h.spent(vec![(who(1), ammo, 2)], 0.0);
        assert_eq!(h.pay(who(1), &[(ammo, 0)], None, 1.0, 24.0), Ok(None));
        assert_eq!(h.pay(who(1), &[(ammo, 0)], None, 1.0, 24.0), Ok(None));
        // None held, none paid: refused.
        assert!(h.pay(who(1), &[(ammo, 0)], None, 1.0, 24.0).is_err());
        // Held but not told: each hit's round is spent off the stand-in at once.
        let held = [(ammo, 10)];
        assert_eq!(h.pay(who(1), &held, None, 1.0, 24.0), Ok(Some((ammo, 1))));
        assert_eq!(h.pay(who(1), &held, None, 1.0, 24.0), Ok(Some((ammo, 1))));
        // A shotgun's pellet: a fifth of a round each, one round spent for five.
        assert_eq!(h.pay(who(1), &[(0xA1, 3)], None, 0.2, 24.0), Ok(Some((0xA1, 1))));
        for _ in 0..4 {
            assert_eq!(h.pay(who(1), &[(0xA1, 2)], None, 0.2, 24.0), Ok(None));
        }
        // Two kinds held: the loaded one pays, not the one it has more of; without it
        // (or with none of it left), the fuller stack as before.
        let two = [(0xC0, 50), (0xC1, 5)];
        assert_eq!(h.pay(who(3), &two, Some(0xC1), 1.0, 24.0), Ok(Some((0xC1, 1))));
        assert_eq!(h.pay(who(3), &two, Some(0xC1), 1.0, 24.0), Ok(Some((0xC1, 1))));
        assert_eq!(h.pay(who(3), &two, None, 1.0, 24.0), Ok(Some((0xC0, 1))));
        assert_eq!(h.pay(who(3), &[(0xC0, 50), (0xC1, 0)], Some(0xC1), 1.0, 24.0), Ok(Some((0xC0, 1))));
        // A blast's or throw's: held or spent lately.
        assert!(h.has_spent(who(1), &held, 0.0, THROWN_WINDOW));
        assert!(!h.has_spent(who(2), &[(0xB0, 0)], 0.0, THROWN_WINDOW));
    }

    /// A power swing is taken fresh and once a [`POWER_GAP`]; one swing's hits within a
    /// second; a sneak attack needs sneaking a while (§26.37).
    #[test]
    fn power_and_sneak_are_the_servers() {
        use nvf_net::net::{attack, flag, Place, PlayerState};
        let mut h = Hits::default();
        let mut s = PlayerState::at(Place::Interior(1), [0.0; 3], 0.0);
        h.observe(who(1), &s, 0.0);
        s.attacks = 1;
        s.attack_kind = attack::POWER;
        h.observe(who(1), &s, 1.0);
        assert_eq!(h.power_swing(who(1), FormId(7), 1.3), Ok(()));
        assert!(h.power_swing(who(1), FormId(7), 1.4).is_err(), "the same swing, the same target again");
        assert_eq!(h.power_swing(who(1), FormId(8), 1.5), Ok(()), "the same swing's second target");
        assert!(h.power_swing(who(1), FormId(9), 2.6).is_err(), "the same swing's hits too far apart");
        s.attacks = 2;
        h.observe(who(1), &s, 1.4);
        assert!(h.power_swing(who(1), FormId(7), 1.6).is_err(), "two power swings 0.4 s apart");
        s.attacks = 3;
        h.observe(who(1), &s, 2.5);
        assert_eq!(h.power_swing(who(1), FormId(7), 2.7), Ok(()));
        assert!(h.power_swing(who(1), FormId(7), 6.0).is_err(), "a hit long after its swing");
        s.attacks = 4;
        s.attack_kind = attack::SWING;
        h.observe(who(1), &s, 7.0);
        assert!(h.power_swing(who(1), FormId(7), 7.2).is_err(), "no power swing");
        // Sneaking: since its first state so.
        s.flags = flag::SNEAKING;
        h.observe(who(1), &s, 10.0);
        assert!(h.sneaking_for(who(1), 10.2) < SNEAK_SETTLE);
        assert!(h.sneaking_for(who(1), 10.6) >= SNEAK_SETTLE);
        s.flags = 0;
        h.observe(who(1), &s, 11.0);
        assert_eq!(h.sneaking_for(who(1), 11.0), 0.0);
        // The pellets of one shot, one by one: the first makes its target know of the
        // player, and the rest are the same sneak attack.
        let (by, npc) = (FormId(0xFF00_0010), FormId(0x0010_4C79));
        h.struck.insert((by.0, npc.0), 20.0);
        h.sneaked.insert((by.0, npc.0), 20.0);
        assert!(h.fighting(by, npc, 20.05) && h.same_shot(by, npc, 20.05));
        assert!(!h.same_shot(by, npc, 20.5), "the next shot");
        assert_eq!(h.foes(by, 25.0).collect::<Vec<_>>(), [npc]);
        assert_eq!(h.foes(npc, 25.0).collect::<Vec<_>>(), [by], "whoever struck");
        assert_eq!(h.foes(by, 31.0).count(), 0);
    }

    /// A far shot is judged from where the player stood when it left (§26.314), not from
    /// anywhere it has been since.
    #[test]
    fn a_far_shot_is_looked_at_from_where_it_was_fired() {
        use nvf_net::net::Place;
        let (mut h, p) = (Hits::default(), Place::Exterior(1));
        // Stood at 0 until 2 s, then ran aside at 400 units a second.
        for i in 0..=100 {
            let t = i as f32 * 0.1;
            h.stood(who(1), p, [0.0, (t - 2.0).max(0.0) * 400.0, 0.0], t);
        }
        // A rocket over 9,300 units flies 6 s: come at 8 s, it left at 2 s.
        let from = h.shot_from(who(1), [9300.0, 0.0, 0.0], Some((1550.0, 1550.0)), 8.0);
        assert!(from.iter().any(|f| f[1] < 1.0), "where it fired: {from:?}");
        assert!(from.iter().all(|f| f[1] < 400.0), "not where it ran to since: {from:?}");
        // A bullet's way takes no time to speak of: the last moment alone.
        let from = h.shot_from(who(1), [9300.0, 3200.0, 0.0], Some((53_000.0, 53_000.0)), 10.0);
        assert!(!from.is_empty() && from.iter().all(|f| f[1] > 2800.0), "{from:?}");
        assert!(h.shot_from(who(1), [9300.0, 0.0, 0.0], None, 8.0).is_empty(), "no known speed");
        // Another place starts over.
        h.stood(who(1), Place::Interior(7), [0.0; 3], 10.5);
        assert!(h.shot_from(who(1), [9300.0, 0.0, 0.0], Some((1550.0, 1550.0)), 12.0).is_empty());
        assert_eq!(spots(vec![[0.0; 3], [10.0, 0.0, 0.0], [100.0, 0.0, 0.0]]).len(), 2);
    }

    /// The kind loaded: the one spent last, unknown after a reload since (§26.37).
    #[test]
    fn the_kind_loaded_is_the_one_spent_last() {
        use nvf_net::net::{Place, PlayerState};
        let mut h = Hits::default();
        let mut s = PlayerState::at(Place::Interior(1), [0.0; 3], 0.0);
        h.observe(who(1), &s, 0.0);
        h.spent(vec![(who(1), 0xA0, 5)], 3.0);
        h.spent(vec![(who(1), 0xA1, 5)], 5.0);
        assert_eq!(h.loaded(who(1), &[0xA0, 0xA1]), Some(0xA1));
        assert_eq!(h.loaded(who(1), &[0xA0]), Some(0xA0));
        s.reloads = 1;
        h.observe(who(1), &s, 6.0);
        assert_eq!(h.loaded(who(1), &[0xA0, 0xA1]), None, "reloaded since: maybe another kind");
        h.spent(vec![(who(1), 0xA0, 3)], 8.0);
        assert_eq!(h.loaded(who(1), &[0xA0, 0xA1]), Some(0xA0));
    }

    #[test]
    fn a_hit_is_taken_up_to_the_rules() {
        let d = fnv_combat::damage::Damage {
            kind: fnv_combat::damage::AttackKind::Gun,
            base: 20.0,
            modified: 20.0,
            sneak_mult: 1.0,
            part_mult: 1.0,
            crit_chance: 5.0,
            critical: false,
            crit_bonus: 0.0,
            raw: 20.0,
            dt: 0.0,
            dr: 0.0,
            dealt: 20.0,
            miss: false,
            armour_in: fnv_combat::damage::ArmourIn { raw: 20.0, floor_base: 20.0, part_mult: 1.0, ..Default::default() },
        };
        let honest = RelayedHit { target: FormId(7), dealt: 25.0, weapon: None, location: 0, critical: false, limb: None, armour: Some(fnv_combat::damage::ArmourIn { raw: 25.0, floor_base: 25.0, part_mult: 1.0, ..Default::default() }), taken: false, blast_at: None };
        let mut h = honest;
        assert_eq!(bound(&mut h, &d, Some(1.0), 1.0), None, "within the slack");
        let mut forged = RelayedHit { dealt: 150.0, armour: Some(fnv_combat::damage::ArmourIn { raw: 150.0, floor_base: 150.0, part_mult: 6.0, dt_ignored: 50.0, ..Default::default() }), ..honest };
        assert!(bound(&mut forged, &d, Some(1.0), 1.0).is_some());
        let a = forged.armour.unwrap();
        assert_eq!((a.raw, a.part_mult, a.dt_ignored), (28.0, 1.0, 0.0));
        assert_eq!(forged.dealt, 28.0);
    }

    /// The kind its game names loaded (its state, §26.77) is taken when it is one the player
    /// holds or paid for, never one it does not hold (a forged armour-piercing round).
    #[test]
    fn the_kind_named_loaded_is_taken_if_held() {
        let (plain, hp, ap) = (0x0000_4240, 0x0013_E441, 0x0014_0A9F);
        let usable = [plain, hp, ap];
        assert_eq!(told_kind(ap, &usable), Some(ap), "an AP round held: judged as AP");
        assert_eq!(told_kind(hp, &usable), Some(hp));
        assert_eq!(told_kind(ap, &[plain, hp]), None, "AP not held: not taken");
        assert_eq!(told_kind(0, &usable), None, "none named (an older game, melee)");
    }

    /// The kind loaded unknown after a reload (§26.77): an armour-piercing round is judged as
    /// itself, never as the hollow point that deals more, whose DT x3 it would get. The
    /// figures are 5.56mm's [observed: fnvtool on the owner's install, 2026-12-10]: AP x0.95
    /// damage and DT -15, hollow point x1.75 and DT x3, plain none.
    #[test]
    fn a_hit_is_judged_by_the_kind_of_ammunition_it_fits() {
        use fnv_combat::damage::{Affine, ArmourIn, AttackKind, Damage};
        let kind = |raw: f32, dt_mod: Affine| Damage {
            kind: AttackKind::Gun,
            base: raw,
            modified: raw,
            sneak_mult: 1.0,
            part_mult: 1.0,
            crit_chance: 5.0,
            critical: false,
            crit_bonus: 0.0,
            raw,
            dt: 0.0,
            dr: 0.0,
            dealt: raw,
            miss: false,
            armour_in: ArmourIn { raw, floor_base: raw, part_mult: 1.0, dt_mod, ..Default::default() },
        };
        let (plain, hp, ap) = (kind(30.0, Affine::default()), kind(52.5, Affine { mul: 3.0, add: 0.0 }), kind(28.5, Affine { mul: 1.0, add: -15.0 }));
        let all = [plain.clone(), hp.clone(), ap.clone()];
        let shot = |raw: f32, dt_mod: Affine| RelayedHit { target: FormId(7), dealt: raw, weapon: None, location: 0, critical: false, limb: None, armour: Some(ArmourIn { raw, floor_base: raw, part_mult: 1.0, dt_mod, ..Default::default() }), taken: false, blast_at: None };
        // An honest armour-piercing shot: the AP kind, its DT -15 kept.
        let mut h = shot(28.5, Affine { mul: 1.0, add: -15.0 });
        let k = fit_kind(&h, &all, Some(1.0), 1.0);
        assert_eq!(k, 2, "judged as AP");
        assert_eq!(bound(&mut h, &all[k], Some(1.0), 1.0), None);
        assert_eq!(h.armour.unwrap().dt_mod, Affine { mul: 1.0, add: -15.0 });
        // The old way, the most generous kind (hollow point), would have given it DT x3.
        assert_eq!(most_generous(&all), 1);
        let mut old = shot(28.5, Affine { mul: 1.0, add: -15.0 });
        assert!(bound(&mut old, &hp, Some(1.0), 1.0).is_some());
        assert_eq!(old.armour.unwrap().dt_mod, Affine { mul: 3.0, add: 0.0 });
        // An honest hollow point and a plain round fit their own kinds.
        assert_eq!(fit_kind(&shot(52.5, Affine { mul: 3.0, add: 0.0 }), &all, Some(1.0), 1.0), 1);
        assert_eq!(fit_kind(&shot(30.0, Affine::default()), &all, Some(1.0), 1.0), 0);
        // A forged one, the hollow point's damage with the AP's DT, fits none: cut to the
        // most generous kind, whose damage and armour changes go together.
        let mut forged = shot(52.5, Affine { mul: 1.0, add: -15.0 });
        let k = fit_kind(&forged, &all, Some(1.0), 1.0);
        assert_eq!(k, 1);
        assert!(bound(&mut forged, &all[k], Some(1.0), 1.0).is_some());
        assert_eq!(forged.armour.unwrap().dt_mod, Affine { mul: 3.0, add: 0.0 });
        // One kind known: that one.
        assert_eq!(fit_kind(&shot(28.5, Affine { mul: 1.0, add: -15.0 }), &[hp], Some(1.0), 1.0), 0);
    }
}
