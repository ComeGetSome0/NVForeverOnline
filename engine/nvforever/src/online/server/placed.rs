//! The containers the server makes at run time, kept by the database (docs/design/
//! online-server.md §26.46; §26.45's "left": a container spawned after the newest world
//! snapshot was not in the world after a crash, though the database kept its contents'
//! rows, and run-time numbers could be given again after a snapshot older than the
//! database).
//!
//! - **Which**: a reference the world made at run time (a number at or above 0xFF000000)
//!   whose base is a container: a player's body (`life`), a box an admin placed (`spawn`),
//!   one a script placed; or a terminal (a bank's an admin placed, `bank place`, §26.59:
//!   a row with no contents); or a thing a player built in its house (`building`,
//!   §26.130). Loose items (`loose`) and actors are not these.
//! - **Made and gone** ([`sweep`], each frame the world's presence or its next number
//!   changed): a new one is kept as a row of `placed` with its contents' rows, in one
//!   transaction (`nvf_store::Store::set_placed`); one deleted takes its row and its
//!   contents' rows away. An operation on its items keeps its row too, in the same
//!   transaction (`ops::Holdings::placed`), so its contents are never kept without it.
//! - **Numbers**: the database reserves the run-time numbers ahead of the world's next one
//!   ([`RESERVE`], `nvf_store::META_NEXT_REF`); at start the world numbers from above the
//!   mark and above every run-time number the database names (`Store::refs_from`), so a
//!   number is never given twice, whatever snapshot the world came from.
//! - **At start** ([`restore`], once, before the containers' rows are put on the world,
//!   `stash`): the database is the truth of these containers, the snapshot of nothing but
//!   what else they were: a row whose reference the world has is kept (undeleted if the
//!   snapshot had it deleted); one the world lacks is placed again under its number, or,
//!   that number another reference's, under a new one, its rows moved with it; a run-time
//!   container in the snapshot with no row went after the snapshot, and goes. The first
//!   start of a database of schema 7 keeps the snapshot's ones as rows instead
//!   (`nvf_store::META_PLACED_SEEDED`).
//!
//! Log: `placed: ...`.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_store::{ItemRow, PlacedRow};
use std::collections::{BTreeMap, BTreeSet};

/// How far ahead of the world's next run-time number the database reserves, and when it
/// is moved on (half of it used) [design: a database write every some thousand references
/// made; a crash skips at most this many numbers of 16 million].
pub(in crate::online) const RESERVE: u32 = 4096;

/// The world's side of the placed containers ([`restore`], [`sweep`]).
pub(in crate::online) trait PlacedWorld {
    /// The run-time containers there now (not deleted), with their contents as rows.
    fn standing(&self) -> Vec<(PlacedRow, Vec<ItemRow>)>;
    /// Reference `r`'s base and whether it is deleted, if the world has a state of it.
    fn seen(&self, r: u32) -> Option<(u32, bool)>;
    /// Make `row` stand: under its own number (`same`) if no reference has it, else under
    /// a new one. The number it stands under.
    fn place(&mut self, row: &PlacedRow, same: bool) -> Option<u32>;
    /// Reference `r` is there again (not deleted).
    fn undelete(&mut self, r: u32);
    /// Reference `r` is gone.
    fn remove(&mut self, r: u32);
    /// The world's next run-time number, and moving it to at least `next`.
    fn next(&self) -> u32;
    fn number_from(&mut self, next: u32);
}

/// What [`restore`] did, and what the database is to keep of it.
#[derive(Debug, Default, PartialEq)]
pub(in crate::online) struct Restored {
    /// Rows to keep anew (moved to a new number with their contents, or seeded), and
    /// numbers no longer kept (their contents' rows with them).
    pub put: Vec<(PlacedRow, Option<Vec<ItemRow>>)>,
    pub gone: Vec<u32>,
    /// Old number to new, for the containers' rows put on the world after.
    pub moved: BTreeMap<u32, u32>,
    /// Kept as the snapshot had them, there again after a deletion, placed again (under
    /// its number or a new one), gone (no row), kept as rows for the first time.
    pub kept: usize,
    pub undeleted: usize,
    pub placed: usize,
    pub removed: usize,
    pub seeded: usize,
}

