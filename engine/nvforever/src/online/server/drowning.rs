//! An online server drowns its players itself (docs/design/online-server.md §26.187).
//! Before, a player's drowning was its own game's alone: the health its game took came to
//! the server as a hurt of its world (`net::Progress::Hurt`, §25 stage 2), so a game that
//! told none could stay under water for good.
//!
//! - **Where the water is**: an exterior cell's water, read from the plugins for the
//!   worldspace the player is in (`fnv_world::Cell::water_surface`, the rule the physics
//!   swims in), not from the server's physics world, whose water areas are one
//!   worldspace's and say nothing of which space a point is in. A placed water volume
//!   (an interior's pool) is not reckoned here: there the player's own hurt still stands.
//! - **Under water**: the stand-in's head ([`nvf_play::player::EYE_HEIGHT`] above where
//!   the server has its feet, a taken move's) more than [`DEPTH_MARGIN`] below the
//!   surface [design: the player's game goes by its drawn body's eye, which a swimmer at
//!   the surface keeps about there; the margin keeps the server from drowning one its own
//!   game does not].
//! - **Rule**: the game's (`fnv_game::breath`): the breath by the stand-in's Endurance, a
//!   fifth of its full health a second without it, whole again above the water; none for
//!   one that breathes water, in godmode, dead, or whose game is away.
//! - **Not twice**: the damage is dealt in hits of [`HIT_SECONDS`]; each is first put down
//!   to what the player's own game told of its world lately ([`Told`]), and what the
//!   server deals is credited against the hurts that game tells after (`Kept::fall_credit`,
//!   as a fall's).
//!
//! Log: `drowning: player N (who) under water …`, `… out of breath …`, `… above water`,
//! and each second of damage `drowning: player N (who): D damage on the server, health
//! X/Y`.

use fnv_game::breath::{Breath, BreathRules};
use nvf_net::net::Place;
use nvf_net::sessions::SessionId;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How far below the surface the head must be for the server to count it under water
/// (game units; module notes).
pub const DEPTH_MARGIN: f32 = 40.0;

/// The damage is dealt in hits of this many seconds' worth, as a player's game deals it
/// (`nvf_play::drowning::HIT_SECONDS`).
pub const HIT_SECONDS: f32 = 0.25;

/// How long what a player's game told of its world's hurts counts against the server's
/// drowning (the window a fall's credit has, `characters::FALL_HURT_WINDOW`).
pub const TOLD_WINDOW: Duration = Duration::from_secs(3);

/// The surface of the cell water over `feet` in `place`: an exterior's alone (module notes).
pub fn surface(index: &fnv_world::WorldIndex, place: Place, feet: [f32; 3]) -> Option<f32> {
    let Place::Exterior(world) = place else { return None };
    let ws = index.worldspaces.get(&world)?;
    let cell = index.cells.get(ws.grid.get(&fnv_world::cell_of(feet[0], feet[1]))?)?;
    cell.water_surface(ws.default_water_height)
}

/// Whether a stand-in with its feet at `feet` has its head under water whose surface is
/// `surface` (module notes).
pub fn under(surface: Option<f32>, feet: [f32; 3]) -> bool {
    surface.is_some_and(|s| feet[2] + nvf_play::player::EYE_HEIGHT < s - DEPTH_MARGIN)
}

/// What a player's own game told of its world's hurts lately: the health, and when last.
#[derive(Default)]
pub struct Told(HashMap<SessionId, (f32, Instant)>);

impl Told {
    /// The player's game told a hurt of `amount` (after a fall's credit).
    pub fn add(&mut self, s: SessionId, amount: f32, now: Instant) {
        if amount <= 0.0 {
            return;
        }
        let e = self.0.entry(s).or_insert((0.0, now));
        *e = (if now.duration_since(e.1) < TOLD_WINDOW { e.0 } else { 0.0 } + amount, now);
    }

    /// The part of `amount` the player's game told already, taken off what it told.
    pub fn take(&mut self, s: SessionId, amount: f32, now: Instant) -> f32 {
        let Some(e) = self.0.get_mut(&s) else { return 0.0 };
        if now.duration_since(e.1) >= TOLD_WINDOW {
            self.0.remove(&s);
            return 0.0;
        }
        let part = amount.min(e.0).max(0.0);
        e.0 -= part;
        part
    }

    pub fn forget(&mut self, s: SessionId) {
        self.0.remove(&s);
    }
}

