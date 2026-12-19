//! The ways a player may go from one place to another (private fork,
//! docs/design/online-server.md §26.6): an online server takes a change of place, or a jump
//! in one, only by one of them; before, any was taken. Read once from the load order.
//!
//! - **A door** that leads elsewhere: the player last stood by it ([`LEAVE`]) and arrives
//!   where it leads ([`ARRIVE`]); the door unlocked in the server's world, or its key held
//!   (`checks::passable`, §26.20).
//! - **A fast travel**, from outdoors: to a map marker (or the reference it lands at,
//!   [`MARKER`]), or beside another player outdoors. An admin's alone (§26.208: the
//!   players travel between the server's points, `travel_points`, by the server's word).
//! - **A script's move of the player** (`player.MoveTo`, `MoveToMarkerWithFade`: a lift, a
//!   trip a conversation offers): the player's own game runs those scripts, so the server
//!   takes an arrival at any reference some script moves the player to [design: the server
//!   does not know which script ran; it is logged].
//! - **The server's own word** (a join, a respawn, a player put back), which
//!   `authority` keeps ([`super::authority::Authority::expect`]).

use fnv_game::data::GameData;
use fnv_sim::refs::RefTable;
use fnv_sim::FormId;
use nvf_net::net::Place;

/// How far from a door a player may have last been heard (its last state before the
/// loading screen, with a little lag) [design].
pub const LEAVE: f32 = 1200.0;
/// How far from a door's arrival point (or where the server put it) it may be first heard.
pub const ARRIVE: f32 = 700.0;
/// How far from a map marker a fast travel may land.
pub const MARKER: f32 = 2500.0;
/// The functions that move a reference to a marker [observed:
/// schemas/script/functions.json: MoveTo 0x109E, MoveToMarkerWithFade 0x124F].
const MOVES: [u16; 2] = [0x109E, 0x124F];

/// A spot: where, and the feet.
type Spot = (Place, [f32; 3]);

/// Whether two spots are within `far` of each other in one place (height aside).
pub fn near(a: Spot, b: Spot, far: f32) -> bool {
    a.0 == b.0 && (a.1[0] - b.1[0]).hypot(a.1[1] - b.1[1]) <= far
}

/// The place `cell` is in.
fn place_of_cell(refs: &RefTable, cell: FormId) -> Place {
    refs.world_of(cell).map_or(Place::Interior(cell.0), |w| Place::Exterior(w.0))
}

/// Every way (module notes).
#[derive(Default)]
pub struct Passages {
    doors: Vec<(FormId, Spot, Spot)>,
    markers: Vec<Spot>,
    scripted: Vec<Spot>,
}

impl Passages {
    pub fn read(refs: &RefTable, data: &GameData) -> Passages {
        let mut p = Passages::default();
        let at = |id: FormId| refs.get(id).and_then(|r| Some((place_of_cell(refs, r.cell?), r.pos)));
        for (&id, r) in &refs.refs {
            let Some(here) = r.cell.map(|c| (place_of_cell(refs, c), r.pos)) else { continue };
            if let Some((t, cell)) = r.teleport.as_ref().and_then(|t| Some((t, refs.teleport_cell(t)?))) {
                p.doors.push((id, here, (place_of_cell(refs, cell), t.pos)));
            }
            if r.map_marker.is_some() {
                p.markers.push(here);
                p.markers.extend(r.linked.and_then(at));
            }
        }
        for u in &data.units {
            u.program.walk(&mut |s| {
                let fnv_script::ir::Stmt::Call { call } = s else { return };
                let form = |r| match u.unit.slot(r) {
                    Some(fnv_script::unit::RefSlot::Form(f)) => Some(FormId(f)),
                    _ => None,
                };
                if !MOVES.contains(&call.opcode) || call.on.and_then(form) != Some(FormId::PLAYER_REF) {
                    return;
                }
                if let Some(fnv_script::ir::Arg::Ref(r)) = call.args.first() {
                    p.scripted.extend(form(*r).and_then(at));
                }
            });
        }
        bevy::log::info!("authority: {} doors that lead elsewhere, {} places to fast travel to, {} places scripts move a player to", p.doors.len(), p.markers.len(), p.scripted.len());
        p
    }

