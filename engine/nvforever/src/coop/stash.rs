//! Shared containers on an online server (private fork, docs/design/online-server.md §18.1,
//! D10, phase P7): every container and body is one, in the server's world; whoever takes
//! an item first has it. Co-op keeps its own rule (each player loots its own copy,
//! coop-replication.md §6.4): none of this runs there.
//!
//! - **A client** with a container's menu open (not a pickpocket's) tells the server
//!   (`nvf_coop::repl::Stash::Open`), and puts the contents the server sends in place of
//!   its own game's roll ([`Stash::View`]: its menu shows the server's). Its menu moves
//!   items in its own game at once; each frame the container's counts are compared with
//!   the last known, and what went out is a `Take`, what came in a `Put`. A move the
//!   server does not take comes back as `Refused`, and the client undoes it in its
//!   player's inventory.
//! - **The server** sends a container's contents to each player that has it open, again
//!   whenever they change; takes a `Take` only when the player's actor stands within
//!   `fnv_game::remote_talk::REACH` of it and the item is still there (the first request
//!   read wins; the rest of a take is refused), and a `Put` only within reach. Each move is
//!   in the database's audit; a container a player changed is kept as rows of `items`
//!   (owner kind `container`) and put back on the world when the server starts again.
//!
//! Not yet [design]: an item's condition and mods (the view carries form and count; a
//! taken weapon is whole); locked and owned containers' rules (`crate::crime`), a menu
//! that waits for the server's contents before it lists, refilling (§18.1), players'
//! bodies (§11.1). Log: `stash: ...`.

use super::Coop;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_coop::repl::{self, Stash};
use std::collections::{BTreeMap, BTreeSet};

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Stashes {
    /// The server: who has each container open.
    watchers: BTreeMap<u32, BTreeSet<u8>>,
    serial: u32,
    /// The server: the containers kept in the database were put on its world.
    kept_put: bool,
    /// The client: the container whose menu is open, its counts as last known, and the
    /// server's view in pages (its serial).
    open: Option<u32>,
    known: BTreeMap<u32, i32>,
    pages: BTreeMap<u16, Vec<(u32, i32)>>,
    page_serial: Option<u32>,
    /// The client: the open menu lists the server's contents already (its own game's roll
    /// before the first view).
    viewed: bool,
    /// Moves sent or taken, for the log.
    pub moves: u32,
}

/// A container's counts by form, in `world`.
fn counts(world: &fnv_sim::World<'_>, c: u32) -> BTreeMap<u32, i32> {
    world.peek(FormId(c)).and_then(|s| s.inventory.as_ref()).map(|inv| inv.iter().map(|(f, n)| (f.0, n)).collect()).unwrap_or_default()
}

/// A container's database owner name.
pub(super) fn owner(c: u32) -> String {
    format!("{c:#010X}")
}

/// A container's items as rows of the database (one per inventory group).
pub(super) fn rows_of(inv: &fnv_sim::Inventory) -> Vec<nvf_store::ItemRow> {
    inv.groups().map(|(form, e, count)| nvf_store::ItemRow { form: form.0, count, condition: e.condition, owner: e.owner.map(|o| o.0), equipped: e.equipped, mods: e.mods, live: e.live }).collect()
}

/// Rows as an inventory (an emptied container's one row of form 0 is no item).
fn inventory_of(rows: &[nvf_store::ItemRow]) -> fnv_sim::Inventory {
    let mut inv = fnv_sim::Inventory::new();
    for r in rows.iter().filter(|r| r.form != 0 && r.count > 0) {
        let extra = fnv_sim::inventory::Extra { condition: r.condition, owner: r.owner.map(FormId), equipped: r.equipped, mods: r.mods, live: r.live };
        inv.add_extra(FormId(r.form), r.count, extra);
    }
    inv
}

