//! The places closed dungeons are in (docs/design/online-server.md §26.289): an interior, or a
//! world of its own, that the server keeps for one party at a time. A TOML file each in the
//! package's `places/`; which dungeons use one is theirs to say ([`crate::dungeon`]).
//!
//! Its **spots** are points put into the world (`points`, by their ids), or markers a plugin of
//! the server's already has there (`ref:` and the marker's Editor ID).

use crate::model::good_id;
use serde::{Deserialize, Serialize};

pub const FOLDER: &str = "places";
/// The most places of a server, and of spots for enemies in one [design].
pub const MOST: usize = 100;
pub const SPAWNS_MAX: usize = 64;
pub const DOORS_MAX: usize = 16;

/// The world everybody is in: it cannot be closed for a party.
pub const MOJAVE: &str = "WastelandNV";

/// A spot that is a plugin's marker begins so.
pub const REF: &str = "ref:";

/// What a spot of a place is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot<'a> {
    /// A point of the book's.
    Point(&'a str),
    /// A marker, by its Editor ID.
    Marker(&'a str),
}

/// None: no spot is named.
pub fn spot(text: &str) -> Option<Spot<'_>> {
    match text.strip_prefix(REF) {
        _ if text.is_empty() => None,
        Some(r) => Some(Spot::Marker(r)),
        None => Some(Spot::Point(text)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Site {
    pub id: String,
    /// What its author calls it.
    pub name: String,
    /// The interior's Editor ID, or the worldspace's.
    pub cell: String,
    /// Where those who take it come in.
    pub enter: String,
    /// Where they come out, outside; empty: where each stood when it took the dungeon.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub exit: String,
    /// Inside, what one comes up to to leave; empty with no `doors`: the entrance.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub leave: String,
    /// The enemies appear at these, one after another.
    pub spawns: Vec<String>,
    /// Terminals of a plugin's that are its doors out, by Editor ID.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub doors: Vec<String>,
    /// The beginning of its containers' Editor IDs; empty: every container there.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub loot: String,
    /// Seconds it rests after a run.
    pub rest: i64,
    pub author: String,
    pub made: String,
}

impl Default for Site {
    fn default() -> Site {
        Site { id: String::new(), name: String::new(), cell: String::new(), enter: String::new(), exit: String::new(), leave: String::new(), spawns: Vec::new(), doors: Vec::new(), loot: String::new(), rest: 300, author: String::new(), made: String::new() }
    }
}

impl Site {
    fn spots(&self) -> impl Iterator<Item = &String> {
        [&self.enter, &self.exit, &self.leave].into_iter().chain(&self.spawns)
    }

    /// The points it goes by.
    pub fn points(&self) -> impl Iterator<Item = &str> {
        self.spots().filter_map(|s| match spot(s) {
            Some(Spot::Point(p)) => Some(p),
            _ => None,
        })
    }

    /// All its spots, those that are no points too.
    pub fn spots_mut(&mut self) -> impl Iterator<Item = &mut String> {
        [&mut self.enter, &mut self.exit, &mut self.leave].into_iter().chain(&mut self.spawns)
    }

    /// Go by the point `id` no more.
    pub fn forget(&mut self, id: &str) {
        for s in [&mut self.enter, &mut self.exit, &mut self.leave] {
            if s == id {
                s.clear();
            }
        }
        self.spawns.retain(|s| s != id);
    }

    /// The same, whoever wrote it and when.
    pub fn same_as(&self, o: &Site) -> bool {
        Site { author: o.author.clone(), made: o.made.clone(), ..self.clone() } == *o
    }

    /// Whether its names and numbers can be what they are of; `short`: of a name, `edid`: of
    /// an Editor ID.
    pub fn fits(&self, short: &dyn Fn(&str) -> bool, edid: &dyn Fn(&str) -> bool) -> bool {
        let good = |s: &String| match spot(s) {
            None => true,
            Some(Spot::Point(p)) => good_id(p),
            Some(Spot::Marker(r)) => !r.is_empty() && edid(r),
        };
        short(&self.name)
            && short(&self.cell)
            && !self.cell.is_empty()
            && self.spots().all(good)
            && self.spawns.len() <= SPAWNS_MAX
            && self.doors.len() <= DOORS_MAX
            && self.doors.iter().all(|d| !d.is_empty() && edid(d))
            && edid(&self.loot)
            && (0..=86_400).contains(&self.rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_s_spots() {
        assert_eq!((spot(""), spot("yard"), spot("ref:MPWare01Enter")), (None, Some(Spot::Point("yard")), Some(Spot::Marker("MPWare01Enter"))));
        let mut s = Site { cell: "Cellar".into(), enter: "in".into(), leave: "in".into(), spawns: vec!["a".into(), "ref:B".into(), "a".into()], ..Default::default() };
        assert_eq!(s.points().collect::<Vec<_>>(), ["in", "in", "a", "a"]);
        let ok = |s: &Site| s.fits(&|_| true, &|e| e.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(ok(&s));
        s.forget("a");
        assert_eq!(s.spawns, ["ref:B"]);
        s.forget("in");
        assert!(s.enter.is_empty() && s.leave.is_empty());
        s.enter = "ref:".into();
        assert!(!ok(&s));
    }
}
