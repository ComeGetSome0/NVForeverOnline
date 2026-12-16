//! An online server's safe zones (private fork, docs/design/online-server.md §9.5, phase
//! P6): where no player can hurt another. NPCs still fight players there.
//!
//! - **Placed in a plugin** (§26.154): every placed reference whose own Editor ID, or its
//!   base's, starts with `NVFSafeZone` ([`ESP_ZONE`], any case) is a zone of its own
//!   primitive's volume: a trigger box (or sphere) drawn in the editor, turned and scaled
//!   with the reference, so a zone takes any area, a square, a street, a long strip.
//!   `NVFSafeZone_Goodsprings` is shown as "Goodsprings" (`_` a space). A reference with
//!   no primitive stands for a sphere of [`DEFAULT_RADIUS`]; one initially disabled is
//!   left out.
//! - **Named** in `--safe-zones <file>`, one a line (`#` for comments):
//!   `cell:<EditorID> [name]`, a whole cell (an interior, or an exterior cell), or
//!   `<reference> [radius] [name]`: a placed reference (an XMarker, a trigger, anything
//!   placed), by Editor ID or hex FormID; with a radius, a sphere of `radius` units round
//!   it; without one, its primitive's volume (a trigger box) when it has one, else a
//!   sphere of [`DEFAULT_RADIUS`].
//!   The name is shown; without one, the cell's or the reference's.
//! - **A player's hit on another** is dropped when either stands in a zone
//!   ([`Zones::zone_of_hit`], logged once a second).
//! - **A player entering or leaving** one is told on its screen (a notice,
//!   `nvf_net::repl::pack_notice`), as the server sees its actor move.
//!
//! A player is in a volume when its feet or its middle ([`BODY_MIDDLE`] over them) are:
//! the feet of one standing on a floor can lie a little under a box drawn on it.
//! Log: `zones: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl;
use nvf_play::script_events::{TriggerKind, TriggerShape};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// A reference's zone radius when its line gives none (units).
pub const DEFAULT_RADIUS: f32 = 500.0;

/// The Editor ID prefix of a plugin's safe zone references (module notes).
pub const ESP_ZONE: &str = "NVFSafeZone";

/// How far over its feet a player's middle is tested against a volume (units; a
/// character is about 128 tall) [engineering choice].
const BODY_MIDDLE: f32 = 64.0;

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
    /// A placed primitive's volume (a trigger box or sphere) at its reference's pose.
    Volume { cell: FormId, shape: TriggerShape },
}

/// The shown name of a plugin's zone reference: its Editor ID's tail after [`ESP_ZONE`],
/// `_` a space; none when nothing but digits follows.
fn zone_name(edid: &str) -> Option<String> {
    let tail = edid.get(ESP_ZONE.len()..)?.replace('_', " ");
    let tail = tail.trim();
    (!tail.is_empty() && !tail.chars().all(|c| c.is_ascii_digit())).then(|| tail.to_string())
}

/// A placed reference's own volume: the primitive the scripts gave it (AddPrimitive), else
/// its record's (XPRM), as a box or sphere at its placement, turned and scaled with it.
/// Bounds are half extents, as the trigger test and collision read them (physics.md §4.1).
fn volume_of(rt: &nvf_play::script::Runtime, play: Option<&nvf_play::PlayData>, r: FormId) -> Option<(FormId, TriggerShape)> {
    let p = rt.game.world.placed.get(r)?;
    let kind = match rt.game.script_primitive(r) {
        Some((true, b)) => TriggerKind::Sphere { radius: b[0].abs() },
        Some((false, b)) => TriggerKind::Box { half_extents: b.map(f32::abs) },
        None => {
            let play = play?;
            let x = fnv_phys::primitive::primitive(play.lo, play.schema, r.0)?;
            match x.kind {
                fnv_phys::primitive::PrimitiveKind::Box | fnv_phys::primitive::PrimitiveKind::PortalBox => TriggerKind::Box { half_extents: x.bounds.map(f32::abs) },
                fnv_phys::primitive::PrimitiveKind::Sphere => TriggerKind::Sphere { radius: x.bounds[0].abs() },
                _ => return None,
            }
        }
    };
    let size = match kind {
        TriggerKind::Box { half_extents: h } => h,
        TriggerKind::Sphere { radius } => [radius; 3],
    };
    if !size.iter().all(|v| v.is_finite()) || size.iter().all(|&v| v == 0.0) {
        return None;
    }
    let scale = fnv_game::functions::scale_of(&rt.game, r) as f32;
    Some((p.cell?, TriggerShape { pos: p.pos, rot: fnv_world::transform::ref_rotation(p.rot), scale, kind }))
}

