//! `OnlineQuests.esp`: the records of the NPCs (§26.269) and the items (§26.310) of the
//! editor's own, written from the [`Book`]. What they say, as what everyone else says, is in no plugin: the server has it
//! from the quests' files (`talk`, §26.276), so a plugin is written only where there is such
//! an NPC or item, and changes only when one does.
//!
//! An NPC is an NPC_ record here and the one AI package it has. What it does not say itself
//! it takes from the NPC it looks like by the record's template flags, so none of that NPC's
//! data is copied (actors.md §1.1): only names and numbers of the game's own records are
//! written. An item is a MISC record with the model and the icon of one there is. The records' layouts are docs/spec-notes/esm.md's.

use crate::items::{self, Item, VALUE_MAX, WEIGHT_MAX};
use crate::model::{Body, Book, Lang, Npc, CARRIED_MAX};
use fnv_util::text::CodePage;

pub const NAME: &str = "OnlineQuests.esp";
const GAME: &str = "FalloutNV.esm";
/// The first number a plugin of its own has.
const FIRST: u32 = 0x800;
/// Records' form version, as most of FalloutNV.esm's have [observed: esm.md].
const FORM_VERSION: u16 = 15;

/// Where in its row of numbers an own NPC's record is; its package is the next one.
pub const BODY: u32 = 3;

/// A record's flag "Quest Item" [documented: docs/spec-notes/esm.md, bit 10].
const QUEST_ITEM: u32 = 1 << 10;

/// The code page a plugin's text in `l` is written in.
pub fn page(l: Lang) -> CodePage {
    match l {
        Lang::En => CodePage::Windows1252,
        Lang::Ru => CodePage::Windows1251,
    }
}

fn sub(out: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
}

/// The plugin's bytes as they are put together, with the count of records and groups.
struct Writer {
    page: CodePage,
    lang: Lang,
    /// The plugin's own index in its FormIDs: how many masters it has.
    own: u32,
    count: i32,
}

impl Writer {
    fn text(&self, s: &str) -> Result<Vec<u8>, String> {
        let mut b = self.page.encode(s).ok_or_else(|| format!("{s:?} has a letter that the game's text in {:?} cannot hold", self.lang.code()))?;
        b.push(0);
        if b.len() > u16::MAX as usize {
            return Err(format!("a line is too long: {} letters", b.len()));
        }
        Ok(b)
    }

    fn record(&mut self, sig: &[u8; 4], form: u32, body: &[u8]) -> Vec<u8> {
        self.flagged(sig, 0, form, body)
    }

    fn flagged(&mut self, sig: &[u8; 4], flags: u32, form: u32, body: &[u8]) -> Vec<u8> {
        self.count += 1;
        let mut out = sig.to_vec();
        for n in [body.len() as u32, flags, form, 0] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&FORM_VERSION.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(body);
        out
    }