/// The server's placed containers (module notes).
#[derive(Default)]
pub(in crate::online) struct Placed {
    /// Brought to the database's rows ([`restore`]); none is kept before.
    pub started: bool,
    /// The run-time containers the database keeps, by number.
    kept: BTreeSet<u32>,
    /// The numbers reserved below.
    reserved: u32,
    /// The world's presence serial and next number at the last [`sweep`].
    seen: Option<(u64, u32)>,
}

impl Placed {
    /// How many run-time containers are kept.
    #[cfg(test)]
    pub fn kept(&self) -> usize {
        self.kept.len()
    }

    /// Whether run-time container `r` is kept.
    pub fn is_kept(&self, r: u32) -> bool {
        self.kept.contains(&r)
    }
}

/// Bring the world's run-time containers to the database's `rows` (module notes), numbers
/// from `from` on (`Store::refs_from`). `seeded`: the rows were filled from a world before
/// (else the containers there are kept as rows; `has_rows` says which have contents' rows
/// already). Notes in `p` what is kept and reserved.
pub(in crate::online) fn restore(p: &mut Placed, w: &mut impl PlacedWorld, rows: &[PlacedRow], seeded: bool, from: u32, has_rows: impl Fn(u32) -> bool) -> Restored {
    let mut out = Restored::default();
    w.number_from(from);
    let mut standing: BTreeSet<u32> = BTreeSet::new();
    for row in rows {
        let r = row.reference;
        match w.seen(r) {
            Some((base, deleted)) if base == row.form => {
                if deleted {
                    w.undelete(r);
                    out.undeleted += 1;
                } else {
                    out.kept += 1;
                }
                standing.insert(r);
            }
            other => match w.place(row, other.is_none()) {
                Some(new) => {
                    out.placed += 1;
                    standing.insert(new);
                    if new != r {
                        out.moved.insert(r, new);
                        out.gone.push(r);
                        out.put.push((PlacedRow { reference: new, ..row.clone() }, None));
                    }
                }
                None => warn!("placed: {:#010X} (base {:#010X}) kept but cannot be placed again", r, row.form),
            },
        }
    }
    for (row, items) in w.standing() {
        if standing.contains(&row.reference) {
            continue;
        }
        if seeded {
            w.remove(row.reference);
            out.removed += 1;
        } else {
            out.seeded += 1;
            standing.insert(row.reference);
            let contents = (!has_rows(row.reference)).then_some(items);
            out.put.push((row, contents));
        }
    }
    p.kept = standing;
    p.reserved = w.next().max(from);
    p.started = true;
    p.seen = None;
    out
}

/// What a [`sweep`] found to keep.
#[derive(Debug, Default, PartialEq)]
pub(in crate::online) struct Swept {
    pub put: Vec<(PlacedRow, Option<Vec<ItemRow>>)>,
    pub gone: Vec<u32>,
    /// The numbers to reserve below, when moved on.
    pub reserve: Option<u32>,
}

/// The world's run-time containers made and gone since the last sweep, and the numbers to
/// reserve (module notes). `presence`: the world's presence serial (nothing is read when it
/// and the next number are as last time).
pub(in crate::online) fn sweep(p: &mut Placed, w: &impl PlacedWorld, presence: u64) -> Swept {
    let mut out = Swept::default();
    if !p.started {
        return out;
    }
    let next = w.next();
    if next.saturating_add(RESERVE / 2) > p.reserved {
        p.reserved = next.saturating_add(RESERVE);
        out.reserve = Some(p.reserved);
    }
    if p.seen == Some((presence, next)) {
        return out;
    }
    p.seen = Some((presence, next));
    let now = w.standing();
    let there: BTreeSet<u32> = now.iter().map(|(r, _)| r.reference).collect();
    for (row, items) in now {
        if p.kept.insert(row.reference) {
            out.put.push((row, Some(items)));
        }
    }
    let gone: Vec<u32> = p.kept.difference(&there).copied().collect();
    for r in gone {
        p.kept.remove(&r);
        out.gone.push(r);
    }
    out
}

/// The server's world as a [`PlacedWorld`].
pub(in crate::online) struct Live<'w, 'a> {
    pub world: &'w mut fnv_sim::World<'a>,
}

