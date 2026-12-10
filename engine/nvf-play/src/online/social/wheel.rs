//! The interaction wheel: three slices (Party at the top, Trade lower right, Play Caravan
//! lower left; the duel that stood at the top is gone, owner 2026-12-09, and the party took
//! its place, owner 2026-12-10), picked as the weapon wheel's are (`crate::weapon_wheel`):
//! the pointer's movement since it opened, or the right stick on a controller (both through
//! [`crate::weapon_wheel::steer`]), past [`crate::weapon_wheel::DEAD_ZONE`]; 1 to 3 pick by
//! key.
//! A slice with a reason it cannot be chosen shows the reason and does nothing.

use crate::online::PlayerId;
use super::wire::Kind;
use bevy::math::Vec2;

/// How many slices the wheel has: one a [`Kind`].
pub const SLICES: usize = Kind::ALL.len();
/// Each slice's span, degrees.
pub const SPAN: f32 = 360.0 / SLICES as f32;
/// The first slice's middle, degrees clockwise from straight up (the top).
const FIRST: f32 = 0.0;

/// A slice's middle, degrees clockwise from straight up.
pub fn angle_of(i: usize) -> f32 {
    (FIRST + i as f32 * SPAN).rem_euclid(360.0)
}

/// The slice in direction `p` from the centre (y down).
pub fn slice_at(p: Vec2) -> usize {
    let a = p.x.atan2(-p.y).to_degrees();
    (((a - FIRST + SPAN / 2.0).rem_euclid(360.0) / SPAN).floor() as usize) % SLICES
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wheel {
    /// The player the wheel is for.
    pub with: PlayerId,
    pub name: String,
    pub picked: usize,
    pointer: Vec2,
    /// Why each slice cannot be chosen, if it cannot.
    pub refusals: [Option<String>; SLICES],
    /// A slice's own words, where they are not its kind's (the Party slice: invite, remove
    /// or leave, `crate::online::party::Slice`).
    pub labels: [Option<String>; SLICES],
}

/// What a frame of input did.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Nothing,
    /// The pick moved.
    Moved,
    Chose(Kind),
    /// A slice that cannot be chosen was: why.
    Refused(String),
    Cancelled,
}

impl Wheel {
    pub fn new(with: PlayerId, name: String) -> Wheel {
        Wheel { with, name, picked: 0, pointer: Vec2::ZERO, refusals: Default::default(), labels: Default::default() }
    }

    /// One frame: the pointer's movement, the right stick (y down; `None` off a controller),
    /// a number key (0-based), choose (click, Activate), cancel (Esc, right click, Menu
    /// Mode: Tab or B).
    pub fn step(&mut self, moved: Vec2, stick: Option<Vec2>, key: Option<usize>, choose: bool, cancel: bool) -> Step {
        if cancel {
            return Step::Cancelled;
        }
        let before = self.picked;
        self.pointer = crate::weapon_wheel::steer(self.pointer, moved, stick);
        if self.pointer.length() >= crate::weapon_wheel::DEAD_ZONE {
            self.picked = slice_at(self.pointer);
        }
        if let Some(k) = key.filter(|k| *k < SLICES) {
            self.picked = k;
            return self.choose();
        }
        if choose {
            return self.choose();
        }
        if self.picked != before {
            Step::Moved
        } else {
            Step::Nothing
        }
    }

    /// Slice `i`'s words.
    pub fn label(&self, i: usize) -> &str {
        self.labels[i].as_deref().unwrap_or(Kind::ALL[i].label())
    }

    fn choose(&self) -> Step {
        match &self.refusals[self.picked] {
            Some(why) => Step::Refused(why.clone()),
            None => Step::Chose(Kind::ALL[self.picked]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weapon_wheel::point;

    #[test]
    fn slices_by_direction() {
        for i in 0..SLICES {
            assert_eq!(slice_at(point(angle_of(i), 100.0)), i);
            assert_eq!(slice_at(point(angle_of(i) + SPAN / 2.0 - 5.0, 100.0)), i);
            assert_eq!(slice_at(point(angle_of(i) - SPAN / 2.0 + 5.0, 100.0)), i);
        }
        assert_eq!(Kind::ALL, [Kind::Party, Kind::Trade, Kind::Caravan]);
        assert_eq!(slice_at(Vec2::new(0.0, -100.0)), 0, "up: Party");
        assert_eq!(slice_at(Vec2::new(100.0, 60.0)), 1, "lower right: Trade");
        assert_eq!(slice_at(Vec2::new(-100.0, 60.0)), 2, "lower left: Play Caravan");
    }

    #[test]
    fn picking_and_refusals() {
        let mut w = Wheel::new(1, "B".into());
        assert_eq!(w.step(Vec2::new(5.0, 0.0), None, None, false, false), Step::Nothing, "inside the dead zone");
        assert_eq!(w.step(point(angle_of(2), 150.0), None, None, false, false), Step::Moved);
        assert_eq!(w.picked, 2);
        assert_eq!(w.step(Vec2::ZERO, None, None, true, false), Step::Chose(Kind::Caravan));
        w.refusals[1] = Some("Not now".into());
        assert_eq!(w.step(Vec2::ZERO, None, Some(1), false, false), Step::Refused("Not now".into()));
        assert_eq!(w.step(Vec2::ZERO, None, Some(2), false, false), Step::Chose(Kind::Caravan));
        assert_eq!(w.step(Vec2::ZERO, None, Some(0), false, false), Step::Chose(Kind::Party));
        assert_eq!(w.step(Vec2::ZERO, None, Some(3), false, false), Step::Nothing, "no fourth slice");
        assert_eq!(w.step(Vec2::ZERO, None, None, false, true), Step::Cancelled);
        assert_eq!(w.label(1), "Trade");
        w.labels[0] = Some("Leave Party".into());
        assert_eq!(w.label(0), "Leave Party");
    }

    #[test]
    fn the_right_stick_picks_as_on_the_weapon_wheel() {
        let mut w = Wheel::new(1, "B".into());
        // Lower left (Play Caravan), pushed past the stick's dead zone: picked at once.
        let caravan = point(angle_of(2), 0.9);
        assert_eq!(w.step(Vec2::ZERO, Some(caravan), None, false, false), Step::Moved);
        assert_eq!(w.picked, 2);
        // Let go: the pick stays; the mouse moving a little does not undo it.
        assert_eq!(w.step(Vec2::new(3.0, 0.0), Some(Vec2::ZERO), None, false, false), Step::Nothing);
        assert_eq!(w.picked, 2);
        // A light touch, inside the stick's dead zone, changes nothing.
        assert_eq!(w.step(Vec2::ZERO, Some(point(angle_of(1), 0.3)), None, false, false), Step::Nothing);
        // Pushed toward Trade, then A asks.
        assert_eq!(w.step(Vec2::ZERO, Some(point(angle_of(1), 1.0)), None, false, false), Step::Moved);
        assert_eq!(w.step(Vec2::ZERO, Some(point(angle_of(1), 1.0)), None, true, false), Step::Chose(Kind::Trade));
    }
}
