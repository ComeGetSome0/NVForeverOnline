//! Which physics cells to keep loaded around the player (pure logic).
//!
//! Exterior: the 3×3 grid squares around the player's square, nearest first; a loaded
//! square is dropped only once it is more than one square beyond that (hysteresis), so
//! walking along a cell border does not load and unload the same row each frame.
//! Interior: the one cell. The radius is an engineering choice (physics only needs what
//! the player can touch), not the game's uGridsToLoad.

use fnv_world::cell_of;

/// Exterior squares loaded around the player's square in each direction.
pub const RADIUS: i32 = 1;
/// Squares of another worldspace loaded around each of its players there (P8): 5 x 5, the
/// squares whose actors the server draws there (nvforever `online::areas`).
pub const WORLD_RADIUS: i32 = 2;
/// Extra squares a loaded cell may lag behind before it is dropped.
pub const HYSTERESIS: i32 = 1;

/// A loaded unit of the physics world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PhysCell {
    /// An exterior grid square of the worldspace being played (loaded even when the
    /// worldspace has no cell there, so it is not retried every frame).
    Exterior(i32, i32),
    /// An interior cell (FormID).
    Interior(u32),
    /// A grid square of another worldspace than the one being played (its FormID), in
    /// a physics space of its own: an online server's players there (P8).
    World(u32, i32, i32),
}

/// Where the player is: the worldspace or an interior cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Space {
    #[default]
    Exterior,
    Interior(u32),
}

impl Space {
    /// The cell the player stands in at `feet`.
    pub fn cell_at(self, feet: [f32; 3]) -> PhysCell {
        match self {
            Space::Exterior => {
                let (x, y) = cell_of(feet[0], feet[1]);
                PhysCell::Exterior(x, y)
            }
            Space::Interior(id) => PhysCell::Interior(id),
        }
    }
}

fn ring(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// The exterior squares to have loaded around `centre`, nearest first (the centre first;
/// ties in a fixed order).
pub fn wanted(centre: (i32, i32)) -> Vec<(i32, i32)> {
    let mut v: Vec<(i32, i32)> =
        (-RADIUS..=RADIUS).flat_map(|dy| (-RADIUS..=RADIUS).map(move |dx| (centre.0 + dx, centre.1 + dy))).collect();
    v.sort_by_key(|&c| (ring(c, centre), (c.0 - centre.0).abs() + (c.1 - centre.1).abs(), c.1, c.0));
    v
}

/// What to unload and load (in order) for the player at `feet` in `space`, given what is
/// loaded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub unload: Vec<PhysCell>,
    pub load: Vec<PhysCell>,
}

pub fn plan(space: Space, loaded: &[PhysCell], feet: [f32; 3]) -> Plan {
    plan_with(space, loaded, feet, &[], &[], &[])
}

/// [`plan`] with more exterior centres (grid squares) kept loaded as the player's is, in
/// the same worldspace, and more interiors kept loaded (in spaces of their own,
/// `fnv_phys::PhysWorld::set_ref_space`): an online server's players (nvforever
/// `online::areas`, P8). Inside, the interior, and those interiors.
pub fn plan_with(space: Space, loaded: &[PhysCell], feet: [f32; 3], extra: &[(i32, i32)], interiors: &[u32], worlds: &[(u32, Vec<(i32, i32)>)]) -> Plan {
    let mut p = plan_one(space, loaded, feet, extra);
    // Another worldspace's square stays while one of its players is within reach of it.
    let kept = |ws: u32, c: (i32, i32), reach: i32| worlds.iter().filter(|(w, _)| *w == ws).flat_map(|(_, cs)| cs.iter()).any(|&e| ring(c, e) <= reach);
    p.unload.retain(|c| match *c {
        PhysCell::Interior(i) => !interiors.contains(&i),
        PhysCell::World(ws, x, y) => !kept(ws, (x, y), WORLD_RADIUS + HYSTERESIS),
        PhysCell::Exterior(..) => true,
    });
    let mut push = |c: PhysCell| {
        if !loaded.contains(&c) && !p.load.contains(&c) {
            p.load.push(c);
        }
    };
    for &i in interiors {
        push(PhysCell::Interior(i));
    }
    for (ws, centres) in worlds {
        for &(cx, cy) in centres {
            for dy in -WORLD_RADIUS..=WORLD_RADIUS {
                for dx in -WORLD_RADIUS..=WORLD_RADIUS {
                    push(PhysCell::World(*ws, cx + dx, cy + dy));
                }
            }
        }
    }
    p
}

