//! A closed dungeon (docs/design/online-server.md §26.289): what a quest of that kind has
//! besides the rest: the places it is in, how hard it may be, and how it is entered. Its taker,
//! or its party, is moved into one of the places that is free, nobody else may come in, and it
//! is done as the last enemy falls. The server's Lua reads it as the quest's `[dungeon]`
//! (`tools/online/server/scripts/quests/lib/dungeon.luau`); the places are files of their own
//! ([`crate::sites`]).

use crate::model::Words;
use crate::terms::GROUP_MAX;
use serde::{Deserialize, Serialize};

/// The most places and difficulties of one, packs of a difficulty, and kinds in a pack [design].
pub const PLACES_MAX: usize = 32;
pub const TIERS_MAX: usize = 12;
pub const PACKS_MAX: usize = 16;
/// The most enemies of a run (`lib/farm.luau`).
pub const FOES_MAX: i64 = 50;
/// The seconds one may be cleared in.
pub const LIMIT: std::ops::RangeInclusive<i64> = 60..=86_400;

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// One difficulty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tier {
    /// The least level of who may pick it, or of whom it is for.
    pub level: i64,
    /// How many enemies, at least and at most.
    pub min: i64,
    pub max: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub caps: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub xp: i64,
    /// The loot preset its containers are filled from (`rows`); empty: they stay as the place
    /// has them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub loot: String,
    /// The enemies' Editor IDs: one pack a run, for kinds that are enemies fight each other.
    pub packs: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub name: Words,
}

