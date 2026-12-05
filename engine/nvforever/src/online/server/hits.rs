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
//!   A blow is the same at its short range. A blast's hit (location -1) is not: where it
//!   went off is not in the message.
//! - **Ammunition.** A shot's hit (a gun's: not a blow, not a throw) costs its share of the
//!   weapon's Ammo Use (its rounds over its projectiles). It is paid out of what the player
//!   spent, as its intents told the server (`characters`, which takes it off the stand-in);
//!   a hit not paid so (it comes before its intents, which wait a second, `holdings::HOLD`)
//!   the server spends off the stand-in itself at once (and the player's intents of those
//!   rounds, when they come, do not take them again); with none paid and none held, the hit
//!   is refused. So each hit costs a round the player holds, told or not. A blast's hits cost
//!   nothing more (one shot strikes many) but need the ammunition held or paid. A thrown
//!   weapon or a mine: held, or spent within [`THROWN_WINDOW`].
//! - **Damage by the game's rules** on the player's character as the game's player
//!   (`characters::as_character`, `nvf_play::combat::rules_hit`): the weapon's damage, its
//!   condition on the stand-in, the character's skill, Strength, Luck, arms and perks, the
//!   ammunition's effects (the most of the kinds held), the body part at the hit's location
//!   (the target's own, else the most of that location), a power attack's multiplier when
//!   the state shows one, a sneak attack's when it shows sneaking. The client's hit before
//!   armour, body part multiplier, DT ignored and limb damage are taken up to that, with
//!   [`DAMAGE_SLACK`] for what the server does not see (weapon mods, effects); its health
//!   damage is then the server's own armour step on its actor (`RemoteHit::by_rules`).
//! - **Criticals.** A client's critical is taken while the player's criticals stay within
//!   what its chance gives (the expected count over its recent hits and [`CRIT_SIGMAS`]
//!   deviations, [`CRIT_FREE`] over); beyond, the hit lands as no critical. A sneak
//!   attack's (the state sneaking) is always a critical.
//!
//! Each refusal is logged (`hits: player N's ... refused`, at most once a second a player and
//! kind) and audited (`refused-hit`); a hit taken with less damage than its game reckoned
//! is logged (`hits: ... damage cut`). The server's own netbots are let be, as in
//! `authority`.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_play::combat::RelayedHit;
use std::collections::BTreeMap;

/// A shooter's eyes above its feet, standing and crouching, and a target's body above its
/// feet (units) [design: about a person's; a ray to any of them is enough].
pub const EYES: [f32; 2] = [110.0, 60.0];
pub const BODY: [f32; 2] = [60.0, 100.0];
/// A wall closer to the target than this is the target's own cover edge, not one between
/// [design].
const SIGHT_SLACK: f32 = 32.0;
/// How far above the server's own reckoning a hit's damage is taken, and a floor
/// [design: weapon mods and effects the server does not see; it stops a forged hit].
pub const DAMAGE_SLACK: f32 = 1.5;
pub const DAMAGE_FLOOR: f32 = 3.0;
/// The most a body part multiplies by where the server knows no part [design].
const PART_MULT_MAX: f32 = 3.0;
/// Criticals: how many deviations over the expected count, and how many over that, are
/// taken; how much each hit's weight fades (a window of about a hundred hits) [design].
pub const CRIT_SIGMAS: f32 = 3.0;
pub const CRIT_FREE: f32 = 2.0;
const CRIT_FADE: f32 = 0.99;
/// How many magazines of rounds spent and not hit (misses) are kept to pay later hits
/// [design].
const PAID_CLIPS: f32 = 2.0;
/// A thrown weapon's or mine's hit may come this long after the last one was spent
/// (seconds) [design: a grenade's fuse, a mine lying in wait].
pub const THROWN_WINDOW: f32 = 120.0;