/// Whether run-time reference `r` of base `base` is kept: a container (or a terminal,
/// module notes), or a thing a player built in its house (`building`, §26.130: a row
/// with no contents unless it is a container), or one of a capture point (`captures`,
/// §26.294: its table).
fn container(world: &fnv_sim::World<'_>, r: FormId, base: FormId) -> bool {
    matches!(world.forms.sig(base).as_ref(), Some(b"CONT" | b"TERM")) || super::building::is_built(r.0) || super::captures::is_made(r.0)
}

/// Run-time reference `r` as a placed container's row, if it is one standing.
pub(in crate::online) fn row_of(world: &fnv_sim::World<'_>, r: FormId) -> Option<PlacedRow> {
    let s = world.peek(r).filter(|s| r.is_dynamic() && !s.deleted() && container(world, r, s.base))?;
    Some(PlacedRow { reference: r.0, form: s.base.0, cell: s.cell.map_or(0, |c| c.0), pos: s.pos, rot: s.rot })
}

impl PlacedWorld for Live<'_, '_> {
    fn standing(&self) -> Vec<(PlacedRow, Vec<ItemRow>)> {
        self.world
            .created()
            .filter(|(id, s)| !s.deleted() && container(self.world, *id, s.base))
            .map(|(id, s)| {
                let row = PlacedRow { reference: id.0, form: s.base.0, cell: s.cell.map_or(0, |c| c.0), pos: s.pos, rot: s.rot };
                (row, s.inventory.as_ref().map(crate::online::server::stash::rows_of).unwrap_or_default())
            })
            .collect()
    }

    fn seen(&self, r: u32) -> Option<(u32, bool)> {
        self.world.peek(FormId(r)).map(|s| (s.base.0, s.deleted()))
    }

    fn place(&mut self, row: &PlacedRow, same: bool) -> Option<u32> {
        let cell = (row.cell != 0).then_some(FormId(row.cell));
        let r = FormId(row.reference);
        let free = same && r.is_dynamic() && self.world.deleted_base(r).is_none();
        let made = match free.then(|| self.world.place_as(r, FormId(row.form), cell, row.pos, row.rot)) {
            Some(Ok(id)) => {
                self.world.number_created_from(id.0.saturating_add(1));
                id
            }
            _ => self.world.place(FormId(row.form), cell, row.pos, row.rot, 1).ok()?,
        };
        Some(made.0)
    }

    fn undelete(&mut self, r: u32) {
        let _ = self.world.set_deleted(FormId(r), false);
    }

    fn remove(&mut self, r: u32) {
        let _ = self.world.set_deleted(FormId(r), true);
    }

    fn next(&self) -> u32 {
        self.world.next_created()
    }

    fn number_from(&mut self, next: u32) {
        self.world.number_created_from(next);
    }
}

