//! An online server's safe zones (private fork, docs/design/online-server.md §9.5, phase
//! P6): where no player can hurt another. NPCs still fight players there.
//!
//! - **Placed in a plugin** (§26.155): every placed reference whose own Editor ID, or its
//!   base's, starts with `NVFSafeZone` ([`ESP_ZONE`], any case) is a zone of its own
//!   primitive's volume: a trigger box (or sphere) drawn in the editor, turned and scaled
//!   with the reference, so a zone takes any area, a square, a street, a long strip.
//!   `NVFSafeZone_Goodsprings` is shown as "Goodsprings" (`_` a space). A reference with
//!   no primitive stands for a sphere of `DEFAULT_RADIUS`; one initially disabled is
//!   left out.
//! - **Named** in `--safe-zones <file>` (TOML, `zones = [...]`, `crate::server_lists`; or
//!   the older text file, one a line, `#` for comments), each:
//!   `cell:<EditorID> [name]`, a whole cell (an interior, or an exterior cell), or
//!   `<reference> [radius] [name]`: a placed reference (an XMarker, a trigger, anything
//!   placed), by Editor ID or hex FormID; with a radius, a sphere of `radius` units round
//!   it; without one, its primitive's volume (a trigger box) when it has one, else a
//!   sphere of `DEFAULT_RADIUS` (`server::zones`). `point:<id>` is a point of the quest
//!   editor's (§26.278) in the reference's place.
//!   The name is shown; without one, the cell's or the reference's.
//! - **A player's hit on another** is dropped when either stands in a zone
//!   ([`Zones::zone_of_hit`], logged once a second).
//! - **A player entering or leaving** one is told on its screen (a notice,
//!   `nvf_net::repl::pack_notice`), as the server sees its actor move.
//!
//! A player is in a volume when its feet or its middle ([`BODY_MIDDLE`] over them) are:
//! the feet of one standing on a floor can lie a little under a box drawn on it.
//! Log: `zones: ...`.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_play::script_events::TriggerShape;
use std::collections::BTreeMap;

/// The Editor ID prefix of a plugin's safe zone references (module notes).
pub const ESP_ZONE: &str = "NVFSafeZone";

/// How far over its feet a player's middle is tested against a volume (units; a
/// character is about 128 tall) [engineering choice].
const BODY_MIDDLE: f32 = 64.0;

pub(crate) static LINES: crate::online::server::rules::Live<String> = crate::online::server::rules::Live::new();

/// Read `--safe-zones` (main, at start, and `server::rules`).
pub fn set_file(path: Option<&std::path::Path>) -> Result<(), String> {
    let lines = match path {
        Some(p) => crate::server_lists::read(p, crate::server_lists::List::Zones)?,
        None => Vec::new(),
    };
    LINES.put(lines);
    Ok(())
}

/// One zone.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape {
    Cell(FormId),
    Sphere { cell: FormId, at: [f32; 3], radius: f32 },
    /// A placed primitive's volume (a trigger box or sphere) at its reference's pose.
    Volume { cell: FormId, shape: TriggerShape },
}

impl Shape {
    /// Whether one standing at `pos` in `cell` is in it (module notes: its feet or its middle).
    pub(crate) fn holds(&self, placed: &fnv_sim::RefTable, cell: FormId, pos: [f32; 3]) -> bool {
        let space = |c: FormId| placed.world_of(c).unwrap_or(c);
        match self {
            Shape::Cell(c) => *c == cell,
            Shape::Sphere { cell: zc, at, radius } => space(*zc) == space(cell) && (0..3).map(|i| (at[i] - pos[i]).powi(2)).sum::<f32>().sqrt() <= *radius,
            Shape::Volume { cell: zc, shape } => space(*zc) == space(cell) && (shape.contains(pos) || shape.contains([pos[0], pos[1], pos[2] + BODY_MIDDLE])),
        }
    }
}

/// Where reference `r` stands in the world: its cell and its feet.
pub(crate) fn stands_at(world: &fnv_sim::World<'_>, r: FormId) -> Option<(FormId, [f32; 3])> {
    world.peek(r).and_then(|s| Some((s.cell?, s.pos))).or_else(|| world.placed.get(r).and_then(|p| Some((p.cell?, p.pos))))
}

#[derive(Clone, Debug)]
pub(crate) struct Zone {
    pub(crate) shape: Shape,
    pub(crate) name: String,
}

/// The server's zones and who is in which (module notes). Its own resource (§26.60).
#[derive(Resource, Default)]
pub struct Zones {
    pub(crate) zones: Option<Vec<Zone>>,
    /// Which reading of the file `zones` is of.
    pub(crate) turn: u32,
    /// Each player's zone as last told (by session: a new player in a slot is told its
    /// own, stage 5).
    pub(crate) told: BTreeMap<nvf_net::sessions::SessionId, Option<String>>,
    /// Hits dropped: how many, when last logged.
    dropped: (u32, f32),
    /// The client: the server's notices heard (`replication` fills it), for the screen.
    pub(in crate::online) notices: Vec<String>,
}

impl Zones {
    /// The zone a reference stands in, if any.
    pub(crate) fn zone_at(&self, world: &fnv_sim::World<'_>, r: FormId) -> Option<&str> {
        let zones = self.zones.as_ref()?;
        let (cell, pos) = stands_at(world, r)?;
        zones.iter().find(|z| z.shape.holds(world.placed, cell, pos)).map(|z| z.name.as_str())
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