    /// How a player gets from `from` to `to` (`others`: where the other players are;
    /// `passable`: whether it may pass a door, unlocked or with its key; `travels`: whether
    /// it may fast travel, an admin), in words; `None`: no way.
    pub fn way(&self, from: Spot, to: Spot, others: &[Spot], passable: &dyn Fn(FormId) -> bool, travels: bool) -> Option<&'static str> {
        let doors = || self.doors.iter().filter(|(_, a, b)| near(*b, to, ARRIVE) && near(*a, from, LEAVE));
        if doors().any(|(d, _, _)| passable(*d)) {
            return Some("a door");
        }
        let outdoors = |s: Spot| matches!(s.0, Place::Exterior(_));
        if travels && outdoors(from) && outdoors(to) {
            if self.markers.iter().any(|m| near(*m, to, MARKER)) {
                return Some("a fast travel");
            }
            if others.iter().any(|o| near(*o, to, MARKER)) {
                return Some("a fast travel to a player");
            }
        }
        self.scripted.iter().any(|m| near(*m, to, ARRIVE)).then_some("a script's move")
    }

    /// Whether a door from `from` to `to` is there but locked to the player (`passable`).
    pub fn locked_door(&self, from: Spot, to: Spot, passable: &dyn Fn(FormId) -> bool) -> bool {
        self.doors.iter().any(|(d, a, b)| near(*b, to, ARRIVE) && near(*a, from, LEAVE) && !passable(*d))
    }

    #[cfg(test)]
    pub fn of(doors: Vec<(Spot, Spot)>, markers: Vec<Spot>, scripted: Vec<Spot>) -> Passages {
        let doors = doors.into_iter().enumerate().map(|(i, (a, b))| (FormId(0x100 + i as u32), a, b)).collect();
        Passages { doors, markers, scripted }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_door_a_marker_and_a_scripts_move_are_ways_and_nothing_else_is() {
        let (out, shop, lift) = (Place::Exterior(1), Place::Interior(7), Place::Interior(8));
        let p = Passages::of(vec![((out, [0.0; 3]), (shop, [50.0, 0.0, 0.0]))], vec![(out, [90_000.0, 0.0, 0.0])], vec![(lift, [10.0, 0.0, 0.0])]);
        let by = |from, to| p.way(from, to, &[(out, [-70_000.0, 0.0, 0.0])], &|_| true, true);
        assert_eq!(by((out, [300.0, 0.0, 0.0]), (shop, [60.0, 5.0, 0.0])), Some("a door"));
        assert_eq!(by((out, [5000.0, 0.0, 0.0]), (shop, [60.0, 5.0, 0.0])), None, "too far from the door");
        assert_eq!(by((out, [300.0, 0.0, 0.0]), (shop, [4000.0, 5.0, 0.0])), None, "not where the door leads");
        assert_eq!(by((shop, [50.0, 0.0, 0.0]), (out, [0.0; 3])), None, "a door is one way; its other side is its own");
        assert_eq!(by((out, [0.0; 3]), (out, [90_300.0, 0.0, 0.0])), Some("a fast travel"));
        assert_eq!(by((shop, [0.0; 3]), (out, [90_300.0, 0.0, 0.0])), None, "no fast travel from indoors");
        assert_eq!(by((out, [0.0; 3]), (out, [-70_100.0, 0.0, 0.0])), Some("a fast travel to a player"));
        assert_eq!(by((shop, [0.0; 3]), (lift, [0.0; 3])), Some("a script's move"));
        assert_eq!(by((out, [0.0; 3]), (out, [40_000.0, 0.0, 0.0])), None);
        // A player who is no admin has no fast travel (§26.208); the doors stay.
        let player = |from, to| p.way(from, to, &[(out, [-70_000.0, 0.0, 0.0])], &|_| true, false);
        assert_eq!(player((out, [0.0; 3]), (out, [90_300.0, 0.0, 0.0])), None);
        assert_eq!(player((out, [0.0; 3]), (out, [-70_100.0, 0.0, 0.0])), None);
        assert_eq!(player((out, [300.0, 0.0, 0.0]), (shop, [60.0, 5.0, 0.0])), Some("a door"));
        // A door locked to the player is no way (§26.20).
        let locked = |d: FormId| d != FormId(0x100);
        assert_eq!(p.way((out, [300.0, 0.0, 0.0]), (shop, [60.0, 5.0, 0.0]), &[], &locked, true), None);
        assert!(p.locked_door((out, [300.0, 0.0, 0.0]), (shop, [60.0, 5.0, 0.0]), &locked));
        assert!(!p.locked_door((out, [300.0, 0.0, 0.0]), (shop, [60.0, 5.0, 0.0]), &|_| true));
    }
}