/// Each frame (module notes).
pub fn share_containers(
    mut coop: ResMut<Coop>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut menu: Option<ResMut<nvf_play::menu::ActiveMenu>>,
    progress: Option<Res<nvf_play::coop_progress::CoopProgress>>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
) {
    let coop = &mut *coop;
    let heard = std::mem::take(&mut coop.repl.stash_in);
    let Some(link) = coop.link.as_ref() else {
        coop.stash = Stashes::default();
        return;
    };
    let Some(sim) = sim.as_deref_mut() else { return };
    if super::server() && link.is_host() {
        // The containers the database keeps, once, on the world the server plays.
        if !coop.stash.kept_put && script.as_deref().is_some_and(|s| s.rt.is_some()) {
            if let Some(kept) = coop.characters.take_kept_containers() {
                coop.stash.kept_put = true;
                let mut put = 0;
                // A run-time reference's rows hold only on the world they were kept in: the
                // snapshot (`coop::snapshot`); a new world's references of those numbers are
                // others.
                let snapshot = super::snapshot::restored();
                for (name, rows) in &kept {
                    let Some(c) = name.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()) else { continue };
                    if c >= 0xFF00_0000 && !snapshot {
                        continue;
                    }
                    if let Ok(inv) = sim.world.inventory_mut(FormId(c)) {
                        *inv = inventory_of(rows);
                        put += 1;
                    }
                }
                info!("stash: {put} of {} containers players changed are as the database keeps them", kept.len());
            }
        }
        let st = &mut coop.stash;
        st.watchers.retain(|_, ids| {
            ids.retain(|id| coop.peers.contains_key(id));
            !ids.is_empty()
        });
        let mut changed: BTreeSet<u32> = BTreeSet::new();
        // Each container's moves this frame, by character: kept with its rows in one
        // transaction (`nvf_store::Store::move_items`).
        let mut moved: BTreeMap<u32, BTreeMap<String, Vec<(u32, i32)>>> = BTreeMap::new();
        let mut views_for: Vec<(u32, u8)> = Vec::new();
        let name = |id: u8| coop.peers.get(&id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {id}"));
        for (id, m) in heard {
            // A reference no player stood near yet has no state here: made now (its
            // contents rolled, as a cell's loading would), so it can be read and reached.
            if let Stash::Open { container } | Stash::Take { container, .. } | Stash::Put { container, .. } = m {
                let _ = sim.world.get(FormId(container));
            }
            match m {
                Stash::Open { container } => {
                    if sim.world.peek(FormId(container)).and_then(|s| s.inventory.as_ref()).is_none() {
                        warn!("stash: {} opened {container:#010X}, which holds nothing here", name(id));
                        continue;
                    }
                    if let Some(s) = sim.world.peek(FormId(container)) {
                        info!("stash: {} opened {} {container:#010X} (base {}, cell {:?}, placed {}): {} stacks here", name(id), sim.ref_name(None, container).unwrap_or("?"), s.base, s.cell, sim.world.placed.get(FormId(container)).is_some(), s.inventory.as_ref().map_or(0, |i| i.len()));
                    }
                    st.watchers.entry(container).or_default().insert(id);
                    views_for.push((container, id));
                }
                Stash::Close { container } => {
                    if let Some(w) = st.watchers.get_mut(&container) {
                        w.remove(&id);
                    }
                }
                Stash::Take { container, item, count } | Stash::Put { container, item, count } if count > 0 => {
                    let put = matches!(m, Stash::Put { .. });
                    let actor = progress.as_deref().and_then(|p| p.peer_actors.get(&id).copied());
                    let reach = match (actor, script.as_deref_mut().and_then(|s| s.rt.as_mut())) {
                        (Some(a), Some(rt)) => nvf_play::script::with_world(rt, sim, |rt| rt.game.in_reach(a, FormId(container))),
                        _ => Err("no actor for the player here".into()),
                    };
                    let (c, i) = (FormId(container), FormId(item));
                    let reached = reach.is_ok();
                    let done = match reach {
                        Err(why) => {
                            warn!("stash: {} {} {count} of {} {} {c}: refused ({why})", name(id), if put { "put" } else { "took" }, sim.name(i).unwrap_or("?"), if put { "in" } else { "from" });
                            0
                        }
                        Ok(_) if put => match sim.world.add_item(c, i, count) {
                            Ok(_) => count,
                            Err(e) => {
                                warn!("stash: {} put {count} of {i} in {c}: refused ({e:?})", name(id));
                                0
                            }
                        },
                        Ok(_) => sim.world.remove_item(c, i, count).unwrap_or(0),
                    };
                    if done > 0 {
                        changed.insert(container);
                        st.moves += 1;
                        moved.entry(container).or_default().entry(name(id)).or_default().push((item, if put { -done } else { done }));
                        // The player's ledger (`characters`, no dupes).
                        coop.characters.moved(id, item, if put { -done } else { done });
                        info!("stash: {} {} {done} of {} {} {}", name(id), if put { "put" } else { "took" }, sim.name(i).unwrap_or("?"), if put { "in" } else { "from" }, sim.ref_name(None, container).unwrap_or("?"));
                        if let Some(store) = coop.characters.store() {
                            store.audit(if put { "put" } else { "take" }, &name(id), &format!("{done} of {item:#010X} {} {container:#010X}", if put { "in" } else { "from" }));
                        }
                    }
                    if done < count {
                        if !put && done == 0 {
                            info!("stash: {} took {count} of {} from {c}, gone already (another player was first): given back", name(id), sim.name(i).unwrap_or("?"));
                        }
                        // Within reach and still short: another player took it first.
                        let gone = !put && reached;
                        link.send_reliable(Some(id), repl::pack_stash(&Stash::Refused { container, item, count: count - done, put, gone }));
                    }
                }
                _ => {}
            }
        }
        for c in &changed {
            if let (Some(store), Some(inv)) = (coop.characters.store(), sim.world.peek(FormId(*c)).and_then(|s| s.inventory.as_ref())) {
                // A run-time reference's (a body's) too: its rows are put back only on the
                // world's snapshot, where it has the same number.
                let by: Vec<(String, Vec<(u32, i32)>)> = moved.remove(c).unwrap_or_default().into_iter().collect();
                store.move_items(nvf_store::OWNER_CONTAINER, &owner(*c), rows_of(inv), by);
            }
            for id in st.watchers.get(c).into_iter().flatten() {
                views_for.push((*c, *id));
            }
        }
        views_for.sort_unstable();
        views_for.dedup();
        for (c, id) in views_for {
            st.serial = st.serial.wrapping_add(1);
            let items: Vec<(u32, i32)> = counts(&sim.world, c).into_iter().collect();
            for page in repl::stash_pages(c, st.serial, &items) {
                link.send_reliable(Some(id), repl::pack_stash(&page));
            }
        }
    } else if !link.is_host() && super::characters::server_client(coop) {
        let st = &mut coop.stash;
        // What this player's menu moved since the last known counts: before the menu
        // changes (taking all closes it in the same frame) and before a view replaces them,
        // so no move is lost.
        if let Some(c) = st.open {
            let now = counts(&sim.world, c);
            let forms: BTreeSet<u32> = now.keys().chain(st.known.keys()).copied().collect();
            for f in forms {
                let d = now.get(&f).copied().unwrap_or(0) - st.known.get(&f).copied().unwrap_or(0);
                if d != 0 {
                    st.moves += 1;
                    let m = if d < 0 { Stash::Take { container: c, item: f, count: -d } } else { Stash::Put { container: c, item: f, count: d } };
                    // A put is the server's move of the player's item, not its own use.
                    if d > 0 {
                        coop.characters.excuse(f, d);
                    }
                    info!("stash: this player {} {} of {}: told the server", if d < 0 { "took" } else { "put in" }, d.abs(), sim.name(FormId(f)).unwrap_or("?"));
                    link.send_reliable(None, repl::pack_stash(&m));
                }
            }
            st.known = now;
        }
        let open = menu.as_deref().and_then(|m| m.0.as_ref()).and_then(|m| match m.mode {
            nvf_play::menu::model::Mode::Container(c) if m.steal.is_none() => Some(c.0),
            _ => None,
        });
        if open != st.open {
            if let Some(old) = st.open {
                link.send_reliable(None, repl::pack_stash(&Stash::Close { container: old }));
            }
            st.open = open;
            st.pages.clear();
            st.page_serial = None;
            st.viewed = false;
            if let Some(c) = open {
                st.known = counts(&sim.world, c);
                info!("stash: {} opened: its contents are the server's", sim.ref_name(None, c).unwrap_or("?"));
                link.send_reliable(None, repl::pack_stash(&Stash::Open { container: c }));
            }
        }
        let mut redraw = false;
        for (_, m) in heard {
            match m {
                Stash::View { container, serial, page, pages, items } if Some(container) == st.open => {
                    if st.page_serial != Some(serial) {
                        st.pages.clear();
                        st.page_serial = Some(serial);
                    }
                    st.pages.insert(page, items);
                    if st.pages.len() < pages as usize {
                        continue;
                    }
                    let whole: Vec<(u32, i32)> = std::mem::take(&mut st.pages).into_values().flatten().collect();
                    st.page_serial = None;
                    // What another player took while this menu was open leaves the list, and
                    // the player is told (§18.1; this player's own moves are known already).
                    for (f, had) in st.known.iter().filter(|_| st.viewed) {
                        let now = whole.iter().filter(|(g, _)| g == f).map(|(_, n)| *n).sum::<i32>();
                        if now < *had {
                            let line = format!("{} was taken by another player", sim.name(FormId(*f)).unwrap_or("Something"));
                            info!("stash: {line} ({} of {had})", had - now);
                            if let Some(c) = corner.as_deref_mut() {
                                c.push(line.into());
                            }
                        }
                    }
                    let mut inv = fnv_sim::Inventory::new();
                    for (f, n) in whole.iter().filter(|(_, n)| *n > 0) {
                        inv.add(FormId(*f), *n);
                    }
                    if let Ok(mine) = sim.world.inventory_mut(FormId(container)) {
                        *mine = inv;
                        st.viewed = true;
                        st.known = counts(&sim.world, container);
                        redraw = true;
                        info!("stash: {} as the server has it: {} stacks", sim.ref_name(None, container).unwrap_or("?"), whole.len());
                    }
                }
                Stash::Refused { container, item, count, put, gone } => {
                    let (p, i) = (FormId::PLAYER_REF, FormId(item));
                    let n = if put { sim.world.add_item(p, i, count).map(|_| count).unwrap_or(0) } else { sim.world.remove_item(p, i, count).unwrap_or(0) };
                    if !put {
                        coop.characters.excuse(item, n);
                    }
                    redraw = true;
                    // The player is told why [design: NVForever's own words].
                    let line = match (put, gone) {
                        (false, true) => format!("{} was taken by another player first", sim.name(i).unwrap_or("It")),
                        (false, false) => "Too far away to take that".to_string(),
                        (true, _) => "Too far away to put that there".to_string(),
                    };
                    if let Some(c) = corner.as_deref_mut() {
                        c.push(line.into());
                    }
                    info!("stash: the server did not take this player's {} of {count} {} ({}): {n} {}", if put { "put" } else { "take" }, sim.name(i).unwrap_or("?"), sim.ref_name(None, container).unwrap_or("?"), if put { "back in its inventory" } else { "given back" });
                }
                _ => {}
            }
        }
        if redraw {
            if let Some(m) = menu.as_deref_mut().and_then(|m| m.0.as_mut()) {
                let _ = m.refresh(&mut sim.world);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_containers_rows_come_back_as_its_inventory_and_an_emptied_one_is_empty() {
        let mut inv = fnv_sim::Inventory::new();
        inv.add(FormId(0x0F), 40);
        inv.add_extra(FormId(0x0E3D), 1, fnv_sim::inventory::Extra { condition: Some(0.25), ..Default::default() });
        let rows = rows_of(&inv);
        assert_eq!(inventory_of(&rows).groups().collect::<Vec<_>>(), inv.groups().collect::<Vec<_>>());
        assert!(inventory_of(&[nvf_store::ItemRow::default()]).is_empty());
        assert_eq!(owner(0x0010_4C40), "0x00104C40");
    }
}
