//! What the editor lets the author pick from: the NPCs, creatures and items of the game's
//! Data folder and of the server's mods folder, read once at the start (names, numbers and
//! which people stand in the world; nothing is kept).

use crate::items::{self, Item};
use crate::model::{Carried, Lang};
use fnv_esm::plugin::Plugin;
use fnv_esm::raw::{visit_records, Record};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// What a record is to a quest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Npc,
    Creature,
    Item,
    /// A list the game rolls items from, for loot.
    List,
    Container,
    /// What else a player's hand uses: activators, terminals, doors, furniture.
    Thing,
    Perk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub what: What,
    /// The record's kind in the data (`ARMO`, `WEAP`...).
    pub sig: [u8; 4],
    pub edid: String,
    pub name: String,
    /// The plugin it is of and its number there.
    pub plugin: String,
    pub form: u32,
    /// Placed somewhere in the world (people and creatures).
    pub placed: bool,
}

#[derive(Debug, Default)]
pub struct Game {
    /// The plugins read, in the order the server loads them.
    pub order: Vec<String>,
    pub entries: Vec<Entry>,
    /// The perks (Editor IDs in small letters) that work through a stage of a game's quest
    /// ([`runs_a_stage`]): the server's grant does not bring all of what that does.
    pub stage_perks: BTreeSet<String>,
    /// How the items look, by plugin (in small letters) and number there: the paths of the
    /// model on the ground and of the icon, as the records have them.
    pub looks: HashMap<(String, u32), (String, String)>,
    /// What could not be read.
    pub problems: Vec<String>,
}

/// The game's own masters, in their order [observed: the shipped game's Data folder].
const MASTERS: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

