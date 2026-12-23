//! The player's game's side of [`crate::online::stash`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::stash::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Stash, Trade};
use std::collections::{BTreeMap, BTreeSet};

/// A player's game, each frame (module notes).
pub fn share_containers_client(
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut menu: Option<ResMut<nvf_play::menu::ActiveMenu>>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    mut trade: Option<ResMut<nvf_play::menu::OnlineTrade>>,
    target: Option<Res<nvf_play::activate::Target>>,
) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let mut heard = std::mem::take(&mut online_state.repl.stash_in);
    // A merchant's view held while this player's barter waited (§26.226): taken now that
    // the answer settled it, before what came since.
    if !online_state.stash.barter_held.is_empty() && !trade.as_deref().is_some_and(|t| t.barter_waiting()) {
        let mut held = std::mem::take(&mut online_state.stash.barter_held);
        info!("stash: the merchant's view held for this player's barter taken ({} messages)", held.len());
        held.append(&mut heard);
        heard = held;
    }
    let Some(link) = online_state.link.as_ref() else {
        online_state.stash = Stashes::default();
        if let Some(t) = trade.as_deref_mut().filter(|t| !t.held.is_empty()) {
            t.held.clear();
        }
        return;
    };
    // What the server told of near this player (§26.65): kept even while this game has no
    // world yet (the server tells each container once, until it changes).
    let (glances, heard): (Vec<_>, Vec<_>) = heard.into_iter().partition(|(_, m)| matches!(m, Stash::Glance { .. }));
    {
        let st = &mut online_state.stash;
        for (_, m) in glances {
            let Stash::Glance { container, serial, page, pages, items } = m else { continue };
            let e = st.glance_pages.entry(container).or_insert_with(|| (serial, BTreeMap::new()));
            if e.0 != serial {
                *e = (serial, BTreeMap::new());
            }
            e.1.insert(page, items);
            if e.1.len() < pages as usize {
                continue;
            }
            let whole: Vec<(u32, i32)> = st.glance_pages.remove(&container).map(|(_, p)| p.into_values().flatten().collect()).unwrap_or_default();
            st.server_view.insert(container, whole);
            st.to_mirror.insert(container);
            st.view_dirty = true;
            st.glances += 1;
        }
        if st.view_dirty {
            if let Some(t) = trade.as_deref_mut() {
                t.held = st.server_view.clone();
                st.view_dirty = false;
            }
        }
    }
    // Only once the server was heard (its rules and world on their way).
    if !online_state.server_heard() {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    let generation = online_state.repl.generation;
    let st = &mut online_state.stash;
    // What this player's menu moved since the last known counts: before the menu
    // changes (taking all closes it in the same frame) and before a view replaces them,
    // so no move is lost.
    if let Some(ot) = trade.as_deref_mut() {
        for (serial, a) in std::mem::take(&mut ot.steal_asks) {
            st.asked_steals.push((serial, a));
            link.send_reliable(None, repl::pack_stash(&Stash::Steal { serial, victim: a.victim.0, item: a.item.0, count: a.count, put: a.put }));
        }
    }
    // The server's stream started again (online-server.md §26.251): the open container is
    // opened again below, its view and this player's last moves in it may have been lost
    // with the old one; a pocket's moves unanswered are asked again by their numbers (the
    // server answers one it has made as it did the first).
    let anew = std::mem::replace(&mut st.generation, generation) != generation;
    if anew {
        for (serial, a) in &st.asked_steals {
            link.send_reliable(None, repl::pack_stash(&Stash::Steal { serial: *serial, victim: a.victim.0, item: a.item.0, count: a.count, put: a.put }));
        }
    }
    // A pocket's moves are the server's answers ([`Stash::Stolen`]), and a barter's the
    // server's answer to the trade: known again, never told.
    if let Some(c) = st.open.filter(|_| st.barter.is_some()) {
        st.known = counts(&sim.world, c);
        st.known_units = crate::online::stash::units(&sim.world, c);
    }
    if let Some(c) = st.open.filter(|_| !st.pocket && st.barter.is_none()) {
        let now = counts(&sim.world, c);
        let units_now = crate::online::stash::units(&sim.world, c);
        let forms: BTreeSet<u32> = now.keys().chain(st.known.keys()).copied().collect();
        for f in forms {
            let d = now.get(&f).copied().unwrap_or(0) - st.known.get(&f).copied().unwrap_or(0);
            if d != 0 {
                st.moves += 1;
                let serial = super::replication::command_serial();
                let m = if d < 0 { Stash::Take { serial, container: c, item: f, count: -d } } else { Stash::Put { serial, container: c, item: f, count: d } };
                // A put is the server's move of the player's item, not its own use.
                if d > 0 {
                    chars.characters.excuse(f, d);
                }
                info!("stash: this player {} {} of {}: told the server", if d < 0 { "took" } else { "put in" }, d.abs(), sim.name(FormId(f)).unwrap_or("?"));
                // Which units (§26.200): those that left the container (a take) or came
                // into it (a put) since its units were last known.
                let rows: Vec<repl::TradeUnit> = units_now
                    .iter()
                    .map(|(k, n)| (*k, *n))
                    .chain(st.known_units.iter().filter(|(k, _)| !units_now.contains_key(k)).map(|(k, _)| (*k, 0)))
                    .filter(|(k, _)| k.0 == f)
                    .filter_map(|(k, n)| {
                        let moved = (n - st.known_units.get(&k).copied().unwrap_or(0)) * d.signum();
                        (moved > 0).then_some((k.0, moved, k.1, k.2))
                    })
                    .collect();
                if !rows.is_empty() {
                    link.send_reliable(None, repl::pack_stash(&Stash::Units { container: c, serial, units: rows }));
                }
                link.send_reliable(None, repl::pack_stash(&m));
                // Kept on top of a view older than it (§26.221).
                st.in_flight.push((serial, f, d));
                // What the server holds there as this move leaves it, until it says
                // otherwise (a glance, a view): a container closed before its answer is
                // not put back as it was (§26.65).
                if let Some(v) = st.server_view.get_mut(&c) {
                    let mut m: BTreeMap<u32, i32> = v.iter().copied().collect();
                    *m.entry(f).or_default() += d;
                    *v = told(m);
                    st.view_dirty = true;
                }
            }
        }
        st.known = now;
        st.known_units = crate::online::stash::units(&sim.world, c);
    }
    // A barter's goods are its merchant container's (§26.35).
    // Quick Loot's list on a container or a body is watched and told as an open menu is
    // (§26.65; a pocket's is never shown on a server).
    let (open, barter) = menu.as_deref().and_then(|m| m.0.as_ref()).map_or((nvf_play::quick_loot::shown_on(), None), |m| match m.mode {
        nvf_play::menu::model::Mode::Container(c) => (Some(c.0), None),
        nvf_play::menu::model::Mode::Barter(merchant) => (m.trade.as_ref().map(|t| t.stock.0), Some(merchant.0)),
        _ => (None, None),
    });
    st.pocket = menu.as_deref().and_then(|m| m.0.as_ref()).is_some_and(|m| m.steal.is_some());
    if anew || open != st.open || barter != st.barter {
        if let Some(old) = st.open.filter(|_| !anew || open != st.open) {
            link.send_reliable(None, repl::pack_stash(&Stash::Close { container: old }));
        }
        st.open = open;
        st.barter = barter;
        st.pages.clear();
        st.page_serial = None;
        st.viewed = false;
        st.in_flight.clear();
        st.view_upto = None;
        st.barter_held.clear();
        if let Some(c) = open {
            st.known = counts(&sim.world, c);
            st.known_units = crate::online::stash::units(&sim.world, c);
            match barter {
                Some(merchant) => {
                    info!("stash: barter with {}: its goods are the server's", sim.ref_name(None, merchant).unwrap_or("?"));
                    link.send_reliable(None, repl::pack_trade(&Trade::Open { merchant, stock: c }));
                }
                None => {
                    info!("stash: {} opened: its contents are the server's", sim.ref_name(None, c).unwrap_or("?"));
                    link.send_reliable(None, repl::pack_stash(&Stash::Open { container: c }));
                }
            }
        }
    }
    let mut redraw = false;
    // This player's own barter waits for its answer (§26.226): the merchant's view that
    // comes first already lacks the goods bought; put on the list now, the trade's answer
    // would find nothing to move and the player would get them only with the server's
    // whole inventory, seconds later. Held until the answer settled the trade.
    let own_barter = st.barter.is_some() && trade.as_deref().is_some_and(|t| t.barter_waiting());
    for (from, m) in heard {
        if own_barter && matches!(&m, Stash::Seen { container, .. } | Stash::Units { container, .. } | Stash::View { container, .. } if Some(*container) == st.open) {
            st.barter_held.push((from, m));
            continue;
        }
        match m {
            // Which of this player's own moves the view coming has (§26.221).
            Stash::Seen { container, serial, upto } if Some(container) == st.open => st.view_upto = Some((serial, upto)),
            Stash::Units { container, serial, units } if Some(container) == st.open => {
                // The units of the view coming (§26.200).
                if st.view_units.0 != Some(serial) {
                    st.view_units = (Some(serial), Vec::new());
                }
                st.view_units.1.extend(units);
            }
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
                // This player's own moves the server had not read when it made this view
                // (§26.221): kept on top of it, so a view older than a Take All neither
                // shows the items back nor tells them as another player's. A view with no
                // word of them (a server of before) ends them, as before.
                match st.view_upto.take() {
                    Some((s, upto)) if s == serial => st.in_flight.retain(|(m, ..)| *m > upto),
                    _ => st.in_flight.clear(),
                }
                let own: BTreeMap<u32, i32> = st.in_flight.iter().fold(BTreeMap::new(), |mut m, &(_, f, d)| {
                    *m.entry(f).or_default() += d;
                    m
                });
                if !own.is_empty() {
                    info!("stash: {} of this player's moves not in the server's view yet: kept on top of it", st.in_flight.len());
                }
                let mut seen: BTreeMap<u32, i32> = whole.iter().fold(BTreeMap::new(), |mut m, &(f, n)| {
                    *m.entry(f).or_default() += n;
                    m
                });
                for (f, d) in &own {
                    *seen.entry(*f).or_default() += d;
                }

                // A restock: told once, not as every good another player bought.
                let restock = st.restocked.remove(&container);
                if restock && st.viewed {
                    let line = format!("{} restocked", st.barter.and_then(|m| sim.ref_name(None, m)).unwrap_or("The merchant"));
                    info!("stash: {line}");
                    if let Some(c) = corner.as_deref_mut() {
                        c.push(line.into());
                    }
                }
                // What another player took while this menu was open leaves the list, and
                // the player is told once for the view (§18.1; this player's own moves are
                // known already, those still on their way are in `seen`).
                let mut gone: Vec<&str> = Vec::new();
                for (f, had) in st.known.iter().filter(|_| st.viewed && !st.pocket && !restock && !own_barter) {
                    let now = seen.get(f).copied().unwrap_or(0).max(0);
                    // A merchant's caps go and come with every trade: not told.
                    if now < *had && !(st.barter.is_some() && *f == nvf_play::menu::model::CAPS.0) {
                        let what = sim.name(FormId(*f)).unwrap_or("Something");
                        info!("stash: {what} was {} by another player ({} of {had})", if st.barter.is_some() { "bought" } else { "taken" }, had - now);
                        gone.push(what);
                    }
                }
                if let Some(first) = gone.first() {
                    let verb = if st.barter.is_some() { "bought" } else { "taken" };
                    // [design: NVForever's own words]
                    let line = match gone.len() {
                        1 => format!("{first} was {verb} by another player"),
                        n => format!("{first} and {} more were {verb} by another player", n - 1),
                    };
                    if let Some(c) = corner.as_deref_mut() {
                        c.push(line.into());
                    }
                }
                let mut inv = fnv_sim::Inventory::new();
                // A pocket's owner (and a merchant whose goods are on itself) keeps on what
                // this game drew it in.
                if let Some(mine) = sim.world.peek(FormId(container)).and_then(|s| s.inventory.as_ref()).filter(|_| st.pocket || st.barter == Some(container)) {
                    for (f, e, n) in mine.groups().filter(|g| g.1.equipped || g.1.live) {
                        inv.add_extra(f, n, e);
                    }
                }
                if st.pocket || st.barter.is_some() {
                    for (f, n) in whole.iter().filter(|(_, n)| *n > 0) {
                        inv.add(FormId(*f), *n);
                    }
                } else {
                    // A body's view keeps what it wears worn (the server's look dressed it
                    // here, `World::wear_as`): its plain stacks would undress the corpse as
                    // soon as its menu or Quick Loot opened (owner's report 2026-12-10).
                    inv = held_as(sim.world.peek(FormId(container)).and_then(|s| s.inventory.as_ref()), &whole);
                }
                // A container's or a body's view is what the server holds there (§26.65); a
                // pocket's leaves out what its owner wears, a merchant's is its trade's.
                if !st.pocket && st.barter.is_none() {
                    st.server_view.insert(container, told(seen.clone()));
                    st.view_dirty = true;
                }
                // Its units as the server holds them (§26.200), told before the pages.
                if st.view_units.0 == Some(serial) {
                    let told = std::mem::take(&mut st.view_units).1;
                    if !st.pocket {
                        // A body's worn items too (§26.201); a merchant's are its own.
                        inv = crate::online::stash::with_units_worn(&inv, &told, st.barter.is_none());
                    }
                }
                // This player's moves on their way, on top (§26.221): what it took is not
                // listed again, what it put in stays.
                if !st.pocket && st.barter.is_none() {
                    for (f, d) in &own {
                        if *d < 0 {
                            inv.remove(FormId(*f), -d);
                        } else if *d > 0 {
                            inv.add(FormId(*f), *d);
                        }
                    }
                }
                if let Ok(mine) = sim.world.inventory_mut(FormId(container)) {
                    *mine = inv;
                    st.viewed = true;
                    st.known = counts(&sim.world, container);
                    st.known_units = crate::online::stash::units(&sim.world, container);
                    redraw = true;
                    info!("stash: {} as the server has it: {} stacks", sim.ref_name(None, container).unwrap_or("?"), whole.len());
                }
            }
            Stash::Stolen { serial, how } => {
                use nvf_play::menu::model::StealAnswer;
                if how == repl::stolen::CAUGHT_BEFORE {
                    if let Some(c) = corner.as_deref_mut() {
                        c.push("They have already caught you".into());
                    }
                }
                let answer = match how {
                    repl::stolen::DONE => StealAnswer::Done,
                    repl::stolen::CAUGHT => StealAnswer::Caught,
                    _ => StealAnswer::Refused,
                };
                // What it placed is the server's move, not its own use.
                if let Some((_, a)) = st.asked_steals.iter().find(|(s, a)| *s == serial && a.put && answer == StealAnswer::Done) {
                    chars.characters.excuse(a.item.0, a.count);
                }
                if let Some(ot) = trade.as_deref_mut() {
                    ot.steal_answers.push((serial, answer));
                }
                st.asked_steals.retain(|(s, _)| *s != serial);
            }
            Stash::Refused { container, item, count, put, gone } => {
                let (p, i) = (FormId::PLAYER_REF, FormId(item));
                let n = if put { sim.world.add_item(p, i, count).map(|_| count).unwrap_or(0) } else { sim.world.remove_item(p, i, count).unwrap_or(0) };
                if !put {
                    chars.characters.excuse(item, n);
                } else if st.open == Some(container) {
                    // Never there: its leaving the list is not another player's taking.
                    if let Some(k) = st.known.get_mut(&item) {
                        *k -= count;
                    }
                }
                redraw = true;
                // The player is told why [design: NVForever's own words].
                let line = match (put, gone) {
                    (false, true) => format!("{} was taken by another player first", sim.name(i).unwrap_or("It")),
                    (false, false) => "That cannot be taken".to_string(),
                    (true, _) => "That cannot be put there".to_string(),
                };
                if let Some(c) = corner.as_deref_mut() {
                    c.push(line.into());
                }
                info!("stash: the server did not take this player's {} of {count} {} ({}): {n} {}", if put { "put" } else { "take" }, sim.name(i).unwrap_or("?"), sim.ref_name(None, container).unwrap_or("?"), if put { "back in its inventory" } else { "given back" });
            }
            _ => {}
        }
    }
    // The server's contents of what it told of, in this game's world in place of its own
    // roll (§26.65): each told now, the one under the crosshair each frame, and every one
    // this game holds a state of now and then (a cell loaded again rolls its own anew). Not
    // the open container: the server's views keep that one, and its moves are read off it.
    let now = std::time::Instant::now();
    let mut want: BTreeMap<u32, bool> = std::mem::take(&mut st.to_mirror).into_iter().map(|c| (c, true)).collect();
    if let Some(t) = target.as_deref().and_then(|t| t.0.as_ref()) {
        want.insert(t.form_id, true);
    }
    if st.mirrored_at.is_none_or(|t| now.duration_since(t) >= MIRROR_EVERY) {
        st.mirrored_at = Some(now);
        for &c in st.server_view.keys() {
            want.entry(c).or_insert(false);
        }
    }
    let mut mirrored = 0;
    for (c, make) in want {
        if Some(c) == st.open {
            continue;
        }
        if let Some(items) = st.server_view.get(&c) {
            mirrored += usize::from(mirror(&mut sim.world, c, items, make));
        }
    }
    if mirrored > 0 {
        info!("stash: {mirrored} containers or bodies here as the server holds them");
    }
    if st.view_dirty {
        if let Some(t) = trade.as_deref_mut() {
            t.held = st.server_view.clone();
            st.view_dirty = false;
        }
    }
    if redraw {
        if let Some(m) = menu.as_deref_mut().and_then(|m| m.0.as_mut()) {
            let _ = m.refresh(&mut sim.world);
        }
    }
}

