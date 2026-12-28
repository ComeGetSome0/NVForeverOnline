//! Containers an author puts into the world (docs/design/online-server.md §26.295): each a
//! container of the game's or of a plugin's, at a point, filled by a loot preset of the
//! server's ([`crate::rows::Sort::Loot`]) and filled anew some time after it was opened. A
//! TOML file each in the package's `chests/`; the server's `lib/chests.luau` puts them there.

use crate::model::{good_id, Record};
use serde::{Deserialize, Serialize};

pub const FOLDER: &str = "chests";
/// The most of a server [design].
pub const MOST: usize = 500;
/// Minutes until one is filled again: a month at most.
pub const REFILL_MAX: i64 = 43_200;
/// What a new one has [design].
pub const REFILL: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chest {
    pub id: String,
    /// What its author calls it; players see the name of the record.
    pub name: String,
    /// The container of the data it is one of.
    pub like: Record,
    /// Where it stands: a point's id.
    pub point: String,
    /// The loot preset's name; empty: what the game puts in such a one, once.
    pub loot: String,
    /// Real minutes from something being taken out until it is filled again; 0: never.
    pub refill: i64,
    pub author: String,
    pub made: String,
}

impl Default for Chest {
    fn default() -> Chest {
        Chest { id: String::new(), name: String::new(), like: Record::default(), point: String::new(), loot: String::new(), refill: REFILL, author: String::new(), made: String::new() }
    }
}

impl Chest {
    /// The same, whoever wrote it and when.
    pub fn same_as(&self, o: &Chest) -> bool {
        Chest { author: o.author.clone(), made: o.made.clone(), ..self.clone() } == *o
    }

    /// Whether its names and numbers can be what they are of; `short`: of a name, `plugin`:
    /// of a plugin.
    pub fn fits(&self, short: &dyn Fn(&str) -> bool, plugin: &dyn Fn(&str) -> bool) -> bool {
        short(&self.name)
            && short(&self.like.edid)
            && plugin(&self.like.plugin)
            && self.like.form <= 0xFF_FFFF
            && (self.point.is_empty() || good_id(&self.point))
            && short(&self.loot)
            && (0..=REFILL_MAX).contains(&self.refill)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_container_can_be() {
        let c = Chest { like: Record { edid: "FakeCrate".into(), plugin: "Fake.esm".into(), form: 9 }, point: "yard".into(), loot: "Supplies 2".into(), ..Default::default() };
        let ok = |c: &Chest| c.fits(&|s| s.len() < 80, &|p| p.ends_with(".esm"));
        assert!(ok(&c) && ok(&Chest { point: String::new(), refill: 0, ..c.clone() }));
        for bad in [Chest { point: "a b".into(), ..c.clone() }, Chest { refill: -1, ..c.clone() }, Chest { refill: REFILL_MAX + 1, ..c.clone() }, Chest { like: Record::default(), ..c.clone() }] {
            assert!(!ok(&bad), "{bad:?}");
        }
        assert!(c.same_as(&Chest { author: "Anna".into(), made: "now".into(), ..c.clone() }) && !c.same_as(&Chest { refill: 5, ..c.clone() }));
        // A file that says no minutes has the usual ones.
        assert_eq!(toml::from_str::<Chest>("name = 'x'").unwrap().refill, REFILL);
    }
}
