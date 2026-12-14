//! An admin's teleport (docs/design/online-server.md §26.139): where `tp` puts a player.
//!
//! - **The server decides**: the console's `tp <player> <where>` (and the chat's `/tp`,
//!   `/goto`, `/bring`, which `admin::chat_line` turns into it) works out the place here,
//!   tells the player's game to go there (`Life::SpawnAt` with no kit, as a script's
//!   `teleport` and a house's put-out do) and the authority takes its arrival there
//!   (`authority::Authority::expect`, by `admin::admin`). Nothing falls back to the
//!   server's start place: every place is a player's, a cell's, a reference's or a map
//!   marker's [design].
//! - **Where** (`<where>`), tried in this order:
//!   1. `@<player>`: beside that player (its number or the start of its name), as a fast
//!      travel to an online player lands (`nvf_play::pipboy::data::travel::beside`);
//!   2. `<x> <y> <z>`: those coordinates in the moved player's own place (its interior,
//!      or its worldspace); the game's arrival rule settles the feet as for any travel;
//!   3. a cell's Editor ID or FormID: where the console's `coc` arrives
//!      (`nvf_play::console::coc`: its marker or a door's arrival into it);
//!   4. a placed reference's Editor ID, or its FormID (`0x` or eight digits): where it
//!      stands (a map marker: its linked reference, as a fast travel);
//!   5. a map marker's name as the World Map shows it (any case; the start of one name);
//!   6. a cell's name (any case; the start of one name).
//! - **Not**: a dead player (a `SpawnAt` to a dead player's game brings it back: the
//!   respawn's work, not a teleport's), nor a player to itself (`@` the same player).
//!
//! Log: `admin: ...` (the answers).

use crate::online::OnlineState;
use fnv_sim::FormId;
use nvf_net::net::Place;
use nvf_play::sim::SimState;

/// The game data the names are read from (the server's `WorldData`, leaked for the run).
pub(super) type Data = (&'static fnv_esm::LoadOrder<'static>, &'static fnv_esm::Schema, &'static fnv_world::WorldIndex);

/// A place a player is sent to: worldspace (0 indoors), interior (0 outdoors), feet,
/// facing (radians, compass) and what it is, for the answer.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Trip {
    pub world: u32,
    pub interior: u32,
    pub feet: [f32; 3],
    pub yaw: f32,
    pub what: String,
}

impl Trip {
    /// The place as the network says it.
    pub fn place(&self) -> Place {
        if self.interior != 0 { Place::Interior(self.interior) } else { Place::Exterior(self.world) }
    }

    fn at(place: Place, feet: [f32; 3], yaw: f32, what: String) -> Trip {
        match place {
            Place::Interior(c) => Trip { world: 0, interior: c, feet, yaw, what },
            Place::Exterior(w) => Trip { world: w, interior: 0, feet, yaw, what },
        }
    }
}

/// Three numbers: coordinates.
fn coordinates(to: &str) -> Option<[f32; 3]> {
    let n: Vec<f32> = to.split([' ', ',']).filter(|w| !w.is_empty()).map(str::parse::<f32>).collect::<Result<_, _>>().ok()?;
    let p: [f32; 3] = n.try_into().ok()?;
    p.iter().all(|x| x.is_finite() && x.abs() < 1.0e7).then_some(p)
}

/// A FormID written as one: `0x` first, or eight hex digits.
fn form_id(text: &str) -> Option<FormId> {
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).or((text.len() == 8).then_some(text))?;
    u32::from_str_radix(hex, 16).ok().map(FormId)
}

/// The one of `names` that is `text` (any case), else the one that starts so; `Err` when
/// more than one fits (up to six named) and `Ok(None)` when none does.
fn one_named<T: Clone>(names: &[(String, T)], text: &str, kind: &str) -> Result<Option<T>, String> {
    let low = text.to_lowercase();
    let mut found: Vec<&(String, T)> = names.iter().filter(|(n, _)| n.to_lowercase() == low).collect();
    if found.is_empty() {
        found = names.iter().filter(|(n, _)| !n.is_empty() && n.to_lowercase().starts_with(&low)).collect();
    }
    let mut shown: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
    shown.sort_unstable();
    shown.dedup();
    match found.as_slice() {
        [] => Ok(None),
        [(_, t)] => Ok(Some(t.clone())),
        many => Err(format!("{text:?} names {} {kind}s ({}{}): give more of the name or its Editor ID", many.len(), shown.iter().take(6).copied().collect::<Vec<_>>().join(", "), if shown.len() > 6 { ", ..." } else { "" })),
    }
}

/// Where a placed reference stands: its worldspace's or its interior's place (a map
/// marker: its linked reference's, where a fast travel arrives [documented: GECK wiki
/// SetOnFastTravelEventHandler]).
fn reference_trip(sim: &SimState, r: FormId, what: String) -> Option<Trip> {
    let refs = sim.refs;
    let placed = refs.get(r)?;
    let dest = placed.map_marker.and(placed.linked).and_then(|l| refs.get(l)).unwrap_or(placed);
    let cell = dest.cell?;
    let place = match refs.cell_world.get(&cell) {
        Some(w) => Place::Exterior(w.0),
        None => Place::Interior(cell.0),
    };
    Some(Trip::at(place, dest.pos, dest.rot[2], what))
}