/// The plugins to read, as the server loads them, but for the editor's own: those `named` in
/// server.toml, each from `mods` or else from `data`; with none named, the game's masters in
/// `data`, then those lying in the server's `mods` (`.esm` first, then by name).
pub fn plugins(data: &Path, mods: Option<&Path>, named: Option<&[String]>) -> Vec<PathBuf> {
    if let Some(named) = named {
        let own = named.iter().filter(|n| !n.eq_ignore_ascii_case(crate::plugin::NAME));
        return own.filter_map(|n| mods.into_iter().chain([data]).map(|d| d.join(n)).find(|p| p.is_file())).collect();
    }
    let mut out: Vec<PathBuf> = MASTERS.iter().map(|m| data.join(m)).filter(|p| p.is_file()).collect();
    let mut own: Vec<PathBuf> = mods.and_then(|m| std::fs::read_dir(m).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    let ext = |p: &Path| p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let name = |p: &Path| p.file_name().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    own.retain(|p| matches!(ext(p).as_str(), "esm" | "esp") && name(p) != crate::plugin::NAME.to_lowercase());
    own.sort_by_key(|p| (ext(p) != "esm", name(p)));
    out.extend(own);
    out
}

/// Whether a PERK record has a Quest + Stage effect: a PRKE whose type is 0 [documented:
/// docs/spec-notes/aid-items.md, "PRKE holds the effect type"].
fn runs_a_stage(r: &Record) -> bool {
    let mut found = false;
    let _ = r.visit_subrecords(|sig, data| found |= sig == b"PRKE" && data.first() == Some(&0));
    found
}

/// The model an item has on the ground, and its icon: that of a man's armour, and a weapon's
/// own for the world where it has one (as `fnv_world::placed::world_model_sub` has it).
fn look(r: &Record) -> (String, String) {
    let (mut model, mut world, mut icon) = (String::new(), String::new(), String::new());
    let of_world: &[u8; 4] = if &r.header.sig == b"ARMO" { b"MOD2" } else { b"MOD4" };
    let special = matches!(&r.header.sig, b"ARMO" | b"WEAP");
    let _ = r.visit_subrecords(|sig, data| {
        let to = match sig {
            b"MODL" => &mut model,
            b"ICON" => &mut icon,
            s if special && s == of_world => &mut world,
            _ => return,
        };
        if to.is_empty() {
            *to = fnv_util::text::decode_z(data);
        }
    });
    (if world.is_empty() { model } else { world }, icon)
}

/// Read `paths`. A record a later plugin changes is known by what the last one says.
pub fn read(paths: &[PathBuf]) -> Game {
    let mut game = Game::default();
    let mut all = Vec::new();
    for p in paths {
        match Plugin::open(p) {
            Ok(p) => all.push(p),
            Err(e) => game.problems.push(format!("{}: {e}", p.display())),
        }
    }
    // The names in the game's own language: its text says which it is.
    if let Some(page) = fnv_esm::text_guess::guess(&all).code_page {
        fnv_util::text::set_code_page(page);
    }
    let mut by_form: HashMap<(String, u32), usize> = HashMap::new();
    let mut placed: BTreeSet<(String, u32)> = BTreeSet::new();
    for p in &all {
        game.order.push(p.name.clone());
        let owner = |form: u32| {
            let master = p.header.masters.get((form >> 24) as usize).map(|m| m.name.as_str()).unwrap_or(&p.name);
            (master.to_lowercase(), form & 0xFF_FFFF)
        };
        visit_records(&p.nodes[1..], &mut |r, _| {
            let what = match &r.header.sig {
                b"NPC_" => What::Npc,
                b"CREA" => What::Creature,
                b"MISC" | b"ALCH" | b"AMMO" | b"WEAP" | b"ARMO" | b"BOOK" | b"KEYM" | b"IMOD" | b"NOTE" | b"CHIP" | b"CMNY" | b"CCRD" => What::Item,
                b"LVLI" => What::List,
                b"CONT" => What::Container,
                b"ACTI" | b"TERM" | b"DOOR" | b"FURN" | b"TACT" => What::Thing,
                b"PERK" => What::Perk,
                b"ACHR" | b"ACRE" => {
                    let mut base = None;
                    let _ = r.visit_subrecords(|sig, data| {
                        if sig == b"NAME" && data.len() == 4 {
                            base = Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]));
                        }
                    });
                    placed.extend(base.map(owner));
                    return;
                }
                _ => return,
            };
            let Ok((Some(edid), name)) = fnv_esm::inventory::names(r) else { return };
            if what == What::Perk {
                // A later plugin's change of it says anew.
                if runs_a_stage(r) {
                    game.stage_perks.insert(edid.to_lowercase());
                } else {
                    game.stage_perks.remove(&edid.to_lowercase());
                }
            }
            let key = owner(r.header.form_id);
            let plugin = p.header.masters.iter().map(|m| &m.name).chain([&p.name]).find(|n| n.to_lowercase() == key.0).cloned().unwrap_or_else(|| p.name.clone());
            if what == What::Item {
                game.looks.insert(key.clone(), look(r));
            }
            let e = Entry { what, sig: r.header.sig, edid, name: name.unwrap_or_default(), plugin, form: key.1, placed: false };
            match by_form.get(&key) {
                Some(i) => game.entries[*i] = e,
                None => {
                    by_form.insert(key, game.entries.len());
                    game.entries.push(e);
                }
            }
        });
    }
    for key in placed {
        if let Some(i) = by_form.get(&key) {
            game.entries[*i].placed = true;
        }
    }
    // Those in the world first, then by name; the nameless last.
    game.entries.sort_by_cached_key(|e| (!e.placed && matches!(e.what, What::Npc | What::Creature), e.name.is_empty(), e.name.to_lowercase(), e.edid.to_lowercase()));
    game
}

