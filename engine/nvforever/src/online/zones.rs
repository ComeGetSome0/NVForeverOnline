//! An online server's safe zones (private fork, docs/design/online-server.md §9.5, phase
//! P6): where no player can hurt another. NPCs still fight players there.
//!
//! - **Named** in `--safe-zones <file>`, one a line (`#` for comments):
//!   `cell:<EditorID> [name]`, a whole cell (an interior, or an exterior cell), or
//!   `<reference> [radius] [name]`, a sphere of `radius` units ([`DEFAULT_RADIUS`]) round a
//!   placed reference (an XMarker, a trigger, anything placed), by Editor ID or hex FormID.
//!   The name is shown; without one, the cell's or the reference's.
//! - **A player's hit on another** is dropped when either stands in a zone
//!   ([`Zones::zone_of_hit`], logged once a second).
//! - **A player entering or leaving** one is told on its screen (a notice,
//!   `nvf_net::repl::pack_notice`), as the server sees its actor move.
//!
//! Not yet [design]: a trigger box's own volume (a sphere stands for it). Log: `zones: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// A reference's zone radius when its line gives none (units).
pub const DEFAULT_RADIUS: f32 = 500.0;

static LINES: OnceLock<Vec<String>> = OnceLock::new();

/// Read `--safe-zones` (main, at start).
pub fn set_file(path: Option<&std::path::Path>) -> Result<(), String> {
    let lines = match path {
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?.lines().map(|l| l.split('#').next().unwrap_or("").trim().to_string()).filter(|l| !l.is_empty()).collect(),
        None => Vec::new(),
    };
    let _ = LINES.set(lines);
    Ok(())
}

/// One zone.
#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Cell(FormId),
    Sphere { cell: FormId, at: [f32; 3], radius: f32 },
}

#[derive(Clone, Debug)]
struct Zone {
    shape: Shape,
    name: String,
}

/// A line read: the form as written, the radius and the name given.
fn parse(line: &str) -> (bool, &str, Option<f32>, Option<&str>) {
    let (cell, rest) = match line.strip_prefix("cell:") {
        Some(r) => (true, r.trim()),
        None => (false, line),
    };
    let mut w = rest.splitn(2, char::is_whitespace);
    let form = w.next().unwrap_or("");
    let tail = w.next().map(str::trim).unwrap_or("");
    if cell {
        return (true, form, None, Some(tail).filter(|t| !t.is_empty()));
    }
    let mut t = tail.splitn(2, char::is_whitespace);
    match t.next().and_then(|r| r.parse::<f32>().ok()) {
        Some(r) => (false, form, Some(r), t.next().map(str::trim).filter(|n| !n.is_empty())),
        None => (false, form, None, Some(tail).filter(|t| !t.is_empty())),
    }
}

/// The server's zones and who is in which (module notes).
#[derive(Default)]
pub struct Zones {
    zones: Option<Vec<Zone>>,
    /// Each player's zone as last told (by session: a new player in a slot is told its
    /// own, stage 5).
    told: BTreeMap<nvf_net::sessions::SessionId, Option<String>>,
    /// Hits dropped: how many, when last logged.
    dropped: (u32, f32),
    /// The client: notices heard, for the screen.
    pub notices: Vec<String>,
}

impl Zones {
    /// The zone a reference stands in, if any.
    fn zone_at(&self, world: &fnv_sim::World<'_>, r: FormId) -> Option<&str> {
        let zones = self.zones.as_ref()?;
        let (cell, pos) = world.peek(r).and_then(|s| Some((s.cell?, s.pos))).or_else(|| world.placed.get(r).and_then(|p| Some((p.cell?, p.pos))))?;
        let space = |c: FormId| world.placed.world_of(c).unwrap_or(c);
        zones
            .iter()
            .find(|z| match &z.shape {
                Shape::Cell(c) => *c == cell,
                Shape::Sphere { cell: zc, at, radius } => space(*zc) == space(cell) && (0..3).map(|i| (at[i] - pos[i]).powi(2)).sum::<f32>().sqrt() <= *radius,
            })
            .map(|z| z.name.as_str())
    }