impl Default for Tier {
    fn default() -> Tier {
        Tier { level: 1, min: 6, max: 8, caps: 0, xp: 0, loot: String::new(), packs: vec![Vec::new()], name: Words::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dungeon {
    /// The ids of its places; one that is free is taken.
    pub places: Vec<String>,
    /// It is listed at the notice board, whoever else gives it.
    #[serde(skip_serializing_if = "is_false")]
    pub board: bool,
    /// The taker picks the difficulty; else it is by the level.
    #[serde(skip_serializing_if = "is_false")]
    pub choose: bool,
    /// Seconds to clear it in, and seconds nobody of them may be inside before it is lost.
    pub limit: i64,
    pub offline: i64,
    /// So many of a party's quest go in at most.
    pub party: i64,
    pub tiers: Vec<Tier>,
}

impl Default for Dungeon {
    fn default() -> Dungeon {
        Dungeon { places: Vec::new(), board: false, choose: false, limit: 1800, offline: 300, party: 4, tiers: Vec::new() }
    }
}

impl Dungeon {
    /// One to begin with: a difficulty to fill in.
    pub fn new() -> Dungeon {
        Dungeon { tiers: vec![Tier { caps: 200, xp: 300, name: Words::new("Easy", "Лёгкая"), ..Default::default() }], ..Default::default() }
    }

    pub fn settle(&mut self) {
        // As the server and the taker's window have them.
        self.tiers.sort_by_key(|t| t.level);
        let mut seen = std::collections::BTreeSet::new();
        self.places.retain(|p| seen.insert(p.clone()));
    }

    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut Words> {
        self.tiers.iter_mut().map(|t| &mut t.name)
    }

    /// Whether the numbers and the names can be what they are of; `short`: of a name.
    pub fn fits(&self, short: &dyn Fn(&str) -> bool) -> bool {
        let number = |n: i64| (0..=1_000_000_000).contains(&n);
        self.places.len() <= PLACES_MAX
            && self.places.iter().all(|p| crate::model::good_id(p))
            && LIMIT.contains(&self.limit)
            && LIMIT.contains(&self.offline)
            && (1..=GROUP_MAX).contains(&self.party)
            && self.tiers.len() <= TIERS_MAX
            && self.tiers.iter().all(|t| {
                [t.level, t.caps, t.xp].into_iter().all(number)
                    && [t.min, t.max].into_iter().all(|n| (0..=FOES_MAX).contains(&n))
                    && short(&t.loot)
                    && t.packs.len() <= PACKS_MAX
                    && t.packs.iter().all(|p| p.len() <= 64 && p.iter().all(|f| short(f)))
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::check::check;
    use crate::folder::{Clash, Folder, Thing};
    use crate::merge::{merge, take};
    use crate::model::{Book, Bundle, Kind, Lang, Quest, Words};
    use crate::points::Point;
    use crate::rows::{Row, Sort};
    use crate::sites::Site;

    /// The files the server's Lua is tested with (engine/nvf-lua/src/tests.rs).
    fn book() -> Book {
        let mut b = Book::default();
        let k = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::new("Sunny", "Санни"));
        assert_eq!(b.rename_npc(&k, "sunny"), "sunny");
        let q: Quest = toml::from_str(include_str!("../../../engine/nvf-lua/src/dungeon-quest.toml")).unwrap();
        let s: Site = toml::from_str(include_str!("../../../engine/nvf-lua/src/dungeon-place.toml")).unwrap();
        for (id, cell) in [("cellar_in", "FakeCellar"), ("cellar_1", "FakeCellar"), ("cellar_yard", "WastelandNV")] {
            b.points.insert(id.into(), Point { id: id.into(), name: id.into(), cell: cell.into(), ..Default::default() });
        }
        b.sites.insert(s.id.clone(), s);
        b.quests.insert(q.id.clone(), q);
        for p in ["ware-ammo-1", "ware-ammo-2"] {
            b.rows.insert((Sort::Loot, p.into()), Row::with(&[("items", &["Caps001"])]));
        }
        b
    }

    fn wrong(b: &Book) -> Vec<String> {
        check(b, &Folder::default(), Lang::En, None).into_iter().filter(|p| p.error).map(|p| p.text.en).collect()
    }

    #[test]
    fn a_dungeon_is_a_quest_s_file_like_the_others() {
        let mut b = book();
        assert_eq!(wrong(&b), Vec::<String>::new());
        let q = b.quests.get_mut("cellar_job").unwrap();
        let was = q.clone();
        q.settle();
        assert_eq!(*q, was, "it is in order as it is");
        assert_eq!(toml::from_str::<Quest>(&toml::to_string(q).unwrap()).unwrap(), was);
        assert_eq!(q.topics().iter().map(|t| t.edid).collect::<Vec<_>>(), ["MPE_cellar_job_Offer", "MPE_cellar_job_Done"]);
        // Nobody's to give: no topic; that is the notice board's alone, or nobody's.
        q.giver.clear();
        q.settle();
        assert!(q.topics().is_empty());
        assert_eq!(wrong(&b), ["Nobody gives the dungeon: choose an NPC, or list it at the notice board"]);
        b.quests.get_mut("cellar_job").unwrap().dungeon.as_mut().unwrap().board = true;
        assert_eq!(wrong(&b), Vec::<String>::new());
        // Of another kind it has none of this.
        let mut q = was.clone();
        q.kind = Kind::Talk;
        q.settle();
        assert_eq!(q.dungeon, None);
    }

    #[test]
    fn a_dungeon_s_faults_are_told() {
        let mut b = book();
        b.points.remove("cellar_1");
        b.points.get_mut("cellar_yard").unwrap().cell = "fakecellar".into();
        let d = b.quests.get_mut("cellar_job").unwrap().dungeon.as_mut().unwrap();
        (d.party, d.limit) = (1, 1);
        d.places.push("attic".into());
        d.tiers[0].packs.push(Vec::new());
        (d.tiers[0].max, d.tiers[1].loot) = (2, "none".into());
        b.quests.get_mut("cellar_job").unwrap().terms.group_min = 2;
        let e = wrong(&b);
        for part in ["no place attic", "a minute to a day", "only 1 go in", "with nobody in it", "no fewer at most", "no loot preset none", "no point cellar_1", "inside the place"] {
            assert!(e.iter().any(|t| t.contains(part)), "{part}: {e:?}");
        }
        // A draft's faults, and those of a place no dungeon is on in, stop nothing.
        b.quests.get_mut("cellar_job").unwrap().off = true;
        assert_eq!(wrong(&b), Vec::<String>::new());
    }

    #[test]
    fn a_place_goes_with_its_dungeon() {
        let base = book();
        // Taken out here while a dungeon is in it there: it stays; changed by both: asked.
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.sites.clear();
        let (out, clashes) = merge(&base, &mine, &theirs);
        assert!(clashes.is_empty() && out.sites.contains_key("cellar"));
        let mut mine = base.clone();
        mine.sites.get_mut("cellar").unwrap().rest = 1;
        let s = theirs.sites.get_mut("cellar").unwrap();
        (s.rest, s.author) = (2, "Bob".into());
        let (mut out, clashes) = merge(&base, &mine, &theirs);
        assert_eq!(clashes, [Clash { thing: Thing::Site("cellar".into()), theirs: Some("Bob".into()) }]);
        take(&mut out, &mine, &Thing::Site("cellar".into()));
        assert_eq!(out.sites["cellar"].rest, 1);
        // Called otherwise, all who go by it do too.
        assert_eq!(out.rename_site("cellar", "Старый подвал"), "staryy_podval");
        assert_eq!(out.quests["cellar_job"].dungeon.as_ref().unwrap().places, ["staryy_podval"]);
        assert_eq!(out.rename_point("cellar_1", "hole"), "hole");
        assert_eq!(out.sites["staryy_podval"].spawns, ["hole", "ref:FakeCellarSpawn02"]);
        assert_eq!(out.by_point("hole").count(), 1);
        out.rename_row(&(Sort::Loot, "ware-ammo-2".into()), "ammo-hard");
        assert_eq!(out.quests["cellar_job"].dungeon.as_ref().unwrap().tiers[1].loot, "ammo-hard");
        // Sent in a file: the place and its points come too.
        let sent = Bundle::read(&toml::to_string(&Bundle::of(&out, ["cellar_job"])).unwrap()).unwrap();
        let mut third = Book::default();
        sent.put(&mut third, "cellar_job");
        assert!(third.sites == out.sites && ["cellar_in", "hole", "cellar_yard"].iter().all(|p| third.points.contains_key(*p)));
    }
}
