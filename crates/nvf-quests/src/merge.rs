//! An author's quests and the server's put together: what only one of them changed since the
//! last time both were the same (`base`) is taken from that one, what both changed is a
//! [`Clash`] for the author to settle.

use crate::folder::{Clash, Thing};
use crate::model::{Book, Npc};
use std::collections::BTreeSet;

/// Everything with a file of its own in any of `books`.
fn things(books: &[&Book]) -> BTreeSet<Thing> {
    books.iter().flat_map(|b| b.npcs.keys().cloned().map(Thing::Npc).chain(b.quests.keys().cloned().map(Thing::Quest))).collect()
}

/// `thing` is the same in both, but for who changed it, when, and its numbers.
pub fn same(a: &Book, b: &Book, thing: &Thing) -> bool {
    match thing {
        Thing::Npc(k) => match (a.npcs.get(k), b.npcs.get(k)) {
            (Some(x), Some(y)) => Npc { form: 0, ..x.clone() } == Npc { form: 0, ..y.clone() },
            (x, y) => x.is_none() && y.is_none(),
        },
        Thing::Quest(k) => match (a.quests.get(k), b.quests.get(k)) {
            (Some(x), Some(y)) => x.same_as(y) && a.folders.get(k) == b.folders.get(k),
            (x, y) => x.is_none() && y.is_none(),
        },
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
                book.npcs.insert(k.clone(), Npc { form, ..n.clone() });
            }
            // Someone's quest may still be this one's.
            None if book.quests.values().any(|q| q.giver == *k || q.receiver == *k) => {}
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
        Thing::Retired => {}
    }
}

/// `mine` and `theirs` together, and what both changed (it is as `theirs` has it until
/// [`take`]n from `mine`).
pub fn merge(base: &Book, mine: &Book, theirs: &Book) -> (Book, Vec<Clash>) {
    let mut out = theirs.clone();
    let mut clashes = Vec::new();
    // Quests before NPCs: whether one is still someone's is known then.
    let mut all: Vec<Thing> = things(&[base, mine, theirs]).into_iter().collect();
    all.sort_by_key(|t| !matches!(t, Thing::Quest(_)));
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