/// Where the console's `coc <name>` arrives.
fn cell_trip(sim: &SimState, name: &str) -> Result<Trip, String> {
    let (t, shown) = nvf_play::console::coc(sim, name)?;
    let what = format!("cell {shown}");
    Ok(match (t.world, t.interior) {
        (_, Some(c)) => Trip { world: 0, interior: c, feet: t.feet, yaw: t.heading_deg.to_radians(), what },
        (w, None) => Trip { world: w.unwrap_or(0), interior: 0, feet: t.feet, yaw: t.heading_deg.to_radians(), what },
    })
}

/// Where `tp` sends player `mover` (module notes): `to` is the `<where>`.
pub(super) fn destination(online_state: &OnlineState, sim: &SimState, data: Option<Data>, mover: u8, to: &str) -> Result<Trip, String> {
    let to = to.trim();
    if to.is_empty() {
        return Err("tp <player> <@player | x y z | cell | reference | map marker>".into());
    }
    // 1. Another player.
    if let Some(who) = to.strip_prefix('@') {
        let id = super::admin::player_named(online_state, who.trim())?;
        if id == mover {
            return Err("that is the same player".into());
        }
        let p = online_state.peers.slot(id).ok_or("no such player")?;
        let (_, st) = p.samples.back().ok_or_else(|| format!("{} is not in the world yet", p.name))?;
        let feet = nvf_play::pipboy::data::travel::beside(st.feet, st.yaw);
        return Ok(Trip::at(st.place, feet, st.yaw, format!("beside {}", p.name)));
    }
    // 2. Coordinates in the moved player's place.
    if let Some(feet) = coordinates(to) {
        let p = online_state.peers.slot(mover).ok_or("no such player")?;
        let (_, st) = p.samples.back().ok_or_else(|| format!("{} is not in the world yet: coordinates are in its own place", p.name))?;
        return Ok(Trip::at(st.place, feet, st.yaw, format!("({:.0}, {:.0}, {:.0}) where it is", feet[0], feet[1], feet[2])));
    }
    // 3. A cell by Editor ID or FormID (its own refusal when the cell is there but has
    // nowhere to arrive).
    let refs = sim.refs;
    let cell_named = refs.cell_edids.contains_key(&to.to_ascii_lowercase()) || nvf_play::console::parse_form_id(to).is_some_and(|c| refs.by_cell.contains_key(&c));
    if cell_named {
        return cell_trip(sim, to);
    }
    // 4. A placed reference by Editor ID or FormID.
    let r = refs.edids.get(&to.to_ascii_lowercase()).copied().or_else(|| form_id(to).filter(|f| refs.get(*f).is_some()));
    if let Some(r) = r {
        return reference_trip(sim, r, format!("reference {to}")).ok_or_else(|| format!("{to} is placed nowhere"));
    }
    // 5. A map marker by its name, then 6. a cell by its name.
    if let Some((lo, schema, index)) = data {
        let markers: Vec<(String, (u32, String))> = nvf_play::pipboy::data::map_markers(lo, schema, refs).into_iter().map(|m| (m.name.clone(), (m.form, m.name))).collect();
        if let Some((form, name)) = one_named(&markers, to, "map marker")? {
            return reference_trip(sim, FormId(form), format!("map marker {name}")).ok_or_else(|| format!("{name} is placed nowhere"));
        }
        let cells: Vec<(String, u32)> = index.cells.values().filter_map(|c| Some((c.name.clone()?, c.form_id))).filter(|(_, c)| refs.by_cell.contains_key(&FormId(*c))).collect();
        if let Some(c) = one_named(&cells, to, "cell")? {
            let mut t = cell_trip(sim, &format!("{c:08X}"))?;
            t.what = format!("cell {}", index.cells.get(&c).and_then(|c| c.name.clone()).unwrap_or_else(|| FormId(c).to_string()));
            return Ok(t);
        }
    }
    Err(format!("no player, cell, reference or map marker {to:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_numbers_are_coordinates() {
        assert_eq!(coordinates("100 -200.5 30"), Some([100.0, -200.5, 30.0]));
        assert_eq!(coordinates("100, -200, 30"), Some([100.0, -200.0, 30.0]));
        assert_eq!((coordinates("100 200"), coordinates("1 2 3 4"), coordinates("Goodsprings")), (None, None, None));
        assert_eq!(coordinates("1 NaN 3"), None);
    }

    #[test]
    fn a_form_id_has_its_0x_or_eight_digits() {
        assert_eq!(form_id("0x1A2B"), Some(FormId(0x1A2B)));
        assert_eq!(form_id("0010AC56"), Some(FormId(0x0010_AC56)));
        // A word that is hex is a name, not a FormID.
        assert_eq!((form_id("Cafe"), form_id("Goodsprings")), (None, None));
    }

    #[test]
    fn a_name_is_whole_first_then_its_start_and_only_one() {
        let names = vec![("Goodsprings".to_string(), 1), ("Goodsprings Cemetery".to_string(), 2), ("Primm".to_string(), 3), ("Prospector Saloon".to_string(), 4)];
        assert_eq!(one_named(&names, "goodsprings", "map marker"), Ok(Some(1)));
        assert_eq!(one_named(&names, "prim", "map marker"), Ok(Some(3)));
        assert_eq!(one_named(&names, "Vault 21", "map marker"), Ok(None));
        assert!(one_named(&names, "pr", "map marker").is_err_and(|e| e.contains("2 map markers")));
    }
}
