//! The server's travel points (docs/design/online-server.md §26.212; the owner,
//! 2026-12-19): on an online server a player has no fast travel from the World Map (an
//! admin keeps it: `passages`, `nvf_play::pipboy::data::travel`); it goes between travel
//! points, terminals a plugin places.
//!
//! - **A point**: every placed reference whose Editor ID (or its base's) starts with
//!   `MPFastTravelPoint` ([`ESP_POINT`]: the owner's `FastTravelPoints.esp`), by Editor
//!   ID, never by FormID. Its name is what follows ([`point_name`]:
//!   `MPFastTravelPointGoodSprings`, "Good Springs").
//! - **Told** to each player's game once it is in the world (`repl::Term::Points`): there a
//!   point's terminal, activated, opens the World Map with the other points alone.
//! - **A trip** (`repl::Term::Travel`): the server takes it from a living player who
//!   stands within reach of the point it names as its own, is not hunted (in combat) and
//!   names another point; it tells the player's game to go there (`Life::SpawnAt` with no
//!   kit, as an admin's `tp`) and the authority takes its arrival there
//!   (`authority::Authority::expect`). A refusal is a notice in the player's language
//!   (`lang`, `travel.*`).
//! - **The scripts** (§26.298): a trip the server would make may be refused, in words of
//!   their own (`can_travel`), or cost caps (`travel_price`), taken as one operation before
//!   the player goes; they hear of each made (`travel`).
//! - **Where it arrives** ([`arrival`]): at the point's linked reference when the plugin
//!   gives it one (`XLKR`: a marker with a heading), else [`FRONT`] units before the
//!   terminal's screen, facing it [observed, the batch 27 live check, §26.213: the screen
//!   of the owner's terminals (base 0x000EAC00, hung on a wall) faces its model's +X, and
//!   -Y is behind the wall's corner; the player's game settles the feet as for any travel].
//!
//! Log: `travel points: ...`.

use crate::online::lang;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net::Place;
use nvf_net::repl::{self, Term};
use nvf_net::sessions::SessionId;
use std::collections::BTreeSet;

/// What a travel point's Editor ID starts with (module notes).
pub const ESP_POINT: &str = "MPFastTravelPoint";
/// How far before a point's terminal a trip arrives (units) [design: within reach of it,
/// clear of the desk it stands on].
pub const FRONT: f32 = 90.0;
/// The game's caps, a trip's price (`travel_price`).
const CAPS: u32 = 0x0F;

/// A travel point: its terminal, its name and where a trip to it arrives.
#[derive(Debug, Clone, PartialEq)]
struct Point {
    reference: u32,
    name: String,
    place: Place,
    feet: [f32; 3],
    yaw: f32,
}

/// The server's travel points (module notes).
#[derive(Resource, Default)]
pub struct TravelPoints {
    /// Read once the world is there.
    points: Option<Vec<Point>>,
    /// The sessions told the list.
    told: BTreeSet<SessionId>,
}

impl TravelPoints {
    /// A stream started again (`server::retell`): the list is told again.
    pub(super) fn tell_again(&mut self, s: SessionId) {
        self.told.remove(&s);
    }
}

/// The name shown for a point: its Editor ID after [`ESP_POINT`], `_` as a space and a
/// space before each capital that follows a small letter (`GoodSprings`: "Good Springs");
/// none when nothing but digits follows.
pub(super) fn point_name(edid: &str) -> Option<String> {
    let tail = edid.get(ESP_POINT.len()..)?.replace('_', " ");
    let mut name = String::new();
    let mut before = ' ';
    for c in tail.trim().chars() {
        if c.is_uppercase() && before.is_lowercase() {
            name.push(' ');
        }
        name.push(c);
        before = c;
    }
    (!name.is_empty() && !name.chars().all(|c| c.is_ascii_digit())).then_some(name)
}

/// Where a trip to a terminal at `pos`, turned `yaw` (radians, clockwise from north),
/// arrives when it has no linked reference: [`FRONT`] units before its screen (the
/// model's +X), and the heading that faces it (module notes).
pub(super) fn arrival(pos: [f32; 3], yaw: f32) -> ([f32; 3], f32) {
    ([pos[0] + FRONT * yaw.cos(), pos[1] - FRONT * yaw.sin(), pos[2]], yaw - std::f32::consts::FRAC_PI_2)
}

