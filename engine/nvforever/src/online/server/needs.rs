//! A player's needs on an online server (private fork, docs/design/online-server.md
//! §26.31): radiation, dehydration, hunger and sleep deprivation (`ownership::NEEDS`) are
//! the server's, kept on the player's stand-in. Before, the player's game ran them and
//! the server kept what it said.
//!
//! - **Hardcore** (the server's setting, `standing`): each stand-in's dehydration, hunger
//!   and sleep deprivation rise by the game's rates (`fnv_game::needs`: a point every
//!   `rate` seconds of play) on the server ([`tick`]).
//! - **What the server sees lowers them**: an item used by the player is used on its
//!   stand-in (`characters`, the game's rules), so food, drink, RadAway and the like take
//!   their effect there.
//! - **What the player's game says** of them ([`merge`], when its character comes): its
//!   radiation is taken up to [`RAD_RISE`] a second above the server's since its last
//!   word (the world's radiation, which the server does not run for a player); lower is
//!   not taken. Its dehydration lower than the server's is taken only when the stand-in
//!   stood within reach of placed water ([`NEAR`], an activator that gives water to
//!   drink) since its last word, its sleep deprivation lower only near furniture (a bed);
//!   its hunger never. The rest is the server's, and the player's game is sent the
//!   server's values (`characters::SyncBody::needs`) when they part by more than
//!   [`PARTED`], and every [`TELL_EVERY`] seconds in Hardcore.
//!
//! - **The world's radiation** (§26.183): each stand-in takes the rads of the radiation
//!   markers and explosion zones where it stands ([`tick`],
//!   `Game::online_stand_in_radiation`), whatever its player's game says; the player's
//!   word above still counts within [`RAD_RISE`] for the water it wades in, which the
//!   server does not see.
//! - **The stages' effects** (§26.183; radiation sickness, the needs' penalties and
//!   their deaths) are given to the stand-in by its values each [`LOOK_EVERY`]
//!   (`Game::online_need_stages`), so what the server judges of the player (its health,
//!   its hits) counts them; the player's game gives itself the same by the server's values.
//!
//! Not yet: irradiated water on the server; sleep's hours (taken from the player's game
//! near furniture).
//!
//! Log: `needs: player N (name)'s <need> <client> not taken (the server's <value>): why`.

use bevy::prelude::*;
use fnv_game::aid::{DEHYDRATION, HUNGER, RAD_LEVEL, SLEEP_DEPRIVATION};
use fnv_sim::FormId;
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;

/// The needs in the order [`merge`] takes them (radiation, dehydration, hunger, sleep
/// deprivation).
pub const ORDER: [u16; 4] = super::ownership::NEEDS;
/// The most radiation a second the player's game may add above the server's (rads)
/// [design: the strongest places of the game give a few rads a second; generous].
pub const RAD_RISE: f64 = 20.0;
/// How near placed water or furniture the stand-in stands to drink or sleep (units).
pub const NEAR: f32 = super::checks::PICK_REACH;
/// How long standing near water or furniture counts for the player's next word
/// (seconds) [design: its character comes every minute, `characters::SAVE_EVERY`].
pub const NEAR_KEEP: f32 = 75.0;
/// How often the server looks for water and furniture near each stand-in (seconds).
const LOOK_EVERY: f32 = 1.0;
/// The player's game is sent the server's values when one parts from it by more than
/// this (points), and every [`TELL_EVERY`] seconds in Hardcore.
pub const PARTED: f64 = 2.0;
pub const TELL_EVERY: f32 = 30.0;

/// What the server keeps of its players' needs (module notes).
#[derive(Default)]
pub struct Needs {
    /// When each stand-in last stood near placed water, and near furniture.
    water: BTreeMap<SessionId, f32>,
    bed: BTreeMap<SessionId, f32>,
    /// When each player's game last said its needs, and was last told the server's.
    said: BTreeMap<SessionId, f32>,
    told: BTreeMap<SessionId, f32>,
    /// The players whose stand-ins stand in the world's radiation now (for the log).
    in_rads: std::collections::BTreeSet<SessionId>,
    /// The last frame's time, and the last look round.
    last: Option<f32>,
    looked: f32,
    /// Refusals logged, by player and need: how many, when last logged.
    refused: BTreeMap<(SessionId, u16), (u32, f32)>,
}