/// A zone round a placed reference: its volume when it has one and no radius was written,
/// else a sphere.
fn ref_zone(rt: &nvf_play::script::Runtime, play: Option<&nvf_play::PlayData>, r: FormId, radius: Option<f32>) -> Option<Shape> {
    if radius.is_none() {
        if let Some((cell, shape)) = volume_of(rt, play, r) {
            return Some(Shape::Volume { cell, shape });
        }
    }
    let p = rt.game.world.placed.get(r)?;
    Some(Shape::Sphere { cell: p.cell?, at: p.pos, radius: radius.unwrap_or(DEFAULT_RADIUS) })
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

/// The server's zones and who is in which (module notes). Its own resource (§26.60).
#[derive(Resource, Default)]
pub struct Zones {
    zones: Option<Vec<Zone>>,
    /// Each player's zone as last told (by session: a new player in a slot is told its
    /// own, stage 5).
    told: BTreeMap<nvf_net::sessions::SessionId, Option<String>>,
    /// Hits dropped: how many, when last logged.
    dropped: (u32, f32),
    /// The client: the server's notices heard (`replication` fills it), for the screen.
    pub(in crate::online) notices: Vec<String>,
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
                Shape::Volume { cell: zc, shape } => space(*zc) == space(cell) && (shape.contains(pos) || shape.contains([pos[0], pos[1], pos[2] + BODY_MIDDLE])),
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
pub fn safe_zones_client(online_state: Res<OnlineState>, mut zones: ResMut<Zones>, mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>) {
    if online_state.link.is_none() {
        if zones.zones.is_some() || !zones.notices.is_empty() {
            *zones = Zones::default();
        }
        return;
    }
    for n in std::mem::take(&mut zones.notices) {
        info!("zones: the server says: {n}");
        if let Some(c) = corner.as_deref_mut() {
            c.push(n.into());
        }
    }
}

/// The server, each frame (module notes).
pub fn safe_zones_server(online_state: Res<OnlineState>, mut zones: ResMut<Zones>, sessions: Res<crate::online::Sessions>, script: Option<Res<nvf_play::script::ScriptState>>, sim: Option<Res<nvf_play::sim::SimState>>, play: Option<Res<nvf_play::PlayWorld>>) {
    let Some(link) = online_state.link.as_ref() else {
        if zones.zones.is_some() {
            *zones = Zones::default();
        }
        return;
    };
    let (Some(rt), Some(sim)) = (script.as_deref().and_then(|s| s.rt.as_ref()), sim.as_deref()) else { return };
    let st = &mut *zones;
    if st.zones.is_none() {
        let lines = LINES.get().cloned().unwrap_or_default();
        let play = play.as_deref().map(|p| &p.0);
        let mut zones = Vec::new();
        for l in &lines {
            let (cell, form, radius, name) = parse(l);
            let shape = if cell {
                sim.refs.cell_by_edid(form).or_else(|| fnv_game::functions::console::form(&rt.game, form).ok()).map(Shape::Cell)
            } else {
                fnv_game::functions::console::form(&rt.game, form).ok().and_then(|r| ref_zone(rt, play, r, radius))
            };
            match shape {
                Some(shape) => {
                    let name = name.map(str::to_string).unwrap_or_else(|| form.to_string());
                    zones.push(Zone { shape, name });
                }
                None => warn!("zones: {l:?}: no such cell or placed reference: left out"),
            }
        }
        // A plugin's: every reference whose Editor ID, or its base's, starts with
        // `NVFSafeZone` ([`ESP_ZONE`]), by Editor ID, never by FormID.
        let prefix = ESP_ZONE.to_ascii_lowercase();
        let named = |e: Option<&String>| e.is_some_and(|e| e.to_ascii_lowercase().starts_with(&prefix));
        let bases: std::collections::BTreeSet<FormId> = rt.game.data.edids.iter().filter(|(e, _)| e.starts_with(&prefix)).map(|(_, id)| *id).collect();
        let mut plugin = 0;
        for (r, p) in &sim.world.placed.refs {
            if !(named(p.edid.as_ref()) || bases.contains(&p.base)) || p.cell.is_none() || p.initially_disabled() {
                continue;
            }
            let Some(shape) = ref_zone(rt, play, *r, None) else { continue };
            let name = p.edid.as_deref().filter(|_| named(p.edid.as_ref())).and_then(zone_name).or_else(|| p.cell.and_then(|c| sim.name(c)).map(str::to_string)).unwrap_or_else(|| "a safe zone".to_string());
            let what = match &shape {
                Shape::Volume { shape: TriggerShape { kind: TriggerKind::Box { half_extents: h }, scale, .. }, .. } => format!("a box {:.0}x{:.0}x{:.0}", 2.0 * h[0] * scale, 2.0 * h[1] * scale, 2.0 * h[2] * scale),
                Shape::Volume { shape: TriggerShape { kind: TriggerKind::Sphere { radius }, scale, .. }, .. } => format!("a sphere of radius {:.0}", radius * scale),
                _ => format!("no primitive: a sphere of radius {DEFAULT_RADIUS:.0}"),
            };
            info!("zones: safe zone {r} {} ({name:?}) of a plugin, in {:#010X}: {what}", p.edid.as_deref().unwrap_or("-"), p.cell.map_or(0, |c| c.0));
            zones.push(Zone { shape, name });
            plugin += 1;
        }
        info!("zones: {} safe zones ({plugin} of plugins by {ESP_ZONE}*, {} listed): {}", zones.len(), lines.len(), zones.iter().map(|z| z.name.clone()).collect::<Vec<_>>().join(", "));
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

    #[test]
    fn a_plugin_zone_is_named_by_its_editor_id_tail() {
        assert_eq!(zone_name("NVFSafeZone_Goodsprings"), Some("Goodsprings".into()));
        assert_eq!(zone_name("nvfsafezoneCamp_McCarran"), Some("Camp McCarran".into()));
        assert_eq!(zone_name("NVFSafeZone"), None);
        assert_eq!(zone_name("NVFSafeZone02"), None);
    }

    #[test]
    fn a_turned_box_holds_its_own_area_only() {
        // A box 2000 long and 200 wide, turned a quarter round z: long along y now.
        let rot = fnv_world::transform::ref_rotation([0.0, 0.0, std::f32::consts::FRAC_PI_2]);
        let b = TriggerShape { pos: [1000.0, 1000.0, 0.0], rot, scale: 1.0, kind: TriggerKind::Box { half_extents: [1000.0, 100.0, 200.0] } };
        assert!(b.contains([1000.0, 1900.0, 0.0]));
        assert!(!b.contains([1900.0, 1000.0, 0.0]));
    }
}
