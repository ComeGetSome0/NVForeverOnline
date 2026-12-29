//! Points: places of the world, for a diagram's goals (where to go, where enemies appear)
//! and for the editor's own NPCs. A TOML file each in the package's `points/`. An author
//! puts them in the editor's view of the world (docs/design/online-server.md §26.270), and
//! they go to the server with the quests; an admin marks one by standing there (`/point
//! <name>` in the game's chat, §26.266), which the server writes itself.

use crate::folder::put;
use crate::model::{good_id, id_of};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const FOLDER: &str = "points";
/// The places of closed dungeons have a dozen each (`sites`).
pub const MOST: usize = 2000;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Point {
    pub id: String,
    /// As its admin typed it.
    pub name: String,
    /// An interior cell's Editor ID, or the worldspace's outdoors.
    pub cell: String,
    /// The place's name as players see it.
    pub place: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Degrees.
    pub yaw: f32,
    /// How far what is put there leans: degrees about the world's x and y, as the game counts
    /// a reference's own (`yaw` is its third). For things only: whoever stands there stands
    /// upright.
    #[serde(skip_serializing_if = "none")]
    pub lean_x: f32,
    #[serde(skip_serializing_if = "none")]
    pub lean_y: f32,
    pub author: String,
    pub made: String,
}

fn none(v: &f32) -> bool {
    *v == 0.0
}

// Its numbers are finite (`fits` sees to it).
impl Eq for Point {}

/// No cell of the game is as far from the middle of its world [design].
const FAR: f32 = 10_000_000.0;

impl Point {
    /// Whether it can be a place at all.
    pub fn fits(&self) -> bool {
        [self.x, self.y, self.z, self.yaw, self.lean_x, self.lean_y].iter().all(|n| n.is_finite() && n.abs() <= FAR)
    }

    /// The same place under the same name, whoever put it there and when.
    pub fn same_as(&self, o: &Point) -> bool {
        Point { author: o.author.clone(), made: o.made.clone(), ..self.clone() } == *o
    }
}

/// The points of the package in `dir`.
pub fn read(dir: &Path) -> BTreeMap<String, Point> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir.join(FOLDER)).into_iter().flatten().flatten() {
        let path = e.path();
        let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        if !path.extension().is_some_and(|x| x == "toml") || !good_id(&id) {
            continue;
        }
        let Some(p) = std::fs::read_to_string(&path).ok().and_then(|t| toml::from_str::<Point>(&t).ok()) else { continue };
        if p.fits() {
            out.insert(id.clone(), Point { id, ..p });
        }
    }
    out
}

/// Keep `p` under its name; the point of that name moves there. Its id, and whether it is new.
pub fn keep(dir: &Path, mut p: Point) -> Result<(String, bool), String> {
    p.id = id_of(&p.name);
    if !good_id(&p.id) {
        return Err(format!("{:?} has no letters or digits for a name", p.name));
    }
    if !p.fits() {
        return Err("there is no such place".into());
    }
    let there = read(dir);
    let new = !there.contains_key(&p.id);
    if new && there.len() >= MOST {
        return Err(format!("{MOST} points at most"));
    }
    let text = toml::to_string(&p).map_err(|e| e.to_string())?;
    put(&dir.join(FOLDER).join(format!("{}.toml", p.id)), text.as_bytes())?;
    Ok((p.id, new))
}

/// Take the point `name` away.
pub fn remove(dir: &Path, name: &str) -> Result<String, String> {
    let id = id_of(name);
    if !good_id(&id) || !read(dir).contains_key(&id) {
        return Err(format!("no point {name:?} (points lists them)"));
    }
    std::fs::remove_file(dir.join(FOLDER).join(format!("{id}.toml"))).map_err(|e| e.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_is_kept_moved_and_taken_away() {
        let dir = std::env::temp_dir().join(format!("nvf-quests-points-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = |name: &str, x: f32| Point { name: name.into(), cell: "WastelandNV".into(), x, ..Default::default() };
        assert_eq!(keep(&dir, p("Пещера у реки", 1.5)), Ok(("peschera_u_reki".into(), true)));
        assert_eq!(keep(&dir, p("пещера у реки", 2.0)), Ok(("peschera_u_reki".into(), false)));
        assert!(keep(&dir, p("???", 0.0)).is_err() && keep(&dir, p("con", 0.0)).is_err() && keep(&dir, p("a", f32::NAN)).is_err());
        let all = read(&dir);
        assert_eq!((all.len(), all["peschera_u_reki"].x), (1, 2.0));
        // One that leans says so; the file of one that does not is as it was before.
        assert!(!toml::to_string(&all["peschera_u_reki"]).unwrap().contains("lean"));
        keep(&dir, Point { lean_x: -12.5, ..p("пещера у реки", 2.0) }).unwrap();
        assert_eq!((read(&dir)["peschera_u_reki"].lean_x, read(&dir)["peschera_u_reki"].lean_y), (-12.5, 0.0));
        assert!(remove(&dir, "../x").is_err() && remove(&dir, "other").is_err());
        assert_eq!(remove(&dir, "Пещера у реки").as_deref(), Ok("peschera_u_reki"));
        assert!(read(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