/// What may lower or raise the server's values with the player's word ([`merge`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Allow {
    /// Seconds since the player's last word (its radiation's rise is bounded by them).
    pub secs: f64,
    pub water: bool,
    pub bed: bool,
}

/// A need's name in the log.
pub fn name(code: u16) -> &'static str {
    match code {
        RAD_LEVEL => "radiation",
        DEHYDRATION => "dehydration",
        HUNGER => "hunger",
        SLEEP_DEPRIVATION => "sleep deprivation",
        _ => "need",
    }
}

/// The needs kept, from the server's (`server`) and the player's game's (`client`) in
/// [`ORDER`] (module notes), and for each need the player's value not taken, with why.
pub fn merge(server: [f64; 4], client: [f64; 4], allow: Allow) -> ([f64; 4], Vec<(u16, &'static str)>) {
    let mut out = server;
    let mut not = Vec::new();
    for (i, code) in ORDER.into_iter().enumerate() {
        let (s, c) = (server[i], client[i]);
        if !c.is_finite() {
            not.push((code, "not a number"));
            continue;
        }
        match code {
            RAD_LEVEL => {
                let most = s + RAD_RISE * allow.secs.max(0.0);
                out[i] = c.clamp(s, most);
                if c < s - PARTED {
                    not.push((code, "radiation falls only by what the server sees used"));
                } else if c > most {
                    not.push((code, "more radiation than the world gives meanwhile"));
                }
            }
            DEHYDRATION if c < s && allow.water => out[i] = c.max(0.0),
            SLEEP_DEPRIVATION if c < s && allow.bed => out[i] = c.max(0.0),
            _ if c < s - PARTED => not.push((
                code,
                match code {
                    DEHYDRATION => "no water near to drink",
                    SLEEP_DEPRIVATION => "no bed near to sleep in",
                    _ => "it falls only by what the server sees eaten",
                },
            )),
            _ => {}
        }
    }
    (out, not)
}

/// The needs of a kept character's `extra` (its base, permanent modifier and damage), in
/// [`ORDER`]; none of a need is 0 (the player's base is 0).
pub fn of_extra(x: &fnv_game::game::RefExtra) -> [f64; 4] {
    ORDER.map(|c| x.actor_values.get(&c).copied().unwrap_or(0.0) + x.av_permanent.get(&c).copied().unwrap_or(0.0) - x.av_damage.get(&c).copied().unwrap_or(0.0))
}

/// A kept character's needs set to `v` (in [`ORDER`]): the base, no modifier or damage.
pub fn set_extra(x: &mut fnv_game::game::RefExtra, v: [f64; 4]) {
    for (c, v) in ORDER.into_iter().zip(v) {
        x.actor_values.insert(c, v.max(0.0));
        x.av_permanent.remove(&c);
        x.av_damage.remove(&c);
    }
}

/// Actor `r`'s needs in its game (in [`ORDER`]).
pub fn of(g: &mut fnv_game::Game, r: FormId) -> [f64; 4] {
    ORDER.map(|c| fnv_game::functions::actor_value(g, r, c).unwrap_or(0.0))
}

/// Set the player's (or an actor's) needs to `v` in its game (in [`ORDER`]).
pub fn set(g: &mut fnv_game::Game, r: FormId, v: [f64; 4]) {
    for (c, v) in ORDER.into_iter().zip(v) {
        let _ = fnv_game::functions::set_actor_value_current(g, r, c, v.max(0.0));
    }
}

impl Needs {
    /// Forget players that left.
    pub fn keep(&mut self, here: impl Fn(SessionId) -> bool) {
        self.water.retain(|id, _| here(*id));
        self.bed.retain(|id, _| here(*id));
        self.said.retain(|id, _| here(*id));
        self.told.retain(|id, _| here(*id));
        self.refused.retain(|(id, _), _| here(*id));
    }

    /// What player `id`'s word at `now` may change ([`merge`]); its word is noted.
    pub fn allow(&mut self, id: SessionId, now: f32) -> Allow {
        let since = self.said.insert(id, now).map_or(f64::from(NEAR_KEEP), |t| f64::from(now - t));
        let near = |m: &BTreeMap<SessionId, f32>| m.get(&id).is_some_and(|t| now - t <= NEAR_KEEP);
        Allow { secs: since, water: near(&self.water), bed: near(&self.bed) }
    }

    /// Log player `id`'s need `code` not taken (once a second a player and need).
    #[allow(clippy::too_many_arguments)]
    pub fn refuse(&mut self, store: Option<&nvf_store::StoreThread>, id: SessionId, who: &str, code: u16, theirs: f64, ours: f64, why: &str, now: f32) {
        let e = self.refused.entry((id, code)).or_insert((0, f32::MIN));
        e.0 += 1;
        if now - e.1 >= 1.0 {
            e.1 = now;
            warn!("needs: player {} ({who})'s {} {theirs:.0} not taken ({} so far; the server's {ours:.0}): {why}", id.slot() + 1, name(code), e.0);
            if let Some(s) = store {
                s.audit("refused-needs", who, &format!("{} {theirs:.0} (the server's {ours:.0}): {why}", name(code)));
            }
        }
    }

    /// A stream started again (`server::retell`): in Hardcore its needs are told at once.
    pub(super) fn tell_again(&mut self, id: SessionId) {
        self.told.remove(&id);
    }

    /// Whether player `id` is to be told the server's needs now: they part from its
    /// game's by more than [`PARTED`] (`parted`), or [`TELL_EVERY`] passed in Hardcore.
    pub fn tell(&mut self, id: SessionId, parted: bool, hardcore: bool, now: f32) -> bool {
        let due = parted || (hardcore && self.told.get(&id).is_none_or(|t| now - t >= TELL_EVERY));
        if due {
            self.told.insert(id, now);
        }
        due
    }
}

/// The server, each frame (module notes): the Hardcore needs of each stand-in rise by the
/// game's rates, and where each stand-in stands near placed water or furniture is noted.
pub fn tick(n: &mut Needs, stand_ins: &[(SessionId, FormId)], who: &dyn Fn(SessionId) -> String, hardcore: bool, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, now: f32) {
    let dt = f64::from(n.last.replace(now).map_or(0.0, |t| (now - t).clamp(0.0, 1.0)));
    if dt > 0.0 {
        nvf_play::script::with_world(rt, sim, |rt| {
            let g = &mut rt.game;
            let rates: Vec<(u16, f64)> = if hardcore { fnv_game::needs::NEEDS.iter().map(|&(c, _, _)| (c, g.need_rate(c))).collect() } else { Vec::new() };
            for &(id, r) in stand_ins {
                if g.extra.get(&r).is_some_and(|x| x.dead) {
                    continue;
                }
                for &(c, rate) in &rates {
                    let v = fnv_game::functions::actor_value(g, r, c).unwrap_or(0.0);
                    let _ = fnv_game::functions::set_actor_value_current(g, r, c, (v + dt / rate).max(0.0));
                }
                // The world's radiation where the stand-in stands (§26.183).
                let rads = g.online_stand_in_radiation(r, dt);
                if (rads > 0.0) != n.in_rads.contains(&id) {
                    if rads > 0.0 {
                        n.in_rads.insert(id);
                        info!("needs: {} stands in radiation, {rads:.1} rads a second", who(id));
                    } else {
                        n.in_rads.remove(&id);
                        info!("needs: {} left the radiation", who(id));
                    }
                }
            }
        });
    }
    if now - n.looked < LOOK_EVERY {
        return;
    }
    n.looked = now;
    // The stages' effects (radiation sickness, the needs' penalties) on the stand-ins
    // (§26.183).
    nvf_play::script::with_world(rt, sim, |rt| {
        let g = &mut rt.game;
        for &(id, r) in stand_ins {
            for (code, spell) in g.online_need_stages(r) {
                match spell {
                    Some(s) => info!("needs: {}'s {} reaches {}", who(id), name(code), g.data.name(s)),
                    None => info!("needs: {}'s {} has no stage now", who(id), name(code)),
                }
            }
        }
    });
    for &(id, r) in stand_ins {
        let (water, bed) = near_water_and_bed(rt, sim, r);
        if water {
            n.water.insert(id, now);
        }
        if bed {
            n.bed.insert(id, now);
        }
    }
}

/// Whether stand-in `r` stands within [`NEAR`] of placed water to drink (an activator
/// that gives water) and of furniture, in its cell (and the exterior cells round it).
fn near_water_and_bed(rt: &nvf_play::script::Runtime, sim: &nvf_play::sim::SimState, r: FormId) -> (bool, bool) {
    let Some(s) = sim.world.peek(r) else { return (false, false) };
    let (Some(cell), at) = (s.cell, s.pos) else { return (false, false) };
    let placed = &sim.world.placed;
    let mut cells = vec![cell];
    if let Some(w) = placed.world_of(cell) {
        let (cx, cy) = fnv_world::cell_of(at[0], at[1]);
        let grid = placed.world_grid.get(&w);
        cells = (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy))).filter_map(|k| grid.and_then(|g| g.get(&k)).copied()).collect();
    }
    let (mut water, mut bed) = (false, false);
    for c in cells {
        for &x in placed.by_cell.get(&c).into_iter().flatten() {
            let Some((base, pos)) = sim.world.peek(x).map(|s| (s.base, s.pos)).or_else(|| placed.get(x).map(|p| (p.base, p.pos))) else { continue };
            let d = (0..3).map(|i| (pos[i] - at[i]).powi(2)).sum::<f32>().sqrt();
            if d > NEAR {
                continue;
            }
            water |= rt.game.data.drink_waters.contains_key(&base);
            bed |= sim.forms.sig(base) == Some(*b"FURN");
            if water && bed {
                return (true, true);
            }
        }
    }
    (water, bed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The player's word: radiation up within a bound, never down; water and sleep down
    /// only near water or a bed; hunger never down (§26.31).
    #[test]
    fn the_players_needs_are_taken_only_as_the_world_allows() {
        let server = [100.0, 300.0, 200.0, 400.0];
        let none = Allow { secs: 10.0, water: false, bed: false };
        let (kept, not) = merge(server, [0.0, 0.0, 0.0, 0.0], none);
        assert_eq!(kept, server, "nothing lowered");
        assert_eq!(not.len(), 4);
        let (kept, _) = merge(server, [150.0, 300.0, 200.0, 400.0], none);
        assert_eq!(kept[0], 150.0, "radiation the server does not see, within the bound");
        let (kept, not) = merge(server, [900.0, 300.0, 200.0, 400.0], none);
        assert_eq!(kept[0], 100.0 + RAD_RISE * 10.0, "bounded");
        assert_eq!(not, vec![(RAD_LEVEL, "more radiation than the world gives meanwhile")]);
        let near = Allow { water: true, bed: true, ..none };
        let (kept, not) = merge(server, [100.0, 50.0, 20.0, 0.0], near);
        assert_eq!(kept, [100.0, 50.0, 200.0, 0.0], "drunk and slept near water and a bed; hunger the server's");
        assert_eq!(not, vec![(HUNGER, "it falls only by what the server sees eaten")]);
        let (kept, _) = merge(server, [100.0, f64::NAN, 400.0, 500.0], none);
        assert_eq!(kept, server, "higher hunger and sleep are the server's, a NaN nothing");
    }

    #[test]
    fn the_player_is_told_when_its_needs_part_or_now_and_then() {
        let mut n = Needs::default();
        assert!(n.tell(SessionId::new(1, 1), false, true, 0.0), "the first in Hardcore");
        assert!(!n.tell(SessionId::new(1, 1), false, true, 10.0));
        assert!(n.tell(SessionId::new(1, 1), true, true, 11.0), "parted");
        assert!(n.tell(SessionId::new(1, 1), false, true, 11.0 + TELL_EVERY));
        assert!(!n.tell(SessionId::new(2, 1), false, false, 0.0), "outside Hardcore only when parted");
        let a = n.allow(SessionId::new(1, 1), 100.0);
        assert!(!a.water && !a.bed);
        assert_eq!(n.allow(SessionId::new(1, 1), 130.0).secs, 30.0);
    }
}