/// The points of the load order (module notes).
fn read(sim: &nvf_play::sim::SimState, data: &fnv_game::data::GameData) -> Vec<Point> {
    let prefix = ESP_POINT.to_ascii_lowercase();
    let named = |e: Option<&String>| e.is_some_and(|e| e.to_ascii_lowercase().starts_with(&prefix));
    let bases: BTreeSet<FormId> = data.edids.iter().filter(|(e, _)| e.starts_with(&prefix)).map(|(_, id)| *id).collect();
    let placed = sim.world.placed;
    let place_of = |cell: FormId| placed.world_of(cell).map_or(Place::Interior(cell.0), |w| Place::Exterior(w.0));
    let mut points = Vec::new();
    for (r, p) in &placed.refs {
        let Some(cell) = p.cell else { continue };
        if !(named(p.edid.as_ref()) || bases.contains(&p.base)) || p.initially_disabled() {
            continue;
        }
        let name = p.edid.as_deref().filter(|_| named(p.edid.as_ref())).and_then(point_name).or_else(|| sim.name(cell).map(str::to_string)).unwrap_or_else(|| format!("Point {}", points.len() + 1));
        let linked = p.linked.and_then(|l| placed.get(l)).and_then(|l| Some((place_of(l.cell?), l.pos, l.rot[2])));
        let (place, feet, yaw, how) = match linked {
            Some((place, feet, yaw)) => (place, feet, yaw, "at its linked reference"),
            None => {
                let (feet, yaw) = arrival(p.pos, p.rot[2]);
                (place_of(cell), feet, yaw, "before the terminal")
            }
        };
        info!("travel points: {r} {} ({name:?}) in {place:?}: a trip arrives {how}, ({:.0}, {:.0}, {:.0})", p.edid.as_deref().unwrap_or("-"), feet[0], feet[1], feet[2]);
        points.push(Point { reference: r.0, name, place, feet, yaw });
    }
    points.sort_by_key(|p| p.reference);
    points.truncate(repl::TERM_POINTS);
    info!("travel points: {} (terminals whose Editor ID starts with {ESP_POINT})", points.len());
    points
}