/// How often a player's game holds every container it has a state of to the server's
/// contents (§26.65).
pub(super) const MIRROR_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// Container `c` in this game's world as the server told of it (`items`): its stacks with
/// extra data (worn, a condition) kept as far as the server's counts go, the rest plain.
/// `make`: give it a state if it has none (else it is left until it has). Whether it changed.
pub(super) fn mirror(world: &mut fnv_sim::World<'_>, c: u32, items: &[(u32, i32)], make: bool) -> bool {
    if !make && world.peek(FormId(c)).is_none() {
        return false;
    }
    let mut left: BTreeMap<u32, i32> = BTreeMap::new();
    for &(f, n) in items.iter().filter(|(_, n)| *n > 0) {
        *left.entry(f).or_default() += n;
    }
    let had: BTreeMap<u32, i32> = counts(world, c).into_iter().filter(|(_, n)| *n > 0).collect();
    if had == left {
        return false;
    }
    let Ok(inv) = world.inventory_mut(FormId(c)) else { return false };
    *inv = held_as(Some(inv), items);
    true
}

/// The server's `items` (form, count) as an inventory, keeping `local`'s stacks with their
/// extra data (worn, a condition, mods) as far as the server's counts go, the rest plain:
/// a body stays dressed, a weapon keeps its condition.
pub(super) fn held_as(local: Option<&fnv_sim::Inventory>, items: &[(u32, i32)]) -> fnv_sim::Inventory {
    let mut left: BTreeMap<u32, i32> = BTreeMap::new();
    for &(f, n) in items.iter().filter(|(_, n)| *n > 0) {
        *left.entry(f).or_default() += n;
    }
    let mut out = fnv_sim::Inventory::new();
    // Worn stacks first, so a count the server cut keeps what the body wears.
    let mut groups: Vec<(FormId, fnv_sim::inventory::Extra, i32)> = local.into_iter().flat_map(|i| i.groups()).collect();
    groups.sort_by_key(|g| !g.1.equipped);
    for (f, e, n) in groups {
        let w = left.entry(f.0).or_default();
        let k = n.min(*w);
        if k > 0 {
            out.add_extra(f, k, e);
            *w -= k;
        }
    }
    for (f, n) in left.into_iter().filter(|(_, n)| *n > 0) {
        out.add(FormId(f), n);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's report (2026-12-10): a body's view undressed it. What it wears stays
    /// worn while the server's counts hold it; what the server took goes, worn last.
    #[test]
    fn a_bodys_view_keeps_what_it_wears() {
        let (armour, caps) = (FormId(0x0001_5DEB), FormId(0x0F));
        let worn = fnv_sim::inventory::Extra { equipped: true, ..Default::default() };
        let mut body = fnv_sim::Inventory::new();
        body.add(armour, 1);
        body.add_extra(armour, 1, worn);
        body.add(caps, 9);
        let held = held_as(Some(&body), &[(armour.0, 1), (caps.0, 4)]);
        assert_eq!(held.groups().collect::<Vec<_>>(), vec![(caps, Default::default(), 4), (armour, worn, 1)]);
        let none = held_as(Some(&body), &[(caps.0, 4)]);
        assert!(none.equipped().is_empty(), "taken by the server: gone");
    }
}
