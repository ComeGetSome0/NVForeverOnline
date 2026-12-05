//! What an online server checks before it takes a player's drop, pickup, unlock or door
//! (private fork, docs/design/online-server.md §26.20). Before, each was taken on the
//! client's word: an item it never held placed in the world, a pickup from anywhere, any
//! lock opened and any terminal hacked, any door opened from anywhere.
//!
//! - **Drops** (`replication`, `Loose::Dropped`): the player's stand-in must hold the item
//!   (the server's count, `characters::held`); at most what it holds is placed, and only
//!   within [`DROP_REACH`] of where the server has the player. Refused: the server's count
//!   is told the player again (`Kept::recount`) and its game takes its own copy away
//!   (`Loose::Refused` with count 0 for its own reference).
//! - **Pickups** (`Loose::Took`): the stand-in within [`PICK_REACH`] of the item. Refused:
//!   `Loose::Refused` (its game gives it back) and the item sent again to that player. A
//!   world item another owns is a theft by the game's rules on the player's character
//!   (karma; `Kept::took_owned`).
//! - **Unlocks** (`Event::Unlocked`): the stand-in within [`PICK_REACH`]; a lock whose key
//!   the player holds, or a Lockpick skill (the server's character) the lock's level asks
//!   for and a bobby pin ([`judge_lock`]); a terminal already open to the player, or a
//!   Science skill its difficulty asks for ([`judge_terminal`]). Taken: unlocked here and
//!   passed on to everyone by the server (the link no longer passes a player's unlock on
//!   itself). Refused: the lock's state sent again to that player.
//! - **Doors** (`Event::Door`): the stand-in within [`PICK_REACH`], and not opened while
//!   the server holds it locked. Refused: the door's state sent again to that player. A
//!   door that leads elsewhere is a way (`passages`) only when it is unlocked here or the
//!   player holds its key.
//!
//! Each refusal is logged at most once a second a player and kind, with a count
//! (`checks: player 2's drop refused (3 so far): ...`), and audited then (`refused-drop`,
//! `refused-pickup`, `refused-unlock`, `refused-door`).
//!
//! Test aid (a player's game): `NVF_COOP_TEST_FORGE` parts `drop:<form>:<count>`,
//! `fardrop:<form>:<count>`, `take:<ref>`, `unlock:<ref>`, `hack:<ref>`,
//! `door:<ref>:<0|1>`, and for the hits' checks (`hits`, §26.21) `wield:<form>` (the
//! state shows it in hand from then on) and `hit:<ref>:<damage>:<n>[:c]` (`n` hits with
//! it, criticals with `c`; forms and references hexadecimal) are sent as messages, one
//! every [`FORGE_EVERY`] seconds from [`FORGE_AFTER`] seconds after its character is
//! ready, whatever its own world holds ([`forged_acts`]).

use bevy::prelude::*;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// How far the player's stand-in may stand from what it takes, unlocks or opens (units):
/// the reach a shared container's take has (`fnv_game::remote_talk::REACH`), four times
/// the game's own activation reach, for the stand-in's lag behind the player [design].
pub const PICK_REACH: f32 = fnv_game::remote_talk::REACH as f32;
/// How far from the stand-in a dropped item may come to rest (units) [design: a throw of
/// a carried object and its roll or fall, which the client waits for up to 10 s before
/// it tells the server; a run in that time is more, but an item is dropped standing].
pub const DROP_REACH: f32 = 2500.0;

/// A spot: its space (an interior cell, or an exterior's worldspace) and position.
pub type Spot = (Option<FormId>, [f32; 3]);

/// Where reference `r` is in `world`.
pub fn spot_of(world: &fnv_sim::World<'_>, r: FormId) -> Option<Spot> {
    let (cell, pos) = world.peek(r).map(|s| (s.cell, s.pos)).or_else(|| world.placed.get(r).map(|p| (p.cell, p.pos)))?;
    Some((space(world, cell), pos))
}

/// The space of `cell` (its worldspace for an exterior cell).
pub fn space(world: &fnv_sim::World<'_>, cell: Option<FormId>) -> Option<FormId> {
    cell.map(|c| world.placed.world_of(c).unwrap_or(c))
}