/// Why the trip from point `from` to point `to` is not made (its text's key, `lang`), if
/// it is not: `points` the server's, then whether the player lives, is hunted, and why its
/// own point is out of its reach (if it is).
fn refusal(points: &[u32], from: u32, to: u32, alive: bool, hunted: bool, out_of_reach: bool) -> Option<&'static str> {
    if !points.contains(&from) || !points.contains(&to) || from == to {
        return Some("travel.no-point");
    }
    if !alive {
        return Some("travel.dead");
    }
    if out_of_reach {
        return Some("travel.too-far");
    }
    hunted.then_some("travel.combat")
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn travel_points_server(
    time: Res<Time<Real>>,
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut vet: ResMut<crate::online::ServerChecks>,
    mut st: ResMut<TravelPoints>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut scripts: Option<NonSendMut<super::scripting::Scripts>>,
) {
    let online_state = &mut *online_state;
    let asked = std::mem::take(&mut online_state.terminals.travels);
    if online_state.link.as_ref().is_none_or(|l| !l.is_host()) {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref().and_then(|s| s.rt.as_ref())) else { return };
    let st = &mut *st;
    let points = st.points.get_or_insert_with(|| read(sim, rt.game.data));
    let link = online_state.link.as_ref().expect("hosting");
    // The list, to each player's game once it is in the world.
    st.told.retain(|s| sessions.iter().any(|e| e.id == *s && e.closing.is_none()));
    for e in sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()) {
        if online_state.peers.of(e.id).is_none() || !st.told.insert(e.id) {
            continue;
        }
        link.send_to(e.id, repl::pack_term(&Term::Points { points: points.iter().map(|p| (p.reference, p.name.clone())).collect() }));
    }
    let now = time.elapsed_secs();
    for (id, from, to) in asked {
        if !sessions.live(id) {
            continue;
        }
        let who = sessions.name(id).unwrap_or("?").to_string();
        let l = online_state.langs.get(&id).map_or(lang::ENGLISH, String::as_str);
        let actor = online_state.peers.stand_in(id);
        let known: Vec<u32> = points.iter().map(|p| p.reference).collect();
        let far = actor.is_none_or(|a| super::terminals::out_of_reach(&sim.world, a, from).is_some());
        // In combat: hurt or struck in the last 10 s (`combat_lock`, §26.223), not an NPC's hunt,
        // which could last without end.
        let hunted = crate::online::server::combat_lock::fighting(id);
        if let Some(why) = refusal(&known, from, to, !chars.life.holds_dead(id), hunted, far) {
            info!("travel points: {who}'s trip from {from:08X} to {to:08X} refused: {why}");
            link.send_to(id, repl::pack_notice(&lang::text(l, why, &[])));
            continue;
        }
        let (Some(a), Some(b)) = (points.iter().find(|p| p.reference == from), points.iter().find(|p| p.reference == to)) else { continue };
        let (by, start, end) = (super::scripting::who(online_state, &sessions, id), a.name.clone(), b.name.clone());
        let mut price = 0;
        if let Some(sc) = scripts.as_deref_mut().filter(|sc| sc.hooks("can_travel") || sc.hooks("travel_price")) {
            if let Some(nvf_lua::Answer::Allow(Err(why))) = sc.hook(&nvf_lua::Hook::CanTravel { who: by.clone(), from: start.clone(), to: end.clone() }) {
                info!("travel points: a script refuses {who}'s trip from {start} to {end}: {why}");
                link.send_to(id, repl::pack_notice(&why));
                continue;
            }
            if let Some(nvf_lua::Answer::Number(n)) = sc.hook(&nvf_lua::Hook::TravelPrice { who: by.clone(), from: start.clone(), to: end.clone(), price: 0.0 }) {
                price = n.clamp(0.0, 1.0e6).round() as i32;
            }
        }
        if price > 0 {
            let actors = super::ops::Live::actors_of(&online_state.peers, &sessions);
            let paid = super::ops::take_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, id, "travel", &[(CAPS, price)]);
            if !matches!(paid, super::ops::Outcome::Done(_)) {
                info!("travel points: {who} cannot pay {price} caps from {start} to {end}: {paid:?}");
                link.send_to(id, repl::pack_notice(&lang::text(l, "travel.no-caps", &[("caps", &price)])));
                continue;
            }
            chars.characters.recount(id, CAPS);
            link.send_to(id, repl::pack_notice(&lang::text(l, "travel.paid", &[("caps", &price)])));
        }
        super::scripting::emit(nvf_lua::Event::Travel { who: by, from: start, to: end });
        let (world, interior) = match b.place {
            Place::Interior(c) => (0, c),
            Place::Exterior(w) => (w, 0),
        };
        vet.authority.expect(id, b.place, b.feet, now);
        link.send_to(id, repl::pack_life(&repl::Life::SpawnAt { world, interior, pos: b.feet, yaw: b.yaw, kit: Vec::new() }));
        info!("travel points: {who} travels from {} to {} ({:.0}, {:.0}, {:.0})", a.name, b.name, b.feet[0], b.feet[1], b.feet[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_is_named_by_its_editor_id() {
        assert_eq!(point_name("MPFastTravelPointGoodSprings"), Some("Good Springs".into()));
        assert_eq!(point_name("MPFastTravelPointPrimm"), Some("Primm".into()));
        assert_eq!(point_name("MPFastTravelPoint_New_Vegas"), Some("New Vegas".into()));
        assert_eq!(point_name("MPFastTravelPointNCR"), Some("NCR".into()));
        assert_eq!(point_name("MPFastTravelPoint"), None);
        assert_eq!(point_name("MPFastTravelPoint02"), None);
    }

    #[test]
    fn a_trip_arrives_before_the_terminal_facing_it() {
        use std::f32::consts::FRAC_PI_2;
        // A terminal not turned: its screen looks east, the player stands to its east,
        // looking west.
        let (feet, yaw) = arrival([100.0, 200.0, 5.0], 0.0);
        assert!((feet[0] - (100.0 + FRONT)).abs() < 1e-3 && (feet[1] - 200.0).abs() < 1e-3 && feet[2] == 5.0);
        assert!((yaw + FRAC_PI_2).abs() < 1e-6);
        // Turned a quarter clockwise: the screen looks south, the player to its south,
        // looking north.
        let (feet, yaw) = arrival([0.0; 3], FRAC_PI_2);
        assert!(feet[0].abs() < 1e-3 && (feet[1] + FRONT).abs() < 1e-3 && yaw.abs() < 1e-6);
    }

    #[test]
    fn a_trip_is_between_two_points_within_reach_alive_and_out_of_combat() {
        let points = [1, 2, 3];
        assert_eq!(refusal(&points, 1, 2, true, false, false), None);
        assert_eq!(refusal(&points, 1, 1, true, false, false), Some("travel.no-point"), "to itself");
        assert_eq!(refusal(&points, 1, 9, true, false, false), Some("travel.no-point"));
        assert_eq!(refusal(&points, 9, 2, true, false, false), Some("travel.no-point"), "not from a point");
        assert_eq!(refusal(&points, 1, 2, false, false, false), Some("travel.dead"));
        assert_eq!(refusal(&points, 1, 2, true, false, true), Some("travel.too-far"));
        assert_eq!(refusal(&points, 1, 2, true, true, false), Some("travel.combat"));
    }
}