/// Each frame on the server, after the systems that make or take away references: the
/// placed containers made and gone kept, the numbers reserved ([`sweep`]).
pub(in crate::online) fn placed_server(chars: Res<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let chars = &*chars;
    if !persist.placed.started {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    let presence = sim.world.presence_serial();
    let out = sweep(&mut persist.placed, &Live { world: &mut sim.world }, presence);
    let Some(store) = chars.characters.store() else { return };
    if let Some(next) = out.reserve {
        store.reserve_refs(next);
    }
    if out.put.is_empty() && out.gone.is_empty() {
        return;
    }
    for (row, _) in &out.put {
        info!("placed: {} {:#010X} made at {:?}: kept with its contents", sim.name(FormId(row.form)).unwrap_or("?"), row.reference, row.pos);
    }
    for r in &out.gone {
        info!("placed: {r:#010X} gone: its row and its contents' rows go");
    }
    store.set_placed(out.put, out.gone, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: u32 = 0x0010_0001;

    /// A world of references by number: base, deleted, contents; and its next number.
    #[derive(Clone, Default)]
    struct Refs(BTreeMap<u32, (u32, bool, Vec<ItemRow>)>, u32);

    impl PlacedWorld for Refs {
        fn standing(&self) -> Vec<(PlacedRow, Vec<ItemRow>)> {
            self.0.iter().filter(|(r, (b, d, _))| **r >= 0xFF00_0000 && *b == BOX && !d).map(|(r, (b, _, i))| (PlacedRow { reference: *r, form: *b, ..Default::default() }, i.clone())).collect()
        }
        fn seen(&self, r: u32) -> Option<(u32, bool)> {
            self.0.get(&r).map(|(b, d, _)| (*b, *d))
        }
        fn place(&mut self, row: &PlacedRow, same: bool) -> Option<u32> {
            let r = if same && !self.0.contains_key(&row.reference) { row.reference } else { self.make(row.form) };
            self.0.insert(r, (row.form, false, Vec::new()));
            self.1 = self.1.max(r + 1);
            Some(r)
        }
        fn undelete(&mut self, r: u32) {
            if let Some(x) = self.0.get_mut(&r) {
                x.1 = false;
            }
        }
        fn remove(&mut self, r: u32) {
            if let Some(x) = self.0.get_mut(&r) {
                x.1 = true;
            }
        }
        fn next(&self) -> u32 {
            self.1
        }
        fn number_from(&mut self, next: u32) {
            self.1 = self.1.max(next);
        }
    }

    impl Refs {
        fn make(&mut self, base: u32) -> u32 {
            let r = self.1;
            self.1 += 1;
            self.0.insert(r, (base, false, Vec::new()));
            r
        }
    }

    fn caps(n: i32) -> ItemRow {
        ItemRow { form: 0x0F, count: n, ..Default::default() }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nvf-placed-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("server.sqlite3")
    }

    /// The server starts on `w` as its snapshot left it: the database's rows brought to
    /// it, kept as the start leaves them, and the contents' rows (renamed when moved) put
    /// on it, as `stash` does.
    fn start(path: &std::path::Path, p: &mut Placed, w: &mut Refs) -> Restored {
        let mut s = nvf_store::Store::open(path).unwrap();
        let rows = s.placed().unwrap();
        let seeded = s.meta(nvf_store::META_PLACED_SEEDED).unwrap().is_some();
        let kept = s.items_of_kind(nvf_store::OWNER_CONTAINER).unwrap();
        let from = s.refs_from().unwrap();
        let out = restore(p, w, &rows, seeded, from, |r| kept.iter().any(|(o, _)| *o == nvf_store::container_owner(r)));
        // Moved rows' contents go with them.
        let put: Vec<(PlacedRow, Option<Vec<ItemRow>>)> = out.put.iter().map(|(row, c)| (row.clone(), c.clone().or_else(|| out.moved.iter().find(|(_, n)| **n == row.reference).and_then(|(o, _)| kept.iter().find(|(name, _)| *name == nvf_store::container_owner(*o)).map(|(_, i)| i.clone()))))).collect();
        s.set_placed(&put, &out.gone, true).unwrap();
        for (name, items) in s.items_of_kind(nvf_store::OWNER_CONTAINER).unwrap() {
            let r = u32::from_str_radix(name.trim_start_matches("0x"), 16).unwrap();
            if let Some(x) = w.0.get_mut(&r) {
                x.2 = items;
            }
        }
        out
    }

    /// Keep what a sweep found, as `placed_server` does.
    fn keep(path: &std::path::Path, out: Swept) {
        let mut s = nvf_store::Store::open(path).unwrap();
        if let Some(n) = out.reserve {
            s.reserve_refs(n).unwrap();
        }
        s.set_placed(&out.put, &out.gone, false).unwrap();
    }

    /// The owner's check (§26.46): a box made with items in it, then a fall with no world
    /// snapshot since: after the restart the box and its contents are there, under its
    /// number, and no new reference takes that number or any the database names.
    #[test]
    fn a_box_made_after_the_snapshot_comes_back_with_its_items() {
        let path = temp("box");
        let mut p = Placed::default();
        // The snapshot's world: one run-time number given (a drop's).
        let mut w = Refs(BTreeMap::from([(0xFF00_0000, (0x0F, false, Vec::new()))]), 0xFF00_0001);
        let snapshot = w.clone();
        start(&path, &mut p, &mut w);
        // A box placed, swept into the database; then 25 caps put in it (an operation: its
        // rows and its placed row, as `ops` keeps them).
        let b = w.make(BOX);
        keep(&path, sweep(&mut p, &w, 1));
        w.0.get_mut(&b).unwrap().2 = vec![caps(25)];
        let row = PlacedRow { reference: b, form: BOX, ..Default::default() };
        nvf_store::Store::open(&path).unwrap().commit(&nvf_store::Operation { op: "put".into(), containers: vec![(nvf_store::container_owner(b), vec![caps(25)])], placed: vec![row.clone()], ..Default::default() }).unwrap();
        // More numbers given meanwhile (references made and gone).
        for _ in 0..10 {
            let r = w.make(0x0F);
            w.remove(r);
        }
        let given: Vec<u32> = w.0.keys().copied().collect();
        // The fall: the world is the snapshot again; the server starts.
        w = snapshot;
        let mut p = Placed::default();
        let out = start(&path, &mut p, &mut w);
        assert_eq!((out.placed, out.moved.len()), (1, 0), "{out:?}");
        assert_eq!(w.0.get(&b), Some(&(BOX, false, vec![caps(25)])), "the box and its caps, under its number");
        assert_eq!(p.kept(), 1);
        // New references take numbers no reference had before the fall.
        let n = w.make(0x0F);
        assert!(given.iter().all(|g| *g < n), "{n:#X} after {given:X?}");
    }

    /// A box gone is gone after a restart too; one whose number the snapshot gave another
    /// reference comes back under a new number with its contents; the first start of an
    /// old database keeps the snapshot's boxes.
    #[test]
    fn boxes_gone_moved_and_seeded() {
        let path = temp("moves");
        let mut p = Placed::default();
        let mut w = Refs(BTreeMap::from([(0xFF00_0001, (BOX, false, vec![caps(1)]))]), 0xFF00_0002);
        let out = start(&path, &mut p, &mut w);
        assert_eq!(out.seeded, 1, "the snapshot's box kept as a row");
        assert_eq!(nvf_store::Store::open(&path).unwrap().items_of(nvf_store::OWNER_CONTAINER, "0xFF000001").unwrap(), vec![caps(1)]);
        let a = w.make(BOX);
        let b = w.make(BOX);
        keep(&path, sweep(&mut p, &w, 1));
        nvf_store::Store::open(&path).unwrap().set_placed(&[(PlacedRow { reference: b, form: BOX, ..Default::default() }, Some(vec![caps(7)]))], &[], false).unwrap();
        // `a` goes; seen by the next sweep.
        w.remove(a);
        let s = sweep(&mut p, &w, 2);
        assert_eq!(s.gone, vec![a]);
        keep(&path, s);
        // A world of a snapshot that has `a` standing and gave `b`'s number to a drop.
        let mut w = Refs(BTreeMap::from([(0xFF00_0001, (BOX, false, Vec::new())), (a, (BOX, false, Vec::new())), (b, (0x0F, false, Vec::new()))]), b + 1);
        let mut p = Placed::default();
        let out = start(&path, &mut p, &mut w);
        assert_eq!((out.kept, out.removed, out.placed), (1, 1, 1), "{out:?}");
        let moved = out.moved[&b];
        assert!(moved > b);
        assert!(w.0[&a].1, "the box gone after the snapshot is gone");
        assert_eq!(w.0[&moved], (BOX, false, vec![caps(7)]), "under a new number, with its caps");
        let st = nvf_store::Store::open(&path).unwrap();
        assert_eq!(st.placed().unwrap().iter().map(|r| r.reference).collect::<Vec<_>>(), vec![0xFF00_0001, moved]);
        assert_eq!(st.items_of(nvf_store::OWNER_CONTAINER, &nvf_store::container_owner(b)).unwrap(), Vec::new(), "the old number's rows went with it");
    }

    /// The numbers are reserved ahead of the world's next one, in blocks.
    #[test]
    fn numbers_are_reserved_ahead() {
        let mut p = Placed::default();
        let mut w = Refs(BTreeMap::new(), 0xFF00_0000);
        restore(&mut p, &mut w, &[], true, 0xFF00_0010, |_| false);
        assert_eq!(w.next(), 0xFF00_0010);
        assert_eq!(sweep(&mut p, &w, 0).reserve, Some(0xFF00_0010 + RESERVE));
        assert_eq!(sweep(&mut p, &w, 0).reserve, None);
        w.1 += RESERVE / 2 + 1;
        assert_eq!(sweep(&mut p, &w, 0).reserve, Some(w.1 + RESERVE));
    }
}