/// Each player's paid rounds and criticals (module notes).
#[derive(Default)]
pub struct Hits {
    /// Rounds (or throws) paid by the player's spending and not yet hit, by player and
    /// form; below 0, hits not yet paid.
    paid: BTreeMap<(u8, u32), f32>,
    /// When a form was last spent by a player.
    spent_at: BTreeMap<(u8, u32), f32>,
    /// Each player's criticals: (expected, variance, seen) over its recent hits.
    crits: BTreeMap<u8, (f32, f32, f32)>,
    /// Refusals by player and kind: how many, and when last logged.
    refused: BTreeMap<(u8, &'static str), (u32, f32)>,
}

impl Hits {
    /// Forget players that left.
    pub(in crate::online) fn keep(&mut self, here: impl Fn(u8) -> bool) {
        self.paid.retain(|(id, _), _| here(*id));
        self.spent_at.retain(|(id, _), _| here(*id));
        self.crits.retain(|id, _| here(*id));
        self.refused.retain(|(id, _), _| here(*id));
    }

    /// What the players spent, as their intents told (`Kept::spent_in`).
    pub(in crate::online) fn spent(&mut self, list: Vec<(u8, u32, i32)>, now: f32) {
        for (id, form, n) in list {
            *self.paid.entry((id, form)).or_default() += n as f32;
            self.spent_at.insert((id, form), now);
        }
    }

    /// Log and audit a refusal (once a second a player and kind, with how many since).
    pub(in crate::online) fn refuse(&mut self, store: Option<&nvf_store::StoreThread>, id: u8, who: &str, kind: &'static str, why: &str, now: f32) {
        let e = self.refused.entry((id, kind)).or_insert((0, f32::MIN));
        e.0 += 1;
        if now - e.1 >= 1.0 {
            warn!("hits: player {} ({who})'s {kind} refused ({} so far): {why}", id + 1, e.0);
            if let Some(s) = store {
                s.audit("refused-hit", who, &format!("{kind}: {why}"));
            }
            e.1 = now;
        }
    }

    /// Whether player `id`'s critical is taken, its chance `p` (0..=1) this hit: the
    /// expected count and its spread over its recent hits (module notes).
    pub(in crate::online) fn critical(&mut self, id: u8, p: f32, critical: bool) -> bool {
        let p = p.clamp(0.0, 1.0);
        let e = self.crits.entry(id).or_default();
        *e = (e.0 * CRIT_FADE + p, e.1 * CRIT_FADE + p * (1.0 - p), e.2 * CRIT_FADE);
        if !critical {
            return true;
        }
        let ok = crit_within(e.0, e.1, e.2 + 1.0);
        if ok {
            e.2 += 1.0;
        }
        ok
    }

