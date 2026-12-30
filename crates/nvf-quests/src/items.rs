//! Items of the authors' own (docs/design/online-server.md §26.310): a letter, a part, a
//! token that a quest asks for or gives. Each is a TOML file in the package's `items/` and a
//! MISC record of `OnlineQuests.esp` (`plugin`), so it is in the game after the server's next
//! start, as an NPC of the authors' own is.
//!
//! Its look is that of an item there is: the paths of that one's model and icon, which the
//! editor reads from the data and the file keeps, for the server that writes the plugin reads
//! no game data here.
//!
//! **What a quest item is.** The record's flag "Quest Item" [documented:
//! docs/spec-notes/esm.md, record flags]: the player cannot drop it, sell it, trade it or put
//! it in the bank, and keeps it at death. Only a quest takes it.

use crate::model::{good_id, Lang, Record, Words};
use serde::{Deserialize, Serialize};

pub const FOLDER: &str = "items";
/// The most of a server, the dearest and the heaviest [design].
pub const MOST: usize = 500;
pub const VALUE_MAX: i64 = 100_000;
pub const WEIGHT_MAX: f32 = 1000.0;
/// How the Editor IDs of all of them begin: no record of the game's or of an NPC here does.
pub const PREFIX: &str = "MPEItem_";
/// The longest path of a model or an icon.
const PATH_MAX: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    /// Its file's name; its Editor ID is made of it ([`Item::edid`]).
    pub id: String,
    /// What players read.
    pub name: Words,
    /// The item of the data it looks like, and that one's model and icon: paths in the
    /// game's `meshes` and `textures`.
    pub like: Record,
    pub mesh: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    pub value: i64,
    pub weight: f32,
    /// A quest item (module notes). Without it, a thing like any other.
    pub quest: bool,
    /// Its record's number in the plugin.
    pub form: u32,
    pub author: String,
    pub made: String,
}

// A weight that is no number is none of an item's ([`Item::fits`]).
impl Eq for Item {}

impl Default for Item {
    fn default() -> Item {
        Item { id: String::new(), name: Words::default(), like: Record::default(), mesh: String::new(), icon: String::new(), value: 0, weight: 0.0, quest: true, form: 0, author: String::new(), made: String::new() }
    }
}

/// The id of the item of the authors' own whose Editor ID is `edid`; `None`: another's.
pub fn own(edid: &str) -> Option<&str> {
    edid.get(..PREFIX.len()).filter(|p| p.eq_ignore_ascii_case(PREFIX)).map(|_| &edid[PREFIX.len()..])
}

/// A path below the game's `meshes` or `textures` that ends as `ext`: nothing outside them.
fn path(p: &str, ext: &str) -> bool {
    p.len() <= PATH_MAX && p.len() > ext.len() && p.to_ascii_lowercase().ends_with(ext) && !p.starts_with(['/', '\\']) && !p.contains([':', '*', '?', '"', '<', '>', '|']) && !p.chars().any(char::is_control) && p.split(['/', '\\']).all(|s| !s.is_empty() && s != ".." && s != ".")
}

impl Item {
    /// The Editor ID of the item `id`, by which the quests and the server know it.
    pub fn edid_of(id: &str) -> String {
        format!("{PREFIX}{id}")
    }

    pub fn edid(&self) -> String {
        Item::edid_of(&self.id)
    }

    /// The same, whoever wrote it and when, and whatever its number.
    pub fn same_as(&self, o: &Item) -> bool {
        Item { author: o.author.clone(), made: o.made.clone(), form: o.form, ..self.clone() } == *o
    }

    pub fn trim(&mut self) {
        self.name.trim();
    }

    /// Its name, for whoever writes quests: never nothing.
    pub fn called(&self, l: Lang) -> &str {
        if self.name.is_empty() { &self.id } else { self.name.shown(l) }
    }

    /// Whether its names and numbers can be what they are of; `short`: of a name, `plugin`:
    /// of a plugin.
    pub fn fits(&self, short: &dyn Fn(&str) -> bool, plugin: &dyn Fn(&str) -> bool) -> bool {
        good_id(&self.id)
            && short(&self.name.en)
            && short(&self.name.ru)
            && short(&self.like.edid)
            && plugin(&self.like.plugin)
            && self.like.form <= 0xFF_FFFF
            && path(&self.mesh, ".nif")
            && (self.icon.is_empty() || path(&self.icon, ".dds"))
            && (0..=VALUE_MAX).contains(&self.value)
            && (0.0..=WEIGHT_MAX).contains(&self.weight)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_item_can_be() {
        let i = Item {
            id: "letter".into(),
            name: Words::new("Letter", "Письмо"),
            like: Record { edid: "FakeNote".into(), plugin: "Fake.esm".into(), form: 9 },
            mesh: "Clutter\\Fake\\Letter.NIF".into(),
            icon: "Interface/Icons/letter.dds".into(),
            ..Default::default()
        };
        let ok = |i: &Item| i.fits(&|s| s.len() < 80, &|p| p.ends_with(".esm"));
        assert!(i.quest && ok(&i) && ok(&Item { icon: String::new(), value: 5, weight: 0.5, ..i.clone() }));
        let mesh = |m: &str| Item { mesh: m.into(), ..i.clone() };
        for bad in ["", ".nif", "a.txt", "..\\a.nif", "a\\..\\b.nif", "C:\\a.nif", "\\a.nif", "a\\\\b.nif", "a\nb.nif"].map(mesh) {
            assert!(!ok(&bad), "{:?}", bad.mesh);
        }
        for bad in [Item { icon: "a.nif".into(), ..i.clone() }, Item { value: -1, ..i.clone() }, Item { weight: f32::NAN, ..i.clone() }, Item { weight: 1e9, ..i.clone() }, Item { id: "A b".into(), ..i.clone() }, Item { like: Record::default(), ..i.clone() }] {
            assert!(!ok(&bad), "{bad:?}");
        }
        assert!(i.same_as(&Item { author: "Anna".into(), made: "now".into(), form: 8, ..i.clone() }) && !i.same_as(&Item { quest: false, ..i.clone() }));
        assert_eq!((i.edid().as_str(), own("mpeitem_letter"), own("MPE_own_ivan"), own("Письмо")), ("MPEItem_letter", Some("letter"), None, None));
        // A file that says nothing of it is of a quest item.
        assert!(toml::from_str::<Item>("id = 'x'").unwrap().quest);
        assert_eq!(toml::from_str::<Item>(&toml::to_string(&i).unwrap()).unwrap(), i);
    }
}