/// Whether `b` is within `max` of `a`, in one space; `Err` says why not.
pub fn within(a: Option<Spot>, b: Option<Spot>, max: f32) -> Result<f32, String> {
    let (Some(a), Some(b)) = (a, b) else { return Err("not where the server has it".into()) };
    if a.0.is_none() || a.0 != b.0 {
        return Err("not in the player's space".into());
    }
    let d = (0..3).map(|i| (a.1[i] - b.1[i]).powi(2)).sum::<f32>().sqrt();
    if d <= max {
        Ok(d)
    } else {
        Err(format!("{d:.0} units from the player, more than {max:.0}"))
    }
}

/// How much of a drop of `count` the server places, when the player's stand-in holds
/// `held` (`None`: no character known): all, the part it holds, or none (`Err`).
pub fn drop_count(held: Option<i32>, count: i32) -> Result<i32, String> {
    let held = held.ok_or("no character known")?;
    if count <= 0 {
        return Err(format!("a count of {count}"));
    }
    if held <= 0 {
        return Err("its stand-in holds none".into());
    }
    Ok(count.min(held))
}

/// Whether a lock may be opened: `locked` (here), its `level` (XLOC, 255 only a key),
/// whether the player holds its key, its Lockpick `skill` and bobby `pins`, and `any_skill`
/// (the server's tweak that asks no skill). `Ok` says how.
pub fn judge_lock(locked: bool, level: u8, has_key: bool, skill: f32, pins: i32, any_skill: bool) -> Result<&'static str, String> {
    use fnv_game::lockpick::{may_pick, Level, Refusal};
    if !locked {
        return Ok("not locked here");
    }
    if has_key {
        return Ok("its key");
    }
    let skill = if any_skill { skill.max(100.0) } else { skill };
    match may_pick(Level::of(level), skill, pins, false) {
        Ok(()) => Ok("picked"),
        Err(Refusal::RequiresKey | Refusal::Broken) => Err(format!("level {level} needs its key, not held")),
        Err(Refusal::Skill { needed }) => Err(format!("Lockpick {skill:.0}, the lock needs {needed:.0}")),
        Err(Refusal::NoPins) => Err("no bobby pin".into()),
    }
}

/// Whether a terminal may be opened: `locked` its difficulty while it asks to be hacked
/// (`None`: it opens to the player already: unlocked, hacked or its password held), the
/// player's `science`, and `any_skill` (the server's tweak that asks no skill).
pub fn judge_terminal(locked: Option<fnv_game::hacking::Difficulty>, science: f32, any_skill: bool) -> Result<&'static str, String> {
    use fnv_game::hacking::{may_hack, Refusal, Settings};
    let Some(d) = locked else { return Ok("open to the player") };
    let science = if any_skill { science.max(100.0) } else { science };
    match may_hack(science, d, &Settings::default()) {
        Ok(()) => Ok("hacked"),
        Err(Refusal::Science { needed }) => Err(format!("Science {science:.0}, the terminal needs {needed:.0}")),
        Err(r) => Err(format!("{r:?}")),
    }
}

/// Whether a door may be passed or opened: not locked here, or the player holds its key
/// (`has_key`).
pub fn passable(world: &fnv_sim::World<'_>, door: FormId, has_key: impl Fn(FormId) -> bool) -> bool {
    world.lock_of(door).is_none_or(|l| !l.locked || l.key.is_some_and(has_key))
}

/// Whether the player whose stand-in is `actor` may open (`open`) or close door `r`
/// (module notes); `has_key`: whether it holds a key. `Ok`: whether it opened it with its
/// key (the lock is then open for good, as the game's own activation leaves it).
pub fn door(world: &fnv_sim::World<'_>, actor: Option<FormId>, r: FormId, open: bool, has_key: impl Fn(FormId) -> bool) -> Result<bool, String> {
    within(actor.and_then(|a| spot_of(world, a)), spot_of(world, r), PICK_REACH)?;
    let lock = world.lock_of(r).filter(|l| l.locked);
    match lock {
        Some(l) if open => match l.key {
            Some(k) if has_key(k) => Ok(true),
            _ => Err(format!("locked here (level {})", l.level)),
        },
        _ => Ok(false),
    }
}