impl Game {
    pub fn find(&self, edid: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.edid.eq_ignore_ascii_case(edid))
    }

    /// The record of an NPC by its plugin and number.
    pub fn npc(&self, plugin: &str, form: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.what == What::Npc && e.form == form && e.plugin.eq_ignore_ascii_case(plugin))
    }

    /// The record of an item, the same way.
    pub fn item(&self, plugin: &str, form: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.what == What::Item && e.form == form && e.plugin.eq_ignore_ascii_case(plugin))
    }

    /// The item an NPC carries: one of the authors' own is known by its Editor ID.
    pub fn carried(&self, c: &Carried) -> Option<&Entry> {
        if items::own(&c.edid).is_some() { self.find(&c.edid) } else { self.item(&c.plugin, c.form) }
    }

    /// The model and the icon of an item of the data.
    pub fn look(&self, plugin: &str, form: u32) -> Option<(&str, &str)> {
        self.looks.get(&(plugin.to_lowercase(), form)).map(|(m, i)| (m.as_str(), i.as_str()))
    }

    /// Have the authors' own `items` among the rest, first of all, called as in `lang`. They
    /// have no number here.
    pub fn set_own(&mut self, items: &BTreeMap<String, Item>, lang: Lang) {
        self.entries.retain(|e| items::own(&e.edid).is_none());
        let own = items.values().map(|i| Entry { what: What::Item, sig: *b"MISC", edid: i.edid(), name: i.name.shown(lang).to_string(), plugin: crate::plugin::NAME.into(), form: 0, placed: false });
        self.entries.splice(0..0, own);
    }

    /// The record of a container, the same way.
    pub fn container(&self, plugin: &str, form: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.what == What::Container && e.form == form && e.plugin.eq_ignore_ascii_case(plugin))
    }

    /// What a player's hand uses, the same way.
    pub fn used(&self, plugin: &str, form: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| matches!(e.what, What::Container | What::Thing) && e.form == form && e.plugin.eq_ignore_ascii_case(plugin))
    }

    /// The perk of this Editor ID.
    pub fn perk(&self, edid: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.what == What::Perk && e.edid.eq_ignore_ascii_case(edid))
    }

    /// Those of `whats` with every word of `text` in their name or Editor ID.
    pub fn search<'a>(&'a self, whats: &[What], text: &str) -> Vec<&'a Entry> {
        let words: Vec<String> = text.to_lowercase().split_whitespace().map(str::to_string).collect();
        self.entries
            .iter()
            .filter(|e| whats.contains(&e.what))
            .filter(|e| {
                let hay = format!("{} {}", e.name.to_lowercase(), e.edid.to_lowercase());
                words.iter().all(|w| hay.contains(w))
            })
            .collect()
    }

    /// How many people and creatures a kill quest's goal takes, as the server's Lua tells
    /// them (lib/quest.luau, `matches`).
    pub fn targets(&self, target: &[String], part: &[String], names: &[String]) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| matches!(e.what, What::Npc | What::Creature))
            .filter(|e| {
                let (edid, name) = (e.edid.to_lowercase(), e.name.to_lowercase());
                target.iter().any(|t| t.to_lowercase() == edid) || part.iter().any(|t| edid.contains(&t.to_lowercase())) || names.iter().any(|t| t.to_lowercase() == name)
            })
            .collect()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [sig.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
    }

    fn record(sig: &[u8; 4], form: u32, body: &[u8]) -> Vec<u8> {
        let mut out = sig.to_vec();
        for n in [body.len() as u32, 0, form, 0, 15] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    /// A plugin of (signature, FormID, Editor ID, name or base) rows, in one group a row.
    pub fn plugin(masters: &[&str], rows: &[(&[u8; 4], u32, &str, &str)]) -> Vec<u8> {
        let mut head = sub(b"HEDR", &[0; 12]);
        for m in masters {
            head.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        }
        let mut out = record(b"TES4", 0, &head);
        for (sig, form, edid, name) in rows {
            let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
            if *name == "Trained" {
                body.extend(sub(b"PRKE", &[0, 0, 0]));
            }
            if *sig == b"WEAP" {
                body.extend([sub(b"MODL", b"hand.nif\0"), sub(b"ICON", b"gun.dds\0"), sub(b"MOD4", b"ground.nif\0")].concat());
            } else if *sig == b"MISC" {
                body.extend(sub(b"MODL", format!("{edid}.nif\0").as_bytes()));
            }
            if *sig == b"ACHR" {
                body.extend(sub(b"NAME", &u32::from_str_radix(name, 16).unwrap().to_le_bytes()));
            } else if !name.is_empty() {
                body.extend(sub(b"FULL", format!("{name}\0").as_bytes()));
            }
            let r = record(sig, *form, &body);
            out.extend(b"GRUP");
            out.extend((24 + r.len() as u32).to_le_bytes());
            out.extend(*sig);
            out.extend([0; 12]);
            out.extend(r);
        }
        out
    }

    #[test]
    fn the_people_and_items_of_the_load_order() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-data-{}", std::process::id()));
        let (data, mods) = (dir.join("Data"), dir.join("mods"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(data.join("FalloutNV.esm"), plugin(&[], &[(b"NPC_", 5, "Extra", "Aaron"), (b"NPC_", 1, "Sunny", "Sunny Smiles"), (b"ACHR", 2, "SunnyRef", "1"), (b"MISC", 3, "Hide", "Gecko Hide"), (b"CREA", 4, "VGeckoSmall", "Gecko"), (b"PERK", 6, "Tough", "Tough"), (b"PERK", 7, "Trained", "Trained")])).unwrap();
        std::fs::write(data.join("Other.esp"), b"not read").unwrap();
        std::fs::write(mods.join("Town.esp"), plugin(&["FalloutNV.esm"], &[(b"NPC_", 0x0100_0801, "Trader", "Trader"), (b"MISC", 3, "Hide", "Fine Hide"), (b"WEAP", 0x0100_0900, "Gun", "")])).unwrap();
        std::fs::write(mods.join("Bad.esp"), b"nonsense").unwrap();
        std::fs::write(mods.join("OnlineQuests.esp"), b"its own").unwrap();
        // A list of the server's own: only what it names, in its order, from either folder.
        let named = ["Town.esp", "Other.esp", "None.esp", "OnlineQuests.esp"].map(String::from);
        assert_eq!(plugins(&data, Some(&mods), Some(&named)), [mods.join("Town.esp"), data.join("Other.esp")]);
        let g = read(&plugins(&data, Some(&mods), None));
        assert_eq!(g.order, ["FalloutNV.esm", "Town.esp"]);
        assert_eq!(g.problems.len(), 1, "{:?}", g.problems);
        assert_eq!(g.search(&[What::Npc], "").iter().map(|e| e.edid.as_str()).collect::<Vec<_>>(), ["Sunny", "Extra", "Trader"], "who is in the world first");
        assert_eq!(g.find("hide").map(|e| (e.name.as_str(), e.plugin.as_str())), Some(("Fine Hide", "FalloutNV.esm")));
        assert_eq!(g.perk("tough").map(|e| e.form), Some(6));
        assert_eq!((g.perk("hide"), g.stage_perks.iter().map(String::as_str).collect::<Vec<_>>()), (None, vec!["trained"]));
        assert_eq!(g.npc("town.esp", 0x801).unwrap().edid, "Trader");
        assert_eq!(g.search(&[What::Npc, What::Creature], "smi sun").len(), 1);
        assert_eq!(g.targets(&[], &["gecko".into()], &[]).len(), 1);
        assert_eq!(g.targets(&["SUNNY".into()], &[], &["gecko".into()]).len(), 2);
        assert_eq!((g.look("falloutnv.esm", 3), g.look("Town.esp", 0x900), g.look("Town.esp", 0x801)), (Some(("Hide.nif", "")), Some(("ground.nif", "gun.dds")), None));
        // The authors' own items are found with the rest, and anew each time they change.
        let mut g = g;
        let mut b = crate::model::Book::default();
        let id = b.new_item(crate::model::Words::new("Letter", "Письмо"));
        for _ in 0..2 {
            g.set_own(&b.items, Lang::Ru);
        }
        assert_eq!(g.search(&[What::Item], "").iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Письмо", "Fine Hide", ""]);
        let c = Carried { edid: b.items[&id].edid(), plugin: crate::plugin::NAME.into(), form: 0, count: 1 };
        assert_eq!((g.carried(&c).map(|e| e.name.as_str()), g.carried(&Carried { edid: "Hide".into(), plugin: "FalloutNV.esm".into(), form: 3, count: 1 }).map(|e| e.name.as_str())), (Some("Письмо"), Some("Fine Hide")));
        g.set_own(&BTreeMap::new(), Lang::Ru);
        assert_eq!(g.search(&[What::Item], "").len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