    fn group(&mut self, label: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
        self.count += 1;
        let mut out = b"GRUP".to_vec();
        out.extend_from_slice(&(24 + body.len() as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(body);
        out
    }
}

/// An item's record.
fn item(w: &mut Writer, i: &Item) -> Result<Vec<u8>, String> {
    let name = match i.name.shown(w.lang) {
        "" => return Err(format!("the item {} has no name", i.id)),
        t => t.to_string(),
    };
    if i.mesh.is_empty() {
        return Err(format!("the item {} looks like nothing", i.id));
    }
    let mut d = Vec::new();
    sub(&mut d, b"EDID", &w.text(&i.edid())?);
    sub(&mut d, b"FULL", &w.text(&name)?);
    sub(&mut d, b"MODL", &w.text(&i.mesh)?);
    if !i.icon.is_empty() {
        sub(&mut d, b"ICON", &w.text(&i.icon)?);
    }
    // Value and weight.
    let mut data = (i.value.clamp(0, VALUE_MAX) as i32).to_le_bytes().to_vec();
    data.extend_from_slice(&if i.weight.is_nan() { 0.0 } else { i.weight.clamp(0.0, WEIGHT_MAX) }.to_le_bytes());
    sub(&mut d, b"DATA", &data);
    let form = w.own << 24 | i.form;
    Ok(w.flagged(b"MISC", if i.quest { QUEST_ITEM } else { 0 }, form, &d))
}

/// An own NPC's record and its package. `at`: a record's FormID by its plugin and number,
/// `own`: an own item's by its Editor ID.
fn person(w: &mut Writer, n: &Npc, b: &Body, at: &dyn Fn(&str, u32) -> u32, own: &dyn Fn(&str) -> Option<Result<u32, String>>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let form = w.own << 24 | n.npc_form;
    let name = match n.name.shown(w.lang) {
        "" => return Err(format!("the NPC {} has no name", n.key)),
        t => t.to_string(),
    };
    if b.like.plugin.is_empty() {
        return Err(format!("the NPC {} looks like nobody", n.key));
    }
    let mut d = Vec::new();
    sub(&mut d, b"EDID", &w.text(&n.npc)?);
    sub(&mut d, b"FULL", &w.text(&name)?);
    // Use Template; Essential unless it can be killed.
    let flags: u32 = 1 << 8 | if b.mortal { 0 } else { 1 << 1 };
    // From the template: Traits, Stats, Model/Animation, and Inventory when it has none.
    let from: u16 = 1 | 1 << 1 | 1 << 6 | if b.items.is_empty() { 1 << 8 } else { 0 };
    let mut acbs = flags.to_le_bytes().to_vec();
    // Fatigue, barter gold, level, its least and most, speed 100 %, karma, disposition.
    for v in [50u16, 0, 1, 0, 0, 100] {
        acbs.extend_from_slice(&v.to_le_bytes());
    }
    acbs.extend_from_slice(&0f32.to_le_bytes());
    acbs.extend_from_slice(&50i16.to_le_bytes());
    acbs.extend_from_slice(&from.to_le_bytes());
    sub(&mut d, b"ACBS", &acbs);
    sub(&mut d, b"TPLT", &at(&b.like.plugin, b.like.form).to_le_bytes());
    for i in b.items.iter().take(CARRIED_MAX) {
        let form = own(&i.edid).unwrap_or_else(|| Ok(at(&i.plugin, i.form)))?;
        let mut c = form.to_le_bytes().to_vec();
        c.extend_from_slice(&(i.count.clamp(1, 30_000) as i32).to_le_bytes());
        sub(&mut d, b"CNTO", &c);
    }
    // Unaggressive; foolhardy or cowardly; energy and responsibility 50; neutral; no
    // services, no training; helps nobody.
    let mut aidt = vec![0u8, if b.coward { 0 } else { 4 }, 50, 50, 0, 0, 0, 0];
    aidt.extend_from_slice(&[0; 12]);
    sub(&mut d, b"AIDT", &aidt);
    sub(&mut d, b"PKID", &(form + 1).to_le_bytes());
    // Health and the seven attributes, the skills and their offsets: read only where the
    // template's are not.
    let mut data = 100i32.to_le_bytes().to_vec();
    data.extend_from_slice(&[5; 7]);
    sub(&mut d, b"DATA", &data);
    sub(&mut d, b"DNAM", &[15; 14].into_iter().chain([0; 14]).collect::<Vec<u8>>());
    let npc = w.record(b"NPC_", form, &d);

    // A Sandbox about where it was put, or a Travel there and no further
    // (docs/spec-notes/packages.md §1).
    let mut p = Vec::new();
    sub(&mut p, b"EDID", &w.text(&format!("{}_Place", n.npc))?);
    // One with a route goes from place to place: the server moves the place (§26.280).
    let wander = if b.route.is_empty() { b.wander.clamp(0, 10_000) as i32 } else { 0 };
    let mut pkdt = vec![0, 0, 0, 0, if wander > 0 { 12 } else { 6 }, 0];
    pkdt.extend_from_slice(&[0; 6]);
    sub(&mut p, b"PKDT", &pkdt);
    let mut pldt = 3i32.to_le_bytes().to_vec();
    pldt.extend_from_slice(&[0; 4]);
    pldt.extend_from_slice(&wander.to_le_bytes());
    sub(&mut p, b"PLDT", &pldt);
    // Any month, day, date and hour, for no set time.
    sub(&mut p, b"PSDT", &[0xFF, 0xFF, 0, 0xFF, 0, 0, 0, 0]);
    Ok((npc, w.record(b"PACK", form + 1, &p)))
}

/// The plugin of `book`'s own NPCs and items in `lang`; `None`: it has none. `order` is the load
/// order's plugins, by which its masters are put. What is said is checked with it, so that a
/// book with a plugin is one that can be served ([`crate::talk`]).
pub fn write(book: &Book, lang: Lang, order: &[String]) -> Result<Option<Vec<u8>>, String> {
    crate::talk::Talk::of(book, lang)?;
    let people: Vec<(&Npc, &Body)> = book.npcs.values().filter(|n| n.own()).filter_map(|n| Some((n, n.body.as_ref()?))).collect();
    if people.is_empty() && book.items.is_empty() {
        return Ok(None);
    }
    // The masters: the game, and the plugins its people are of, in the load order.
    let mut masters = vec![GAME.to_string()];
    let place = |m: &String| order.iter().position(|o| o.eq_ignore_ascii_case(m)).unwrap_or(usize::MAX);
    let mut others: Vec<String> = Vec::new();
    for plugin in people.iter().flat_map(|(n, _)| n.plugins()) {
        if !plugin.eq_ignore_ascii_case(GAME) && !others.iter().any(|o| o.eq_ignore_ascii_case(plugin)) {
            others.push(plugin.into());
        }
    }
    others.sort_by_key(|m| (place(m), m.to_lowercase()));
    masters.extend(others);
    let mut w = Writer { page: page(lang), lang, own: masters.len() as u32, count: 0 };
    // Past the masters is this plugin itself.
    let at = |plugin: &str, form: u32| (masters.iter().position(|m| m.eq_ignore_ascii_case(plugin)).unwrap_or(masters.len()) as u32) << 24 | (form & 0xFF_FFFF);
    let own = |edid: &str| items::own(edid).map(|id| book.items.get(id).map(|i| (masters.len() as u32) << 24 | i.form).ok_or_else(|| format!("there is no item {edid}")));
    let (mut things, mut bodies, mut packs) = (Vec::new(), Vec::new(), Vec::new());
    for i in book.items.values() {
        things.extend(item(&mut w, i)?);
    }
    for (n, b) in &people {
        let (npc, pack) = person(&mut w, n, b, &at, &own)?;
        bodies.extend(npc);
        packs.extend(pack);
    }
    let mut body = Vec::new();
    for (label, records) in [(*b"MISC", &things), (*b"NPC_", &bodies), (*b"PACK", &packs)] {
        if !records.is_empty() {
            body.extend(w.group(label, 0, records));
        }
    }

    // HEDR counts the records and groups after it [observed: esm.md].
    let next = people.iter().map(|(n, _)| n.form).chain(book.items.values().map(|i| i.form)).max().unwrap_or(FIRST) + 8;
    let mut h = Vec::new();
    let mut hedr = 1.34f32.to_le_bytes().to_vec();
    hedr.extend_from_slice(&w.count.to_le_bytes());
    hedr.extend_from_slice(&next.to_le_bytes());
    sub(&mut h, b"HEDR", &hedr);
    for m in &masters {
        sub(&mut h, b"MAST", &w.text(m)?);
        sub(&mut h, b"DATA", &[0; 8]);
    }
    let mut out = w.record(b"TES4", 0, &h);
    out.extend(body);
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Quest, Words};
    use fnv_esm::plugin::Plugin;
    use fnv_esm::raw::{visit_records, Record};

    fn records(p: &Plugin) -> Vec<&Record> {
        let mut out = Vec::new();
        visit_records(&p.nodes[1..], &mut |r, _| out.push(r));
        out
    }

    fn texts(r: &Record, sig: &[u8; 4], page: CodePage) -> Vec<String> {
        r.subrecords().unwrap().iter().filter(|s| &s.sig == sig).map(|s| page.decode_z(&s.data)).collect()
    }

    #[test]
    fn an_npc_of_its_own_is_a_record_with_a_package() {
        let mut b = Book::default();
        let like = |plugin: &str, form| crate::model::Record { edid: "Like".into(), plugin: plugin.into(), form };
        let ivan = b.new_npc(like("FalloutNV.esm", 0x104C7F), Words::new("Ivan", "Иван"));
        assert_eq!(ivan, "own_ivan");
        let anna = b.new_npc(like("MPTown.esp", 0x801), Words::new("Anna", ""));
        let body = b.npcs.get_mut(&anna).unwrap().body.as_mut().unwrap();
        body.items = vec![crate::model::Carried { edid: "Vest".into(), plugin: "MPClothes.esp".into(), form: 0x900, count: 1 }];
        (body.mortal, body.coward, body.wander) = (true, true, 300);
        let order = ["FalloutNV.esm", "MPClothes.esp", "MPTown.esp"].map(String::from);
        let bytes = write(&b, Lang::Ru, &order).unwrap().expect("with no quest too");
        let p = Plugin::parse(&bytes, NAME.into()).unwrap();
        assert_eq!(p.header.masters.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), order);
        assert_eq!(fnv_esm::inventory::stats_json(&p)["hedr_matches_records_plus_groups_minus_one"], true);
        let all = records(&p);
        let get = |r: &Record, sig: &[u8; 4]| r.subrecords().unwrap().iter().filter(|s| &s.sig == sig).map(|s| s.data.to_vec()).collect::<Vec<_>>();
        let word = |d: &[u8], at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap());
        let one = |form: u32| *all.iter().find(|r| r.header.form_id == form).unwrap();
        let (i, a) = (&b.npcs[&ivan], &b.npcs[&anna]);
        assert_eq!((i.npc.as_str(), i.npc_form, i.plugin.as_str()), ("MPE_own_ivan", i.form + BODY, NAME));
        let (ri, ra) = (one(3 << 24 | i.npc_form), one(3 << 24 | a.npc_form));
        assert_eq!((ri.sig_str(), texts(ri, b"FULL", page(Lang::Ru))), ("NPC_".into(), vec!["Иван".to_string()]));
        // Ivan is dressed as the one he looks like, and cannot die; Anna is not, and can.
        let acbs = |r: &Record| { let d = get(r, b"ACBS").remove(0); (d.len(), word(&d, 0), u16::from_le_bytes(d[22..24].try_into().unwrap())) };
        assert_eq!((acbs(ri), acbs(ra)), ((24, 0x102, 0x143), (24, 0x100, 0x43)));
        assert_eq!((word(&get(ri, b"TPLT")[0], 0), word(&get(ra, b"TPLT")[0], 0)), (0x0010_4C7F, 0x0200_0801));
        assert_eq!((get(ri, b"CNTO").len(), get(ra, b"CNTO").iter().map(|c| (word(c, 0), word(c, 4))).collect::<Vec<_>>()), (0, vec![(0x0100_0900, 1)]));
        assert_eq!((get(ri, b"AIDT")[0].len(), get(ri, b"AIDT")[0][1], get(ra, b"AIDT")[0][1]), (20, 4, 0));
        for (r, ty, radius) in [(ri, 6, 0), (ra, 12, 300)] {
            let pack = one(word(&get(r, b"PKID")[0], 0));
            assert_eq!((pack.sig_str(), get(pack, b"PKDT")[0][4], word(&get(pack, b"PLDT")[0], 0), word(&get(pack, b"PLDT")[0], 8)), ("PACK".into(), ty, 3, radius));
        }
        // With a route Anna goes from place to place, and no more about.
        b.npcs.get_mut(&anna).unwrap().body.as_mut().unwrap().route = vec!["well".into()];
        let bytes = write(&b, Lang::Ru, &order).unwrap().unwrap();
        let p = Plugin::parse(&bytes, NAME.into()).unwrap();
        let ways: Vec<(u8, u32)> = records(&p).iter().filter(|r| &r.header.sig == b"PACK").map(|r| (get(r, b"PKDT")[0][4], word(&get(r, b"PLDT")[0], 8))).collect();
        assert_eq!(ways, [(6, 0); 2]);
        // What they say is not in it.
        assert!(all.iter().all(|r| matches!(&r.header.sig, b"NPC_" | b"PACK")));
        b.npcs.get_mut(&ivan).unwrap().name = Words::default();
        assert!(write(&b, Lang::Ru, &order).unwrap_err().contains("own_ivan has no name"));
    }

    #[test]
    fn an_item_of_its_own_is_a_record_and_who_carries_it_has_its_number() {
        let mut b = Book::default();
        let letter = b.new_item(Words::new("Old letter", "Старое письмо"));
        let scrap = b.new_item(Words::new("Scrap", ""));
        assert!(write(&b, Lang::Ru, &[]).unwrap_err().contains("looks like nothing"));
        for (id, mesh) in [(&letter, "Clutter\\Fake\\Letter.NIF"), (&scrap, "a.nif")] {
            b.items.get_mut(id).unwrap().mesh = mesh.into();
        }
        let i = b.items.get_mut(&letter).unwrap();
        (i.icon, i.value, i.weight) = ("Fake\\letter.dds".into(), 12, 0.5);
        b.items.get_mut(&scrap).unwrap().quest = false;
        let get = |r: &Record, sig: &[u8; 4]| r.subrecords().unwrap().iter().find(|s| &s.sig == sig).map(|s| s.data.to_vec());
        // Items alone are a plugin too.
        let p = Plugin::parse(&write(&b, Lang::Ru, &[]).unwrap().unwrap(), NAME.into()).unwrap();
        let all = records(&p);
        assert_eq!(all.iter().map(|r| r.sig_str()).collect::<Vec<_>>(), ["MISC", "MISC"]);
        assert_eq!(fnv_esm::inventory::stats_json(&p)["hedr_matches_records_plus_groups_minus_one"], true);
        let one = |id: &str| *all.iter().find(|r| r.header.form_id == 1 << 24 | b.items[id].form).unwrap();
        let (l, s) = (one(&letter), one(&scrap));
        assert_eq!((l.header.flags & QUEST_ITEM != 0, s.header.flags & QUEST_ITEM != 0), (true, false));
        assert_eq!((texts(l, b"EDID", page(Lang::Ru)), texts(l, b"FULL", page(Lang::Ru))), (vec!["MPEItem_old_letter".to_string()], vec!["Старое письмо".to_string()]));
        assert_eq!((texts(l, b"MODL", page(Lang::Ru)), texts(l, b"ICON", page(Lang::Ru))), (vec!["Clutter\\Fake\\Letter.NIF".to_string()], vec!["Fake\\letter.dds".to_string()]));
        assert_eq!(get(l, b"DATA").unwrap(), [&12i32.to_le_bytes()[..], &0.5f32.to_le_bytes()].concat());
        assert_eq!((get(s, b"ICON"), get(s, b"DATA").unwrap()), (None, vec![0; 8]));
        // One an NPC carries is told by its Editor ID, whatever number it is given.
        let k = b.new_npc(crate::model::Record { edid: "Like".into(), plugin: "FalloutNV.esm".into(), form: 9 }, Words::new("Ivan", ""));
        b.npcs.get_mut(&k).unwrap().body.as_mut().unwrap().items = vec![crate::model::Carried { edid: b.items[&letter].edid(), plugin: NAME.into(), form: 0, count: 2 }];
        let p = Plugin::parse(&write(&b, Lang::En, &[]).unwrap().unwrap(), NAME.into()).unwrap();
        assert_eq!(p.header.masters.len(), 1, "it is no master of itself");
        let c = get(records(&p).iter().find(|r| &r.header.sig == b"NPC_").unwrap(), b"CNTO").unwrap();
        assert_eq!(c, [(1u32 << 24 | b.items[&letter].form).to_le_bytes(), 2u32.to_le_bytes()].concat());
        b.items.remove(&letter);
        assert!(write(&b, Lang::En, &[]).unwrap_err().contains("no item MPEItem_old_letter"));
    }

    #[test]
    fn quests_alone_are_no_plugin() {
        let mut b = Book::default();
        let sunny = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::default());
        let mut q = Quest::new("hides", &sunny);
        q.off = false;
        b.quests.insert("hides".into(), q);
        b.settle_forms();
        assert!(write(&b, Lang::En, &[]).unwrap_err().contains("has no text"), "what cannot be said is told");
        let q = b.quests.get_mut("hides").unwrap();
        for w in [&mut q.offer_say, &mut q.offer_answer, &mut q.done_say, &mut q.done_answer] {
            *w = Words::new("Text", "");
        }
        assert_eq!(write(&b, Lang::En, &[]), Ok(None));
    }
}
