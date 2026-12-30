//! An author's quests and the server's put together: what only one of them changed since the
//! last time both were the same (`base`) is taken from that one, what both changed is a
//! [`Clash`] for the author to settle.

use crate::folder::{Clash, Thing};
use crate::items::Item;
use crate::model::{Book, Npc};
use std::collections::BTreeSet;

/// Everything with a file of its own in any of `books`.
fn things(books: &[&Book]) -> BTreeSet<Thing> {
    books.iter().flat_map(|b| b.npcs.keys().cloned().map(Thing::Npc).chain(b.quests.keys().cloned().map(Thing::Quest)).chain(b.points.keys().cloned().map(Thing::Point)).chain(b.sites.keys().cloned().map(Thing::Site)).chain(b.chests.keys().cloned().map(Thing::Chest)).chain(b.items.keys().cloned().map(Thing::Item)).chain(b.rows.keys().cloned().map(Thing::Row))).collect()
}

/// `thing` is the same in both, but for who changed it, when, and its numbers.
pub fn same(a: &Book, b: &Book, thing: &Thing) -> bool {
    match thing {
        Thing::Npc(k) => match (a.npcs.get(k), b.npcs.get(k)) {
            (Some(x), Some(y)) => x.same_as(y),
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Quest(k) => match (a.quests.get(k), b.quests.get(k)) {
            (Some(x), Some(y)) => x.same_as(y) && a.folders.get(k) == b.folders.get(k),
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Point(k) => match (a.points.get(k), b.points.get(k)) {
            (Some(x), Some(y)) => x.same_as(y),
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Site(k) => match (a.sites.get(k), b.sites.get(k)) {
            (Some(x), Some(y)) => x.same_as(y),
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Chest(k) => match (a.chests.get(k), b.chests.get(k)) {
            (Some(x), Some(y)) => x.same_as(y),
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Item(k) => match (a.items.get(k), b.items.get(k)) {
            (Some(x), Some(y)) => x.same_as(y),
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Row(k) => a.rows.get(k) == b.rows.get(k),
        Thing::Retired => a.retired == b.retired,
    }
}

/// What differs between the two, but for the ids taken out.
pub fn differ(a: &Book, b: &Book) -> Vec<Thing> {
    things(&[a, b]).into_iter().filter(|t| !same(a, b, t)).collect()
}

/// Make `thing` of `book` what it is in `from`; it keeps its own numbers.
pub fn take(book: &mut Book, from: &Book, thing: &Thing) {
    match thing {
        Thing::Npc(k) => match from.npcs.get(k) {
            Some(n) => {
                let form = book.npcs.get(k).map_or(n.form, |old| old.form);
                let mut n = Npc { form, ..n.clone() };
                n.settle();
                book.npcs.insert(k.clone(), n);
            }
            // Someone's quest may still be this one's.
            None if book.quests.values().any(|q| q.people().any(|p| p == k)) => {}
            None => {
                book.npcs.remove(k);
            }
        },
        Thing::Quest(k) => match from.quests.get(k) {
            Some(q) => {
                let mut q = q.clone();
                if let Some(old) = book.quests.get(k) {
                    q.form = old.form;
                }
                match from.folders.get(k) {
                    Some(f) => book.folders.insert(k.clone(), f.clone()),
                    None => book.folders.remove(k),
                };
                book.retired.remove(k);
                book.quests.insert(k.clone(), q);
            }
            None => book.remove(k),
        },
        Thing::Point(k) => match from.points.get(k) {
            Some(p) => {
                book.points.insert(k.clone(), p.clone());
            }
            // Someone may still go by it.
            None if book.by_point(k).next().is_some() => {}
            None => {
                book.points.remove(k);
            }
        },
        Thing::Site(k) => match from.sites.get(k) {
            Some(s) => {
                book.sites.insert(k.clone(), s.clone());
            }
            // Someone's dungeon may still be in it.
            None if book.by_site(k).next().is_some() => {}
            None => {
                book.sites.remove(k);
            }
        },
        Thing::Chest(k) => match from.chests.get(k) {
            Some(c) => {
                book.chests.insert(k.clone(), c.clone());
            }
            None => {
                book.chests.remove(k);
            }
        },
        Thing::Item(k) => match from.items.get(k) {
            Some(i) => {
                let form = book.items.get(k).map_or(i.form, |old| old.form);
                book.items.insert(k.clone(), Item { form, ..i.clone() });
            }
            // Someone's quest may still ask for it or give it.
            None if book.by_item(k).next().is_some() => {}
            None => {
                book.items.remove(k);
            }
        },
        Thing::Row(k) => match from.rows.get(k) {
            Some(r) => {
                book.rows.insert(k.clone(), r.clone());
            }
            None => {
                book.rows.remove(k);
            }
        },
        Thing::Retired => {}
    }
}

/// The order in which things are taken out: what goes by another before that one.
pub fn last(t: &Thing) -> u8 {
    match t {
        Thing::Quest(_) => 0,
        Thing::Npc(_) | Thing::Row(_) | Thing::Site(_) | Thing::Chest(_) => 1,
        Thing::Point(_) | Thing::Item(_) | Thing::Retired => 2,
    }
}

/// `mine` and `theirs` together, and what both changed (it is as `theirs` has it until
/// [`take`]n from `mine`).
pub fn merge(base: &Book, mine: &Book, theirs: &Book) -> (Book, Vec<Clash>) {
    let mut out = theirs.clone();
    let mut clashes = Vec::new();
    // Quests before NPCs, points and items last: whether one is still someone's is known then.
    let mut all: Vec<Thing> = things(&[base, mine, theirs]).into_iter().collect();
    all.sort_by_key(last);
    for t in all {
        if same(base, mine, &t) || same(mine, theirs, &t) {
            continue;
        }
        if same(base, theirs, &t) {
            take(&mut out, mine, &t);
            continue;
        }
        let who = match &t {
            Thing::Quest(k) => theirs.quests.get(k).map(|q| q.author.clone()),
            Thing::Npc(k) => theirs.npcs.get(k).map(|_| String::new()),
            Thing::Point(k) => theirs.points.get(k).map(|p| p.author.clone()),
            Thing::Site(k) => theirs.sites.get(k).map(|s| s.author.clone()),
            Thing::Chest(k) => theirs.chests.get(k).map(|c| c.author.clone()),
            Thing::Item(k) => theirs.items.get(k).map(|i| i.author.clone()),
            Thing::Row(k) => theirs.rows.get(k).map(|_| String::new()),
            Thing::Retired => None,
        };
        clashes.push(Clash { thing: t, theirs: who });
    }
    (out, clashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Quest, Words};

    fn book(ids: &[&str]) -> Book {
        let mut b = Book::default();
        let k = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::new("Sunny", ""));
        for id in ids {
            let mut q = Quest::new(id, &k);
            q.form = b.free_form(&format!("quest:{id}"));
            b.quests.insert(id.to_string(), q);
        }
        b
    }

    #[test]
    fn a_point_is_merged_and_sent_with_who_stands_there() {
        use crate::points::Point;
        let mut base = book(&["a"]);
        let k = base.new_npc(crate::model::Record { plugin: "FalloutNV.esm".into(), form: 5, ..Default::default() }, Words::new("Ivan", ""));
        base.quests.get_mut("a").unwrap().giver = k.clone();
        base.points.insert("camp".into(), Point { id: "camp".into(), name: "Camp".into(), cell: "WastelandNV".into(), ..Default::default() });
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        // Taken out here, while there someone came to stand on it: it stays.
        mine.points.clear();
        theirs.npcs.get_mut(&k).unwrap().body.as_mut().unwrap().point = "camp".into();
        let (out, clashes) = merge(&base, &mine, &theirs);
        assert!(clashes.is_empty() && out.points.contains_key("camp"));
        // Moved by both: it is asked.
        let mut mine = base.clone();
        mine.points.get_mut("camp").unwrap().x = 1.0;
        let at = theirs.points.get_mut("camp").unwrap();
        (at.x, at.author) = (2.0, "Ann".into());
        let (mut out, clashes) = merge(&base, &mine, &theirs);
        assert_eq!(clashes, [Clash { thing: Thing::Point("camp".into()), theirs: Some("Ann".into()) }]);
        take(&mut out, &mine, &Thing::Point("camp".into()));
        assert_eq!(out.points["camp"].x, 1.0);
        // The points of a route are its points as well.
        out.points.insert("well".into(), Point { id: "well".into(), name: "Well".into(), cell: "WastelandNV".into(), ..Default::default() });
        out.npcs.get_mut(&k).unwrap().body.as_mut().unwrap().route = vec!["well".into(), "camp".into()];
        assert_eq!(out.by_point("well").count(), 1);
        // Called otherwise, whoever stands there does too; a quest's file has it.
        assert_eq!(out.rename_point("camp", "Лагерь"), "lager");
        let b = out.npcs[&k].body.as_ref().unwrap();
        assert_eq!((b.point.as_str(), b.route.join(" ").as_str()), ("lager", "well lager"));
        let mut third = Book::default();
        crate::model::Bundle::of(&out, ["a"]).put(&mut third, "a");
        assert!(third.points["lager"].x == 1.0 && third.points.contains_key("well"));
    }

    #[test]
    fn an_item_stays_while_it_is_asked_for_and_goes_with_its_quest() {
        use crate::rows::{Row, Sort};
        let mut base = book(&["a"]);
        let id = base.new_item(Words::new("Letter", "Письмо"));
        let edid = base.items[&id].edid();
        assert_eq!((id.as_str(), edid.as_str()), ("letter", "MPEItem_letter"));
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        // Taken out here, while there a quest came to ask for it: it stays.
        mine.items.clear();
        theirs.quests.get_mut("a").unwrap().item.clone_from(&edid);
        let (out, clashes) = merge(&base, &mine, &theirs);
        assert!(clashes.is_empty() && out.items.contains_key(&id));
        // Its number is no change of it, and stays the server's; changed by both, it is asked.
        let mut mine = base.clone();
        theirs.items.get_mut(&id).unwrap().form += 8;
        mine.items.get_mut(&id).unwrap().value = 5;
        let (out, clashes) = merge(&base, &mine, &theirs);
        assert!(clashes.is_empty());
        assert_eq!((out.items[&id].value, out.items[&id].form), (5, theirs.items[&id].form));
        let i = theirs.items.get_mut(&id).unwrap();
        (i.value, i.author) = (9, "Ann".into());
        assert_eq!(merge(&base, &mine, &theirs).1, [Clash { thing: Thing::Item(id.clone()), theirs: Some("Ann".into()) }]);
        // Called otherwise before it is on a server, all who go by it call it so.
        let k = theirs.new_npc(crate::model::Record { plugin: "FalloutNV.esm".into(), form: 5, ..Default::default() }, Words::new("Ivan", ""));
        theirs.npcs.get_mut(&k).unwrap().body.as_mut().unwrap().items = vec![crate::model::Carried { edid: edid.clone(), plugin: crate::plugin::NAME.into(), form: 0, count: 1 }];
        theirs.rows.insert((Sort::Loot, "box".into()), Row::with(&[("items", &["MPEItem_letter 1-2 50%", "Caps001 5"])]));
        assert_eq!(theirs.by_item(&id).count(), 3);
        assert_eq!(theirs.rename_item(&id, "Старое письмо"), "staroe_pis_mo");
        assert_eq!((theirs.by_item(&id).count(), theirs.by_item("staroe_pis_mo").count()), (0, 3));
        assert_eq!(theirs.rows.values().next().unwrap().list("items"), ["MPEItem_staroe_pis_mo 1-2 50%", "Caps001 5"]);
        // Sent in a file with the quest that asks for it.
        let sent = toml::to_string(&crate::model::Bundle::of(&theirs, ["a"])).unwrap();
        let mut third = Book::default();
        crate::model::Bundle::read(&sent).unwrap().put(&mut third, "a");
        assert!(third.items["staroe_pis_mo"].same_as(&theirs.items["staroe_pis_mo"]));
        // Two authors' items with one number get their own.
        let form = third.items["staroe_pis_mo"].form;
        third.quests.get_mut("a").unwrap().form = form;
        assert_eq!(third.settle_forms(), ["staroe_pis_mo"]);
        assert_ne!(third.items["staroe_pis_mo"].form, form);
    }

    #[test]
    fn an_npc_of_its_own_is_the_same_with_other_numbers() {
        let mut mine = book(&["a"]);
        let k = mine.new_npc(crate::model::Record { plugin: "FalloutNV.esm".into(), form: 5, ..Default::default() }, Words::new("Ivan", ""));
        mine.quests.get_mut("a").unwrap().giver = k.clone();
        let mut theirs = mine.clone();
        // The server gave it another number: its record's follows.
        theirs.npcs.get_mut(&k).unwrap().form += 8;
        theirs.settle_forms();
        assert_eq!(theirs.npcs[&k].npc_form, theirs.npcs[&k].form + crate::plugin::BODY);
        assert!(same(&mine, &theirs, &Thing::Npc(k.clone())));
        let base = mine.clone();
        mine.npcs.get_mut(&k).unwrap().body.as_mut().unwrap().point = "camp".into();
        let (out, clashes) = merge(&base, &mine, &theirs);
        assert!(clashes.is_empty());
        let (n, there) = (&out.npcs[&k], &theirs.npcs[&k]);
        assert_eq!((n.form, n.npc_form, n.body.as_ref().unwrap().point.as_str()), (there.form, there.npc_form, "camp"));
        // Sent in a file it stays who it is, and another's of the same name is taken for it.
        let sent = crate::model::Bundle::of(&out, ["a"]);
        let text = toml::to_string(&sent).unwrap();
        let sent = crate::model::Bundle::read(&text).unwrap();
        let mut third = Book::default();
        sent.put(&mut third, "a");
        assert_eq!((third.quests["a"].giver.as_str(), third.npcs[&k].same_as(n)), ("own_ivan", true));
        sent.put(&mut third, "a");
        assert_eq!(third.npcs.len(), 1);
        // Called otherwise, its quest calls it so.
        assert_eq!(third.rename_npc(&k, "own_petr"), "own_petr");
        assert_eq!((third.quests["a"].giver.as_str(), third.npcs["own_petr"].npc.as_str(), third.npcs["own_petr"].status.as_str()), ("own_petr", "MPE_own_petr", "MPE_own_petr_Status"));
    }

    #[test]
    fn each_ones_changes_come_together() {
        let base = book(&["a", "b", "c", "d", "e"]);
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.quests.get_mut("a").unwrap().caps = 1;
        theirs.quests.get_mut("b").unwrap().caps = 2;
        theirs.quests.get_mut("b").unwrap().author = "Anna".into();
        mine.remove("c");
        theirs.remove("d");
        let new = book(&["mine", "hers"]);
        mine.quests.insert("mine".into(), new.quests["mine"].clone());
        mine.folders.insert("mine".into(), "novac".into());
        theirs.quests.insert("hers".into(), new.quests["hers"].clone());
        // Both the same way: no clash. Both differently: one.
        for b in [&mut mine, &mut theirs] {
            b.npcs.values_mut().next().unwrap().greeting = Words::new("Hi", "");
        }
        mine.quests.get_mut("e").unwrap().xp = 1;
        theirs.quests.get_mut("e").unwrap().xp = 2;
        theirs.quests.get_mut("e").unwrap().author = "Anna".into();
        let (mut m, clashes) = merge(&base, &mine, &theirs);
        assert_eq!(clashes, [Clash { thing: Thing::Quest("e".into()), theirs: Some("Anna".into()) }]);
        assert_eq!(m.quests.keys().collect::<Vec<_>>(), ["a", "b", "e", "hers", "mine"]);
        assert_eq!((m.quests["a"].caps, m.quests["b"].caps, m.quests["e"].xp), (1, 2, 2));
        assert_eq!(m.folders["mine"], "novac");
        assert_eq!(m.retired.iter().collect::<Vec<_>>(), ["c", "d"]);
        take(&mut m, &mine, &clashes[0].thing);
        assert_eq!(m.quests["e"].xp, 1);
        // What is left to send is mine alone.
        assert_eq!(differ(&theirs, &m), ["a", "c", "e", "mine"].map(|i| Thing::Quest(i.into())));
    }

    #[test]
    fn one_deleted_here_and_changed_there_is_asked_about() {
        let base = book(&["a"]);
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        mine.remove("a");
        theirs.quests.get_mut("a").unwrap().caps = 3;
        assert_eq!(merge(&base, &mine, &theirs).1.len(), 1);
        let (_, c) = merge(&base, &theirs, &mine);
        assert_eq!(c[0].theirs, None);
        // The first time there is nothing in common: all of the server's comes.
        let (m, c) = merge(&Book::default(), &Book::default(), &theirs);
        assert!(m == theirs && c.is_empty());
    }
}
