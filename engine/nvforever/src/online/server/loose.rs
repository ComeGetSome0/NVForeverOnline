//! What lies loose in the server's world by the players' hands, kept by the database
//! (docs/design/online-server.md §26.45; stage 4's "left": a drop's world side was kept only
//! by the world's snapshot, every 5 minutes, its character side at once).
//!
//! - **A drop** (`replication::host_loose`): the reference made, then one operation
//!   (`server::ops`) takes the units off the character and keeps the reference's row
//!   (`nvf_store::LooseRow`, lying: where, how many, its condition and mods) with the
//!   character's rows, in one transaction.
//! - **A pickup**: one operation puts the units on the character and takes the dropped
//!   reference's row away (a reference the plugins placed is kept as taken, `lies` 0), in
//!   one transaction; then the reference goes from the world.
//! - **Gone otherwise**: a dropped item cleared after its time (`respawn`, `dropped-minutes`)
//!   takes its row with it; a taken item the world puts back (`respawn`'s R2 items, an
//!   event's dungeon made anew) takes its "taken" row away.
//! - **At start** ([`restore`], once, with the containers the database keeps, `stash`): the
//!   database is the truth of these references, the snapshot only of where a drop lay
//!   since: a row lying is made to lie (its reference undeleted, or placed again under
//!   its number, or, that number taken by another reference, under a new one, its row
//!   moved to it); a row taken is made gone; a player's drop lying in the snapshot with no
//!   row was picked up after it: it goes. So a crash between a drop or a pickup and the
//!   next snapshot leaves the item in one place, not two and not none.
//! - **The first start of a database of schema 6** (no rows, its snapshot holding the
//!   players' drops): the drops lying in the world are kept as rows instead of going
//!   ([`nvf_store::META_LOOSE_SEEDED`]).
//!
//! Log: `loose: ...`.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_store::LooseRow;
use std::collections::BTreeSet;

/// A reference as [`LooseWorld`] tells it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::online) struct Seen {
    pub base: u32,
    /// There, not deleted, enabled.
    pub lies: bool,
    /// A player dropped it (the server made it for a drop).
    pub drop: bool,
}

/// The world's side of the loose references ([`restore`]).
pub(in crate::online) trait LooseWorld {
    /// Reference `r`, if the world has a state of it.
    fn seen(&self, r: u32) -> Option<Seen>;
    /// The players' drops lying now, as rows.
    fn drops(&self) -> Vec<LooseRow>;
    /// Make `row` lie: under its own number (`same`) if no reference has it, else under a
    /// new one. The number it lies under.
    fn place(&mut self, row: &LooseRow, same: bool) -> Option<u32>;
    /// Reference `r` (of `row`'s form) lies again, `row`'s count, condition and mods.
    fn lie(&mut self, r: u32, row: &LooseRow);
    /// Reference `r` is gone.
    fn remove(&mut self, r: u32);
}

/// What [`restore`] did, and what the database is to keep of it.
#[derive(Debug, Default, PartialEq)]
pub(in crate::online) struct Restored {
    /// Rows to keep anew (moved to a new number, or seeded), and rows no longer kept.
    pub put: Vec<LooseRow>,
    pub gone: Vec<u32>,
    /// Drops as the snapshot had them, made to lie (undeleted or counted again), placed
    /// again, taken references removed, drops picked up after the snapshot removed, drops
    /// kept as rows for the first time.
    pub kept: usize,
    pub lain: usize,
    pub placed: usize,
    pub taken: usize,
    pub picked: usize,
    pub seeded: usize,
}

/// Bring the world's loose references to the database's `rows` (module notes). `seeded`:
/// the rows were filled from a world before (else the drops lying are kept as rows).
pub(in crate::online) fn restore(w: &mut impl LooseWorld, rows: &[LooseRow], seeded: bool) -> Restored {
    let mut out = Restored::default();
    let mut lying: BTreeSet<u32> = BTreeSet::new();
    for row in rows {
        let r = row.reference;
        let seen = w.seen(r);
        if !row.lies {
            if seen.is_some_and(|s| s.lies && s.base == row.form) {
                w.remove(r);
                out.taken += 1;
            }
            continue;
        }
        match seen {
            Some(s) if s.base == row.form && s.drop => {
                lying.insert(r);
                if s.lies {
                    out.kept += 1;
                } else {
                    out.lain += 1;
                }
                w.lie(r, row);
            }
            other => {
                // Not there (the snapshot is older than the drop), or its number another
                // reference's.
                let same = other.is_none();
                match w.place(row, same) {
                    Some(new) => {
                        out.placed += 1;
                        lying.insert(new);
                        if new != r {
                            out.gone.push(r);
                            out.put.push(LooseRow { reference: new, ..row.clone() });
                        }
                    }
                    None => {
                        // Nowhere to make it: its row stays for the next start.
                        warn!("loose: {} of {:#010X} kept at {r:#010X} cannot be placed again", row.count, row.form);
                    }
                }
            }
        }
    }
    for d in w.drops() {
        if lying.contains(&d.reference) {
            continue;
        }
        if seeded {
            w.remove(d.reference);
            out.picked += 1;
        } else {
            out.seeded += 1;
            out.put.push(d);
        }
    }
    out
}

/// The server's world as a [`LooseWorld`].
pub(in crate::online) struct Live<'w, 'a> {
    pub world: &'w mut fnv_sim::World<'a>,
}

impl LooseWorld for Live<'_, '_> {
    fn seen(&self, r: u32) -> Option<Seen> {
        self.world.peek(FormId(r)).map(|s| Seen { base: s.base.0, lies: !s.deleted() && s.enabled(), drop: s.player_drop })
    }

