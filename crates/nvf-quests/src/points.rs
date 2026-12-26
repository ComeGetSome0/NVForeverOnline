//! Points: places of the world that an admin marks by standing there (`/point <name>` in
//! the game's chat; docs/design/online-server.md §26.266), for a diagram's goals: where to
//! go, where enemies appear. A TOML file each in the package's `points/`, written by the
//! server alone; the editor picks from them.

use crate::folder::put;
use crate::model::{good_id, id_of};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const FOLDER: &str = "points";
pub const MOST: usize = 500;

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
    pub author: String,
    pub made: String,
}

// Its numbers are finite (`read` and `keep` see to it).
impl Eq for Point {}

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
        if [p.x, p.y, p.z, p.yaw].iter().all(|n| n.is_finite()) {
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
    if ![p.x, p.y, p.z, p.yaw].iter().all(|n| n.is_finite()) {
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
        assert!(remove(&dir, "../x").is_err() && remove(&dir, "other").is_err());
        assert_eq!(remove(&dir, "Пещера у реки").as_deref(), Ok("peschera_u_reki"));
        assert!(read(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