    /// The zone that keeps a player's hit on another from landing: the attacker's or the
    /// target's. Logged once a second.
    pub(super) fn zone_of_hit(&mut self, world: &fnv_sim::World<'_>, by: FormId, target: FormId, now: f32) -> Option<String> {
        let z = self.zone_at(world, by).or_else(|| self.zone_at(world, target)).map(str::to_string)?;
        self.dropped.0 += 1;
        if now - self.dropped.1 >= 1.0 {
            info!("zones: a player's hit on another dropped in the safe zone {z} ({} so far)", self.dropped.0);
            self.dropped.1 = now;
        }
        Some(z)
    }
}

/// A player's game, each frame: the server's notices on this player's screen.
pub fn safe_zones_client(mut online_state: ResMut<OnlineState>, mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.notice_in);
    if online_state.link.is_none() {
        online_state.zones = Zones::default();
        return;
    }
    for n in heard.into_iter().chain(std::mem::take(&mut online_state.zones.notices)) {
        info!("zones: the server says: {n}");
        if let Some(c) = corner.as_deref_mut() {
            c.push(n.into());
        }
    }
}

/// The server, each frame (module notes).
pub fn safe_zones_server(mut online_state: ResMut<OnlineState>, sessions: Res<crate::online::Sessions>, script: Option<Res<nvf_play::script::ScriptState>>, sim: Option<Res<nvf_play::sim::SimState>>) {
    let online_state = &mut *online_state;
    online_state.repl.notice_in.clear();
    let Some(link) = online_state.link.as_ref() else {
        online_state.zones = Zones::default();
        return;
    };
    let (Some(rt), Some(sim)) = (script.as_deref().and_then(|s| s.rt.as_ref()), sim.as_deref()) else { return };
    let st = &mut online_state.zones;
    if st.zones.is_none() {
        let lines = LINES.get().cloned().unwrap_or_default();
        let mut zones = Vec::new();
        for l in &lines {
            let (cell, form, radius, name) = parse(l);
            let shape = if cell {
                sim.refs.cell_by_edid(form).or_else(|| fnv_game::functions::console::form(&rt.game, form).ok()).map(Shape::Cell)
            } else {
                fnv_game::functions::console::form(&rt.game, form).ok().and_then(|r| sim.world.placed.get(r)).and_then(|p| Some(Shape::Sphere { cell: p.cell?, at: p.pos, radius: radius.unwrap_or(DEFAULT_RADIUS) }))
            };
            match shape {
                Some(shape) => {
                    let name = name.map(str::to_string).unwrap_or_else(|| form.to_string());
                    zones.push(Zone { shape, name });
                }
                None => warn!("zones: {l:?}: no such cell or placed reference: left out"),
            }
        }
        info!("zones: {} safe zones (of {} listed): {}", zones.len(), lines.len(), zones.iter().map(|z| z.name.clone()).collect::<Vec<_>>().join(", "));
        st.zones = Some(zones);
    }
    // Who entered or left one.
    st.told.retain(|s, _| sessions.live(*s));
    for (id, p) in online_state.peers.slots() {
        let Some(actor) = p.actor else { continue };
        let Some(session) = sessions.session(id) else { continue };
        let now_in = st.zone_at(&sim.world, actor).map(str::to_string);
        let was = st.told.get(&session).cloned().flatten();
        if st.told.contains_key(&session) && was == now_in {
            continue;
        }
        st.told.insert(session, now_in.clone());
        let line = match (&now_in, &was) {
            (Some(z), _) => format!("Safe zone: {z}. No player can hurt you here."),
            (None, Some(_)) => "You left the safe zone.".to_string(),
            // Joined outside every zone: nothing to say.
            (None, None) => continue,
        };
        info!("zones: player {} {}", id + 1, if now_in.is_some() { "entered a safe zone" } else { "left a safe zone" });
        link.send_reliable(Some(id), repl::pack_notice(&line));
    }
}

impl Zones {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, session: nvf_net::sessions::SessionId) {
        self.told.remove(&session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_line_reads_its_form_radius_and_name() {
        assert_eq!(parse("cell:GSProspectorSaloonInterior Prospector Saloon"), (true, "GSProspectorSaloonInterior", None, Some("Prospector Saloon")));
        assert_eq!(parse("0x00107583 3000 Goodsprings"), (false, "0x00107583", Some(3000.0), Some("Goodsprings")));
        assert_eq!(parse("0x00107583"), (false, "0x00107583", None, None));
        assert_eq!(parse("GSChetRef the store"), (false, "GSChetRef", None, Some("the store")));
    }
}