/// Whether the player whose stand-in is `actor` (its character `k`'s player `id`) may
/// unlock `r` (a terminal: hack it), module notes. `Ok` says how.
pub(in crate::online) fn unlock(k: &crate::online::characters::Kept, actor: Option<FormId>, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, id: u8, r: FormId, terminal: bool) -> Result<&'static str, String> {
    use crate::online::characters::{as_character, held_by};
    within(actor.and_then(|a| spot_of(&sim.world, a)), spot_of(&sim.world, r), PICK_REACH)?;
    if terminal {
        let base = sim.world.peek(r).map(|s| s.base).or_else(|| sim.world.placed.get(r).map(|p| p.base)).ok_or("no such reference")?;
        if !sim.forms.sig(base).is_some_and(|s| &s == b"TERM") {
            return Err("not a terminal".into());
        }
        let (locked, science, any) = as_character(k, id, actor, rt, sim, |g| (fnv_game::terminal::still_locked(g, r, base), fnv_game::terminal::science(g), g.tweaks.hack_terminals_without_skill))?;
        return judge_terminal(locked, science, any);
    }
    let Some(lock) = sim.world.lock_of(r) else { return Err("no lock".into()) };
    let has_key = lock.key.is_some_and(|key| held_by(k, actor, &sim.world, id, key.0).unwrap_or(0) > 0);
    if !lock.locked || has_key {
        return judge_lock(lock.locked, lock.level, has_key, 0.0, 0, false);
    }
    let (skill, pins, any) = as_character(k, id, actor, rt, sim, |g| (fnv_game::lockpick::skill(g), fnv_game::lockpick::pins(g), g.tweaks.pick_locks_without_skill))?;
    judge_lock(lock.locked, lock.level, has_key, skill, pins, any)
}

/// The refusals of each player and kind (module notes): how many, when last logged.
#[derive(Default)]
pub struct Checks {
    refused: BTreeMap<(u8, &'static str), (u32, f32)>,
}

impl Checks {
    /// Forget players that left.
    pub fn keep(&mut self, here: impl Fn(u8) -> bool) {
        self.refused.retain(|(id, _), _| here(*id));
    }

    /// Player `id`'s `kind` refused for `why`: logged (and audited in `store`) at most once
    /// a second a player and kind.
    pub fn refuse(&mut self, store: Option<&nvf_store::StoreThread>, who: &str, id: u8, kind: &'static str, why: &str, now: f32) {
        let e = self.refused.entry((id, kind)).or_insert((0, f32::MIN));
        e.0 += 1;
        if now - e.1 >= 1.0 {
            warn!("checks: player {} ({who})'s {kind} refused ({} so far): {why}", id + 1, e.0);
            e.1 = now;
            if let Some(s) = store {
                s.audit(&format!("refused-{kind}"), who, why);
            }
        }
    }
}

/// The forging test aid's messages (module notes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Drop { form: u32, count: i32, far: bool },
    Take(u32),
    Unlock { reference: u32, terminal: bool },
    Door { reference: u32, open: bool },
    /// The player's state shows `form` in hand from now on (`hits`, §26.21).
    Wield(u32),
    /// `n` hits at once on `target` with the weapon in hand, each of `dealt` (before
    /// armour too), at body part location 0 (the torso), criticals or not (`hits`).
    Hit { target: u32, dealt: u32, n: u8, critical: bool },
}

/// The weapon a forged state shows in hand ([`Act::Wield`]), 0 for none.
pub static WIELDED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Seconds after a player's character is ready before the first forged act, and between
/// two.
pub const FORGE_AFTER: f32 = 8.0;
pub const FORGE_EVERY: f32 = 3.0;

/// The forging test aid's acts, in order (module notes).
pub fn forged_acts() -> Vec<Act> {
    nvf_play::online_aid(super::authority::FORGE_ENV).map_or_else(Vec::new, |v| parse_acts(&v))
}