/// What a step says happened, for the log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    Went { breath: f32 },
    Out,
    Rose,
}

struct One {
    breath: Breath,
    owed: f32,
}

/// Each player's breath on the server.
#[derive(Default)]
pub struct Breaths(HashMap<SessionId, One>);

impl Breaths {
    /// `dt` seconds of player `s`: the hits to deal now (each [`HIT_SECONDS`] of the
    /// rule's damage) and what turned.
    pub fn step(&mut self, s: SessionId, rules: &BreathRules, under: bool, breathes_water: bool, dt: f32) -> (Vec<f32>, Option<Turn>) {
        let one = self.0.entry(s).or_insert_with(|| One { breath: Breath::full(rules), owed: 0.0 });
        let (was_under, had) = (one.breath.under, one.breath.left);
        one.owed += one.breath.step(rules, under, breathes_water, dt);
        let turn = if under && !was_under {
            Some(Turn::Went { breath: one.breath.left })
        } else if !under && was_under {
            one.owed = 0.0;
            Some(Turn::Rose)
        } else if under && had > 0.0 && one.breath.left <= 0.0 && !breathes_water {
            Some(Turn::Out)
        } else {
            None
        };
        let hit = rules.damage * HIT_SECONDS;
        let mut hits = Vec::new();
        while hit > 0.0 && one.owed >= hit {
            one.owed -= hit;
            hits.push(hit);
        }
        (hits, turn)
    }

    /// A player not reckoned now (dead, away, in godmode, gone): its breath is whole when
    /// it is again.
    pub fn forget(&mut self, s: SessionId) {
        self.0.remove(&s);
    }

    pub fn keep(&mut self, live: impl Fn(SessionId) -> bool) {
        self.0.retain(|s, _| live(*s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: BreathRules = BreathRules { seconds: 10.0, damage: 40.0, recover: f32::INFINITY };

    #[test]
    fn the_head_is_under_only_past_the_margin() {
        let eye = nvf_play::player::EYE_HEIGHT;
        assert!(!under(None, [0.0, 0.0, -1.0e4]), "no water");
        assert!(!under(Some(100.0), [0.0, 0.0, 100.0 - eye - DEPTH_MARGIN + 1.0]), "a swimmer near the surface");
        assert!(under(Some(100.0), [0.0, 0.0, 100.0 - eye - DEPTH_MARGIN - 1.0]));
        assert!(!under(Some(100.0), [0.0, 0.0, 50.0]), "wading");
    }

    #[test]
    fn a_player_under_water_loses_its_breath_then_health() {
        let (mut b, s) = (Breaths::default(), SessionId::new(2, 1));
        assert_eq!(b.step(s, &RULES, true, false, 1.0), (Vec::new(), Some(Turn::Went { breath: 9.0 })));
        assert_eq!(b.step(s, &RULES, true, false, 8.0), (Vec::new(), None));
        // The last second of breath, then half a second without: two hits of a quarter.
        let (hits, turn) = b.step(s, &RULES, true, false, 1.5);
        assert_eq!((hits, turn), (vec![10.0, 10.0], Some(Turn::Out)));
        assert_eq!(b.step(s, &RULES, true, false, 0.1), (Vec::new(), None), "less than a hit is owed");
        assert_eq!(b.step(s, &RULES, false, false, 0.1), (Vec::new(), Some(Turn::Rose)));
        // Whole again above the water: ten seconds more before any damage.
        assert_eq!(b.step(s, &RULES, true, false, 9.9).0, Vec::<f32>::new());
        // One that breathes water loses nothing; forgotten, it starts whole.
        assert!(b.step(s, &RULES, true, true, 60.0).0.is_empty());
        b.forget(s);
        assert_eq!(b.step(s, &RULES, true, false, 1.0).1, Some(Turn::Went { breath: 9.0 }));
    }

    #[test]
    fn what_its_game_told_is_not_taken_again() {
        let (mut t, s, now) = (Told::default(), SessionId::new(2, 1), Instant::now());
        assert_eq!(t.take(s, 10.0, now), 0.0);
        t.add(s, 15.0, now);
        assert_eq!(t.take(s, 10.0, now), 10.0);
        assert_eq!(t.take(s, 10.0, now), 5.0);
        assert_eq!(t.take(s, 10.0, now), 0.0);
        t.add(s, 15.0, now);
        assert_eq!(t.take(s, 10.0, now + TOLD_WINDOW), 0.0, "too long ago");
    }
}