    /// Pay a shot's hit: `choices` the weapon's ammunition, each with what the stand-in
    /// holds; `cost` rounds; `cap` the most rounds spent and not hit kept to pay later.
    /// The rounds to take off the stand-in (form, count), or why it is refused.
    pub(in crate::online) fn pay(&mut self, id: u8, choices: &[(u32, i32)], cost: f32, cap: f32) -> Result<Option<(u32, i32)>, String> {
        let paid = |h: &Hits, f: u32| h.paid.get(&(id, f)).copied().unwrap_or(0.0);
        // The kind paid most, else one held.
        let Some(&(form, held)) = choices.iter().filter(|(f, n)| paid(self, *f) >= cost || *n > 0).max_by(|a, b| paid(self, a.0).total_cmp(&paid(self, b.0)).then(a.1.cmp(&b.1))) else {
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
    pub(in crate::online) fn has_spent(&self, id: u8, choices: &[(u32, i32)], now: f32, window: f32) -> bool {
        choices.iter().any(|(f, n)| *n > 0 || self.paid.get(&(id, *f)).is_some_and(|p| *p > 0.0) || self.spent_at.get(&(id, *f)).is_some_and(|t| now - t <= window))
    }
}

/// Judge player `id`'s hit `h` by the server's rules (module notes), `by` its actor here,
/// `state` its newest state, `space` the physics space it is in here, `past` where its
/// target stood lately: `Ok` taken (`h` cut to the rules), else the kind and why.
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn judge(
    hits: &mut Hits,
    kept: &mut crate::online::characters::Kept,
    c: &nvf_play::combat::Combat,
    sim: &mut nvf_play::sim::SimState,
    rt: &mut nvf_play::script::Runtime,
    phys: Option<&mut nvf_play::phys::PhysState>,
    parts: Option<&nvf_play::hitvol::ActorParts>,
    space: Option<u8>,
    (id, by, state): (u8, FormId, Option<nvf_coop::net::PlayerState>),
    h: &mut RelayedHit,
    past: &[[f32; 3]],
    now: f32,
) -> Result<(), (&'static str, String)> {
    use nvf_coop::net::{attack, flag};
    let weapon = h.weapon.or(c.fists_id()).ok_or(("hit", "no weapon".to_string()))?;
    let ws = c.forms.weapons.get(&weapon).ok_or(("hit", format!("{weapon} is no weapon")))?.clone();
    let anim = ws.anim_type.as_deref().unwrap_or("");
    let thrown = anim.contains("Throw") || anim.contains("Mine");
    let melee = anim.contains("Melee") || anim.contains("Hand to Hand") || anim.contains("HandToHand") || h.weapon.is_none();
    let blast = h.location == -1;
    let object = h.location == nvf_play::combat::OBJECT_LOCATION;
    // Sight: from its eyes to the target's body, now or lately (not a blast's).
    let at = |r: FormId| sim.world.peek(r).map(|s| s.pos).or_else(|| sim.world.placed.get(r).map(|p| p.pos));
    if let (false, Some(phys), Some(space), Some(from)) = (blast, phys, space, at(by)) {
        let mut to: Vec<[f32; 3]> = past.to_vec();
        to.extend(at(h.target));
        if !to.is_empty() && out_of_sight(phys, space, from, &to) {
            return Err(("hit", format!("{} with {}: a wall between the player and it", h.target, ws.edid.as_deref().unwrap_or("?"))));
        }
    }
    // Ammunition (a shot's), or the thing thrown.
    let held = |f: u32| crate::online::characters::held_by(kept, Some(by), &sim.world, id, f).unwrap_or(0);
    if thrown {
        let choices = [(weapon.0, held(weapon.0))];
        if !hits.has_spent(id, &choices, now, THROWN_WINDOW) {
            return Err(("hit", format!("thrown {}: none held or thrown lately", ws.edid.as_deref().unwrap_or("?"))));
        }
    } else if !melee {
        let choices: Vec<(u32, i32)> = c.forms.ammo_choices(&ws).into_iter().map(|a| (a.0, held(a.0))).collect();
        if !choices.is_empty() {
            if blast {
                if !hits.has_spent(id, &choices, now, THROWN_WINDOW) {
                    return Err(("hit", format!("blast of {}: no ammunition held or spent", ws.edid.as_deref().unwrap_or("?"))));
                }
            } else {
                let cost = ws.ammo_use.max(1) as f32 / ws.projectile_count.max(1) as f32;
                let cap = ws.clip_size.max(1) as f32 * PAID_CLIPS;
                match hits.pay(id, &choices, cost, cap) {
                    Ok(None) => {}
                    Ok(Some((form, n))) => {
                        kept.moved(id, form, -n);
                        *kept.advanced.entry((id, form)).or_default() += n;
                        info!("hits: player {} hit with {} beyond what its game told it spent: the server spends {n} of {form:#010X} off its stand-in", id + 1, ws.edid.as_deref().unwrap_or("?"));
                    }
                    Err(why) => return Err(("hit", format!("{} with {}: {why}", h.target, ws.edid.as_deref().unwrap_or("?")))),
                }
            }
        }
    }
    // Damage by the game's rules on its character (not a blast's: its explosion's damage
    // is bounded by `authority`).
    if blast {
        return Ok(());
    }
    let side = nvf_play::combat::remote_side(c, parts, sim, by, weapon, h.target, h.location);
    let sneaking = state.is_some_and(|s| s.has(flag::SNEAKING));
    let power = if melee && state.is_some_and(|s| s.attack_kind >= attack::POWER) { nvf_play::combat::power_most(c, &ws) } else { 1.0 };
    let ammo: Vec<Option<FormId>> = {
        let held = |f: u32| crate::online::characters::held_by(kept, Some(by), &sim.world, id, f).unwrap_or(0);
        let kinds: Vec<Option<FormId>> = c.forms.ammo_choices(&ws).into_iter().filter(|a| held(a.0) > 0 || hits.paid.get(&(id, a.0)).is_some_and(|p| *p > -1.0)).map(Some).collect();
        if kinds.is_empty() {
            vec![None]
        } else {
            kinds
        }
    };
    let claimed = h.critical;
    let reckon = |critical: bool, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime| -> Result<fnv_combat::damage::Damage, String> {
        crate::online::characters::as_character(kept, id, Some(by), rt, sim, |g| {
            ammo.iter().map(|&a| nvf_play::combat::rules_hit(c, g, weapon, &ws, &side, h.target, a, critical, sneaking && critical, power)).max_by(|x, y| x.armour_in.raw.total_cmp(&y.armour_in.raw))
        })
        .and_then(|d| d.ok_or_else(|| "no reckoning".to_string()))
    };
    let plain = reckon(false, sim, rt).map_err(|e| ("hit", e))?;
    // Its critical: within what its chance gives, or a sneak attack's.
    let critical = claimed && (sneaking || hits.critical(id, plain.crit_chance / 100.0, true));
    if !claimed {
        hits.critical(id, plain.crit_chance / 100.0, false);
    }
    if claimed && !critical {
        h.critical = false;
        hits.refuse(kept.store(), id, &kept.name_of(id), "critical", &format!("on {}: more criticals than a {:.1} % chance gives", h.target, plain.crit_chance), now);
    }
    let d = if critical { reckon(true, sim, rt).map_err(|e| ("hit", e))? } else { plain };
    let part = side.part.as_ref().map(|p| if p.damage_mult > 0.0 { p.damage_mult } else { 1.0 }).or(object.then_some(1.0));
    if let Some(why) = bound(h, &d, part, ws.limb_dmg_mult) {
        let who = kept.name_of(id);
        hits.refuse(kept.store(), id, &who, "damage", &format!("on {} with {}: taken, cut to the rules' damage with their slack ({why})", h.target, ws.edid.as_deref().unwrap_or("?")), now);
    }
    // The limb's damage is the server's (§26.29): its rules' at the body part, as much of
    // it as of the damage taken; the client's is not used.
    let share = h.armour.map_or(1.0, |a| (a.raw / d.armour_in.raw.max(1e-3)).clamp(0.0, 1.0));
    let ours = server_limb(nvf_play::combat::rules_limb(side.part.as_ref(), &d, &ws), share);
    if h.limb.map(|l| (l.condition, l.damage.round())) != ours.map(|l| (l.condition, l.damage.round())) {
        debug!("hits: player {}'s limb damage on {} is the server's: {:?} (its game said {:?})", id + 1, h.target, ours.map(|l| (l.condition, l.damage)), h.limb.map(|l| (l.condition, l.damage)));
    }
    h.limb = ours;
    Ok(())
}

/// The server's limb hit (`rules`, its rules' at the part) for a hit taken at `share` of
/// the rules' damage.
pub fn server_limb(rules: Option<fnv_game::combat::LimbHit>, share: f32) -> Option<fnv_game::combat::LimbHit> {
    rules.map(|l| fnv_game::combat::LimbHit { damage: l.damage * f64::from(share.clamp(0.0, 1.0)), ..l })
}

/// Whether `seen` criticals are within what `expected` (and its `variance`) gives (module
/// notes).
pub fn crit_within(expected: f32, variance: f32, seen: f32) -> bool {
    seen <= expected + CRIT_SIGMAS * variance.max(0.0).sqrt() + CRIT_FREE
}

/// Whether a wall stands between the shooter at `from` (feet) and every place of its
/// target (`to`, feet), in physics space `space` (module notes).
pub(in crate::online) fn out_of_sight(phys: &mut nvf_play::phys::PhysState, space: u8, from: [f32; 3], to: &[[f32; 3]]) -> bool {
    !to.iter().any(|t| {
        EYES.iter().any(|e| BODY.iter().any(|b| !super::authority::walled(phys, space, [from[0], from[1], from[2] + e], [t[0], t[1], t[2] + b], SIGHT_SLACK, false)))
    })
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

    #[test]
    fn criticals_are_taken_as_often_as_their_chance_gives() {
        let mut h = Hits::default();
        // A 5 % chance: a few in a row pass, a streak of many does not.
        let taken: Vec<bool> = (0..20).map(|_| h.critical(1, 0.05, true)).collect();
        assert!(taken[0] && taken[1], "the first criticals are free");
        assert!(!taken[19], "twenty criticals in twenty hits at 5 %");
        // At 100 % every one is taken.
        let mut h = Hits::default();
        assert!((0..50).all(|_| h.critical(2, 1.0, true)));
        assert!(crit_within(10.0, 9.0, 18.0) && !crit_within(10.0, 9.0, 22.0));
    }

    /// The limb's damage is the server's, scaled by the share of the damage taken
    /// (§26.29).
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
        h.spent(vec![(1, ammo, 2)], 0.0);
        assert_eq!(h.pay(1, &[(ammo, 0)], 1.0, 24.0), Ok(None));
        assert_eq!(h.pay(1, &[(ammo, 0)], 1.0, 24.0), Ok(None));
        // None held, none paid: refused.
        assert!(h.pay(1, &[(ammo, 0)], 1.0, 24.0).is_err());
        // Held but not told: each hit's round is spent off the stand-in at once.
        let held = [(ammo, 10)];
        assert_eq!(h.pay(1, &held, 1.0, 24.0), Ok(Some((ammo, 1))));
        assert_eq!(h.pay(1, &held, 1.0, 24.0), Ok(Some((ammo, 1))));
        // A shotgun's pellet: a fifth of a round each, one round spent for five.
        assert_eq!(h.pay(1, &[(0xA1, 3)], 0.2, 24.0), Ok(Some((0xA1, 1))));
        for _ in 0..4 {
            assert_eq!(h.pay(1, &[(0xA1, 2)], 0.2, 24.0), Ok(None));
        }
        // A blast's or throw's: held or spent lately.
        assert!(h.has_spent(1, &held, 0.0, THROWN_WINDOW));
        assert!(!h.has_spent(2, &[(0xB0, 0)], 0.0, THROWN_WINDOW));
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
        let honest = RelayedHit { target: FormId(7), dealt: 25.0, weapon: None, location: 0, critical: false, limb: None, armour: Some(fnv_combat::damage::ArmourIn { raw: 25.0, floor_base: 25.0, part_mult: 1.0, ..Default::default() }), taken: false };
        let mut h = honest;
        assert_eq!(bound(&mut h, &d, Some(1.0), 1.0), None, "within the slack");
        let mut forged = RelayedHit { dealt: 150.0, armour: Some(fnv_combat::damage::ArmourIn { raw: 150.0, floor_base: 150.0, part_mult: 6.0, dt_ignored: 50.0, ..Default::default() }), ..honest };
        assert!(bound(&mut forged, &d, Some(1.0), 1.0).is_some());
        let a = forged.armour.unwrap();
        assert_eq!((a.raw, a.part_mult, a.dt_ignored), (33.0, 1.0, 0.0));
        assert_eq!(forged.dealt, 33.0);
    }
}