/// [`plan_with`] with no player of its own (an online server, `crate::no_own_player`): only
/// the players' squares (`extra`, in the worldspace of `space`), interiors and other
/// worldspaces' squares. An interior `space` stays as [`plan_with`] has it: the players in
/// it are not among the others' interiors (one cell, no ring to save).
pub fn plan_round_others(space: Space, loaded: &[PhysCell], extra: &[(i32, i32)], interiors: &[u32], worlds: &[(u32, Vec<(i32, i32)>)]) -> Plan {
    if space != Space::Exterior {
        return plan_with(space, loaded, [0.0; 3], &[], interiors, worlds);
    }
    // Each player's square as a centre of its own: the first stands in for the player's.
    let Some((&first, rest)) = extra.split_first() else {
        // Nobody outdoors here: every exterior square goes; the rest as `plan_with` has it.
        let mut p = plan_with(Space::Interior(u32::MAX), loaded, [0.0; 3], &[], interiors, worlds);
        p.load.retain(|c| *c != PhysCell::Interior(u32::MAX));
        return p;
    };
    let at = [(first.0 as f32 + 0.5) * fnv_world::CELL_SIZE, (first.1 as f32 + 0.5) * fnv_world::CELL_SIZE, 0.0];
    plan_with(Space::Exterior, loaded, at, rest, interiors, worlds)
}

/// Keep the exterior squares `held` loaded on their own (no ring round them) in `plan`:
/// none of them is unloaded, and those not in `loaded` are loaded after the plan's own.
/// For a body killed further off than the squares kept round the player, whose ragdoll
/// needs the ground under it until it lies (nvforever `ragdoll::hold_ground`) [design].
pub fn hold(plan: &mut Plan, loaded: &[PhysCell], held: &[(i32, i32)]) {
    plan.unload.retain(|c| !matches!(*c, PhysCell::Exterior(x, y) if held.contains(&(x, y))));
    for &(x, y) in held {
        let c = PhysCell::Exterior(x, y);
        if !loaded.contains(&c) && !plan.load.contains(&c) {
            plan.load.push(c);
        }
    }
}