fn parse_acts(v: &str) -> Vec<Act> {
    let hex = |s: &str| u32::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
    let mut out = Vec::new();
    for part in v.split(',') {
        let f: Vec<&str> = part.split(':').map(str::trim).collect();
        let act = match f.as_slice() {
            [k @ ("drop" | "fardrop"), form, count] => hex(form).zip(count.parse().ok()).map(|(form, count)| Act::Drop { form, count, far: *k == "fardrop" }),
            ["take", r] => hex(r).map(Act::Take),
            [k @ ("unlock" | "hack"), r] => hex(r).map(|reference| Act::Unlock { reference, terminal: *k == "hack" }),
            ["door", r, open] => hex(r).map(|reference| Act::Door { reference, open: *open != "0" }),
            ["wield", form] => hex(form).map(Act::Wield),
            ["hit", r, dealt, n, rest @ ..] if rest.len() <= 1 => hex(r).zip(dealt.parse().ok()).zip(n.parse().ok()).map(|((target, dealt), n)| Act::Hit { target, dealt, n, critical: rest.first() == Some(&"c") }),
            _ => None,
        };
        out.extend(act);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spot_is_within_reach_only_in_one_space() {
        let (here, there) = (Some(FormId(7)), Some(FormId(8)));
        assert!(within(Some((here, [0.0; 3])), Some((here, [300.0, 400.0, 0.0])), PICK_REACH).is_ok());
        assert!(within(Some((here, [0.0; 3])), Some((here, [3000.0, 0.0, 0.0])), PICK_REACH).unwrap_err().contains("3000 units"));
        assert!(within(Some((here, [0.0; 3])), Some((there, [0.0; 3])), PICK_REACH).is_err(), "another space");
        assert!(within(Some((None, [0.0; 3])), Some((None, [0.0; 3])), PICK_REACH).is_err(), "nowhere");
        assert!(within(None, Some((here, [0.0; 3])), PICK_REACH).is_err());
    }

    #[test]
    fn a_drop_is_at_most_what_the_stand_in_holds() {
        assert_eq!(drop_count(Some(5), 3), Ok(3));
        assert_eq!(drop_count(Some(2), 3), Ok(2));
        assert!(drop_count(Some(0), 1).is_err());
        assert!(drop_count(Some(-1), 1).is_err(), "a count the server owes is none held");
        assert!(drop_count(Some(5), 0).is_err());
        assert!(drop_count(None, 1).is_err());
    }

    #[test]
    fn a_lock_opens_to_its_key_or_the_skill_with_a_pin() {
        assert!(judge_lock(false, 255, false, 0.0, 0, false).is_ok(), "open already");
        assert_eq!(judge_lock(true, 255, true, 0.0, 0, false), Ok("its key"));
        assert!(judge_lock(true, 255, false, 100.0, 9, false).is_err(), "only its key");
        assert_eq!(judge_lock(true, 50, false, 50.0, 1, false), Ok("picked"));
        assert!(judge_lock(true, 50, false, 49.0, 1, false).unwrap_err().contains("needs 50"));
        assert_eq!(judge_lock(true, 50, false, 80.0, 0, false), Err("no bobby pin".into()));
        assert_eq!(judge_lock(true, 100, false, 10.0, 1, true), Ok("picked"), "the tweak asks no skill");
    }

    #[test]
    fn a_terminal_opens_to_the_science_it_asks() {
        use fnv_game::hacking::Difficulty;
        assert!(judge_terminal(None, 0.0, false).is_ok());
        assert_eq!(judge_terminal(Some(Difficulty::Average), 50.0, false), Ok("hacked"));
        assert!(judge_terminal(Some(Difficulty::Average), 49.0, false).is_err());
        assert!(judge_terminal(Some(Difficulty::RequiresKey), 100.0, false).is_err());
    }

    #[test]
    fn the_forging_aid_reads_its_acts() {
        let acts = parse_acts("damage:3,drop:F:5,fardrop:0x1F4:1,take:0001A2B3,unlock:ABC,hack:DEF,door:123:1,door:124:0,bad:1,wield:E3778,hit:104C6C:30:2,hit:104C6C:30:4:c");
        assert_eq!(
            acts,
            [
                Act::Drop { form: 0xF, count: 5, far: false },
                Act::Drop { form: 0x1F4, count: 1, far: true },
                Act::Take(0x1A2B3),
                Act::Unlock { reference: 0xABC, terminal: false },
                Act::Unlock { reference: 0xDEF, terminal: true },
                Act::Door { reference: 0x123, open: true },
                Act::Door { reference: 0x124, open: false },
                Act::Wield(0xE3778),
                Act::Hit { target: 0x104C6C, dealt: 30, n: 2, critical: false },
                Act::Hit { target: 0x104C6C, dealt: 30, n: 4, critical: true },
            ]
        );
    }
}