    fn drops(&self) -> Vec<LooseRow> {
        self.world.changed().filter(|(id, s)| id.is_dynamic() && s.player_drop && !s.deleted() && s.enabled()).map(|(id, s)| row_of(id.0, s)).collect()
    }

    fn place(&mut self, row: &LooseRow, same: bool) -> Option<u32> {
        let cell = (row.cell != 0).then_some(FormId(row.cell));
        let r = FormId(row.reference);
        let free = same && r.is_dynamic() && self.world.deleted_base(r).is_none();
        let made = match free.then(|| self.world.place_as(r, FormId(row.form), cell, row.pos, row.rot)) {
            Some(Ok(id)) => {
                // Numbers made from now on come after it.
                self.world.number_created_from(id.0.saturating_add(1));
                id
            }
            _ => self.world.place(FormId(row.form), cell, row.pos, row.rot, row.count.max(1)).ok()?,
        };
        self.lie(made.0, row);
        Some(made.0)
    }

    fn lie(&mut self, r: u32, row: &LooseRow) {
        let _ = self.world.set_deleted(FormId(r), false);
        let _ = self.world.set_enabled(FormId(r), true);
        if let Ok(s) = self.world.get(FormId(r)) {
            s.player_drop = true;
            s.count = row.count.max(1);
            s.extra = fnv_sim::inventory::Extra { condition: row.condition, mods: row.mods, ..Default::default() };
        }
    }

    fn remove(&mut self, r: u32) {
        let _ = self.world.set_deleted(FormId(r), true);
    }
}

/// Reference `r`'s row as the world has it (lying).
pub(in crate::online) fn row_of(r: u32, s: &fnv_sim::world::RefState) -> LooseRow {
    LooseRow { reference: r, lies: true, form: s.base.0, count: s.count, condition: s.extra.condition, mods: s.extra.mods, cell: s.cell.map_or(0, |c| c.0), pos: s.pos, rot: s.rot }
}

/// A loose reference of the tests' world (`server::ops`'s tests).
#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) struct Ground {
    pub row: LooseRow,
    pub lying: bool,
    pub drop: bool,
}

#[cfg(test)]
pub(in crate::online) mod tests {
    //! [`restore`] on a world of references by number.
    use super::*;
    use std::collections::BTreeMap;

    /// A world of loose references, and the next number it gives.
    #[derive(Clone)]
    pub struct Ground(pub BTreeMap<u32, super::Ground>, pub u32);

    impl LooseWorld for Ground {
        fn seen(&self, r: u32) -> Option<Seen> {
            self.0.get(&r).map(|g| Seen { base: g.row.form, lies: g.lying, drop: g.drop })
        }
        fn drops(&self) -> Vec<LooseRow> {
            self.0.values().filter(|g| g.drop && g.lying).map(|g| g.row.clone()).collect()
        }
        fn place(&mut self, row: &LooseRow, same: bool) -> Option<u32> {
            let r = if same && !self.0.contains_key(&row.reference) { row.reference } else { self.1 };
            self.1 = self.1.max(r + 1);
            self.0.insert(r, super::Ground { row: LooseRow { reference: r, ..row.clone() }, lying: true, drop: true });
            Some(r)
        }
        fn lie(&mut self, r: u32, row: &LooseRow) {
            if let Some(g) = self.0.get_mut(&r) {
                g.lying = true;
                g.row.count = row.count;
            }
        }
        fn remove(&mut self, r: u32) {
            if let Some(g) = self.0.get_mut(&r) {
                g.lying = false;
            }
        }
    }

    fn row(r: u32, lies: bool) -> LooseRow {
        LooseRow { reference: r, lies, form: 0x0001_5169, count: 1, ..Default::default() }
    }

    fn ground(list: &[(u32, bool, bool)]) -> Ground {
        Ground(list.iter().map(|&(r, lying, drop)| (r, super::Ground { row: row(r, true), lying, drop })).collect(), 0xFF00_0100)
    }

    #[test]
    fn the_database_says_what_lies() {
        // Rows: a drop the snapshot has lying, one it has deleted, one it never saw (dropped
        // after it), one under a number another reference has; a plugin's item taken. And a
        // drop lying in the snapshot with no row (picked up after it).
        let mut w = ground(&[(0xFF00_0001, true, true), (0xFF00_0002, false, true), (0xFF00_0004, true, false), (0xFF00_0005, true, true), (0x0001_0000, true, false)]);
        let rows = [row(0xFF00_0001, true), row(0xFF00_0002, true), row(0xFF00_0003, true), row(0xFF00_0004, true), row(0x0001_0000, false)];
        let out = restore(&mut w, &rows, true);
        assert_eq!((out.kept, out.lain, out.placed, out.taken, out.picked, out.seeded), (1, 1, 2, 1, 1, 0));
        let lying: Vec<u32> = w.0.iter().filter(|(_, g)| g.lying).map(|(r, _)| *r).collect();
        assert_eq!(lying, vec![0xFF00_0001, 0xFF00_0002, 0xFF00_0003, 0xFF00_0004, 0xFF00_0100], "the plugin's 0xFF000004 stays; its drop is under a new number");
        assert_eq!(out.gone, vec![0xFF00_0004]);
        assert_eq!(out.put, vec![row(0xFF00_0100, true)]);
    }

    #[test]
    fn a_first_start_keeps_the_snapshots_drops() {
        let mut w = ground(&[(0xFF00_0001, true, true), (0xFF00_0002, false, true)]);
        let out = restore(&mut w, &[], false);
        assert_eq!((out.seeded, out.picked), (1, 0));
        assert_eq!(out.put, vec![row(0xFF00_0001, true)]);
        assert!(w.0[&0xFF00_0001].lying);
    }
}