fn plan_one(space: Space, loaded: &[PhysCell], feet: [f32; 3], extra: &[(i32, i32)]) -> Plan {
    match space {
        Space::Interior(id) => Plan {
            unload: loaded.iter().copied().filter(|&c| c != PhysCell::Interior(id)).collect(),
            load: if loaded.contains(&PhysCell::Interior(id)) { vec![] } else { vec![PhysCell::Interior(id)] },
        },
        Space::Exterior => {
            let centre = cell_of(feet[0], feet[1]);
            let unload = loaded
                .iter()
                .copied()
                .filter(|&c| match c {
                    PhysCell::Exterior(x, y) => std::iter::once(centre).chain(extra.iter().copied()).all(|e| ring((x, y), e) > RADIUS + HYSTERESIS),
                    PhysCell::Interior(_) | PhysCell::World(..) => true,
                })
                .collect();
            let mut load: Vec<PhysCell> = Vec::new();
            for c in std::iter::once(centre).chain(extra.iter().copied()).flat_map(wanted).map(|(x, y)| PhysCell::Exterior(x, y)) {
                if !loaded.contains(&c) && !load.contains(&c) {
                    load.push(c);
                }
            }
            Plan { unload, load }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_world::CELL_SIZE;

    #[test]
    fn a_held_square_is_loaded_and_kept_alone() {
        let loaded = [PhysCell::Exterior(0, 0), PhysCell::Exterior(3, 0), PhysCell::Exterior(5, 5)];
        let mut p = plan(Space::Exterior, &loaded, at(0, 0));
        hold(&mut p, &loaded, &[(3, 0), (-4, 2)]);
        assert_eq!(p.unload, vec![PhysCell::Exterior(5, 5)], "the held one stays, the other far one goes");
        assert_eq!(p.load.len(), 8 + 1, "the player's 3x3 but the one in, and the held square alone");
        assert_eq!(p.load.last(), Some(&PhysCell::Exterior(-4, 2)), "after the player's own");
        assert!(!p.load.contains(&PhysCell::Exterior(-3, 2)), "no ring round it");
    }

    #[test]
    fn more_centres_keep_their_squares_loaded_too() {
        let p = plan_with(Space::Exterior, &[PhysCell::Exterior(10, 10), PhysCell::Exterior(40, 40)], at(0, 0), &[(10, 10)], &[], &[]);
        assert_eq!(p.unload, vec![PhysCell::Exterior(40, 40)], "far from every centre");
        assert_eq!(p.load.len(), 9 + 8, "the player's 3x3, the other's but the one in");
        assert_eq!(p.load[0], PhysCell::Exterior(0, 0), "the player's own first");
        assert!(p.load.contains(&PhysCell::Exterior(11, 11)));
        assert_eq!(plan_with(Space::Interior(7), &[], at(0, 0), &[(10, 10)], &[], &[]).load, vec![PhysCell::Interior(7)], "inside: the interior only");
    }

    #[test]
    fn other_interiors_stay_loaded_beside_the_space() {
        let p = plan_with(Space::Exterior, &[PhysCell::Interior(5), PhysCell::Interior(6)], at(0, 0), &[], &[5, 9], &[]);
        assert_eq!(p.unload, vec![PhysCell::Interior(6)], "one no player is in goes");
        assert!(p.load.contains(&PhysCell::Interior(9)) && !p.load.contains(&PhysCell::Interior(5)));
        let p = plan_with(Space::Interior(7), &[PhysCell::Interior(5)], at(0, 0), &[], &[5], &[]);
        assert!(p.unload.is_empty() && p.load == vec![PhysCell::Interior(7)]);
    }

    #[test]
    fn another_worldspaces_squares_stay_round_its_players() {
        let strip = 0x0010_0000;
        let loaded = [PhysCell::World(strip, 0, 0), PhysCell::World(strip, 9, 9), PhysCell::World(7, 0, 0)];
        let p = plan_with(Space::Exterior, &loaded, at(30, 30), &[], &[], &[(strip, vec![(1, 0)])]);
        assert!(p.unload.contains(&PhysCell::World(strip, 9, 9)) && p.unload.contains(&PhysCell::World(7, 0, 0)), "far, or no player's worldspace");
        assert!(!p.unload.contains(&PhysCell::World(strip, 0, 0)));
        assert_eq!(p.load.iter().filter(|c| matches!(c, PhysCell::World(..))).count(), 24, "the 5 x 5 but the one in");
    }

    #[test]
    fn with_no_player_of_its_own_only_the_players_squares_stay() {
        let loaded = [PhysCell::Exterior(0, 0), PhysCell::Exterior(10, 10), PhysCell::Interior(5)];
        let p = plan_round_others(Space::Exterior, &loaded, &[(10, 10)], &[5], &[]);
        assert_eq!(p.unload, vec![PhysCell::Exterior(0, 0)], "the server's own start square goes");
        assert_eq!(p.load.len(), 8, "the player's 3 x 3 but the one in");
        let p = plan_round_others(Space::Exterior, &loaded, &[], &[], &[]);
        assert_eq!(p.unload.len(), 3, "nobody: everything goes");
        assert!(p.load.is_empty());
    }

    fn at(gx: i32, gy: i32) -> [f32; 3] {
        [(gx as f32 + 0.5) * CELL_SIZE, (gy as f32 + 0.5) * CELL_SIZE, 0.0]
    }

    #[test]
    fn three_by_three_centre_first() {
        let w = wanted((-18, 0));
        assert_eq!(w.len(), 9);
        assert_eq!(w[0], (-18, 0));
        // The four edge neighbours before the corners.
        assert!(w[1..5].iter().all(|c| (c.0 + 18).abs() + c.1.abs() == 1));
        assert!(w[5..].iter().all(|c| (c.0 + 18).abs() == 1 && c.1.abs() == 1));
    }

    #[test]
    fn hysteresis_keeps_the_trailing_row() {
        let mut loaded: Vec<PhysCell> = wanted((0, 0)).into_iter().map(|(x, y)| PhysCell::Exterior(x, y)).collect();
        // One square east: three new cells, nothing dropped.
        let p = plan(Space::Exterior, &loaded, at(1, 0));
        assert!(p.unload.is_empty());
        assert_eq!(p.load, vec![PhysCell::Exterior(2, 0), PhysCell::Exterior(2, -1), PhysCell::Exterior(2, 1)]);
        loaded.extend(p.load);
        // Back west: nothing to do either way.
        assert_eq!(plan(Space::Exterior, &loaded, at(0, 0)), Plan::default());
        // Two squares east of the start: the west column (x = -1) is three away and goes.
        let p = plan(Space::Exterior, &loaded, at(2, 0));
        let mut gone = p.unload.clone();
        gone.sort();
        assert_eq!(gone, vec![PhysCell::Exterior(-1, -1), PhysCell::Exterior(-1, 0), PhysCell::Exterior(-1, 1)]);
        assert_eq!(p.load.len(), 3);
    }

    #[test]
    fn negative_coordinates_use_floor() {
        // Just west of x = 0 is square -1.
        assert_eq!(Space::Exterior.cell_at([-0.5, 10.0, 0.0]), PhysCell::Exterior(-1, 0));
    }

    #[test]
    fn interiors_hold_one_cell() {
        let loaded = vec![PhysCell::Exterior(0, 0), PhysCell::Exterior(1, 0)];
        let p = plan(Space::Interior(7), &loaded, [0.0; 3]);
        assert_eq!(p.unload, loaded);
        assert_eq!(p.load, vec![PhysCell::Interior(7)]);
        assert_eq!(plan(Space::Interior(7), &[PhysCell::Interior(7)], [0.0; 3]), Plan::default());
        // Back outside: the interior goes, the 3×3 comes.
        let p = plan(Space::Exterior, &[PhysCell::Interior(7)], at(3, 3));
        assert_eq!(p.unload, vec![PhysCell::Interior(7)]);
        assert_eq!(p.load[0], PhysCell::Exterior(3, 3));
        assert_eq!(p.load.len(), 9);
    }
}
