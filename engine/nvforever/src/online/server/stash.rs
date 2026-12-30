//! The server's side of [`crate::online::stash`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::stash::*;
use crate::online::server::ops::{Command, Holder, Holdings, Key, Live, Outcome, State};
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::online::ops::Plan;
use fnv_sim::FormId;
use nvf_net::repl::{self, Stash, Trade};
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};

/// What `c` shows a player: a living actor's pocket lists nothing it wears, and one that
/// keeps what it has (`Game::keeps_things`) nothing at all.
pub(super) fn shown(sim: &nvf_play::sim::SimState, rt: Option<&nvf_play::script::Runtime>, c: u32) -> BTreeMap<u32, i32> {
    if rt.is_some_and(|rt| rt.game.keeps_things(FormId(c))) {
        return BTreeMap::new();
    }
    if !rt.is_some_and(|rt| alive(sim, rt, c)) || rt.is_some_and(|rt| rt.game.is_teammate(FormId(c))) {
        return counts(&sim.world, c);
    }
    let mut out = BTreeMap::new();
    for (f, e, n) in sim.world.peek(FormId(c)).and_then(|s| s.inventory.as_ref()).into_iter().flat_map(|i| i.groups()) {
        if !e.equipped && !e.live {
            *out.entry(f.0).or_default() += n;
        }
    }
    out
}

/// Whether `c` is a living actor (an NPC, a creature, a player's stand-in).
pub(super) fn alive(sim: &nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, c: u32) -> bool {
    let base = sim.world.peek(FormId(c)).map(|s| s.base).or_else(|| sim.base_of(c));
    (rt.game.is_online_actor(FormId(c)) || base.and_then(|b| sim.forms.sig(b)).is_some_and(|s| matches!(&s, b"NPC_" | b"CREA"))) && !rt.game.is_dead(FormId(c))
}

/// Whether the server holds container `c` locked (a lock no player opened here).
pub(super) fn locked(sim: &nvf_play::sim::SimState, c: u32) -> bool {
    sim.world.lock_of(FormId(c)).is_some_and(|l| l.locked)
}

/// Whether container `c` is shut to player `s`: locked here, and no capture point's chest
/// that is open to it (`captures`, §26.300).
pub(super) fn shut(sim: &nvf_play::sim::SimState, c: u32, s: Option<SessionId>) -> bool {
    locked(sim, c) && !s.is_some_and(|s| super::captures::open_to(c, s))
}

/// The vault account player `session` (its own `own`) uses at vault container `c`: its
/// faction's when a banker opened that one for it (§26.135), else its own. Refused when it
/// is of that faction no more, or, taking out (`take`), when its rank does not take out.
pub(super) fn faction_vault(st: &Stashes, factions: &super::factions::Factions, session: SessionId, c: u32, own: u32, take: bool) -> Result<u32, String> {
    let Some(&f) = st.faction_vaults.get(&(session, c)) else { return Ok(own) };
    match factions.mine(own) {
        Some(m) if m.id == f && (m.may_take || !take) => Ok(super::server::factions::vault_account(f)),
        Some(m) if m.id == f => Err(format!("a {} of {} does not take out of its vault", super::server::factions::rank_name(m.rank), m.name)),
        _ => Err("not of that faction now".to_string()),
    }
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
pub(super) fn inventory_of(rows: &[nvf_store::ItemRow]) -> fnv_sim::Inventory {
    let mut inv = fnv_sim::Inventory::new();
    for r in rows.iter().filter(|r| r.form != 0 && r.count > 0) {
        let extra = fnv_sim::inventory::Extra { condition: r.condition, owner: r.owner.map(FormId), equipped: r.equipped, mods: r.mods, live: r.live };
        inv.add_extra(FormId(r.form), r.count, extra);
    }
    inv
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn share_containers_server(
    mut online_state: ResMut<OnlineState>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut scripts: Option<NonSendMut<super::scripting::Scripts>>,
    factions: Res<super::factions::Factions>,
) {
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref() else {
        online_state.stash = Stashes::default();
        return;
    };
    // A world loading: the players' moves wait in their queue (taken only once there is a
    // world to make them on).
    let Some(sim) = sim.as_deref_mut() else { return };
    let heard = std::mem::take(&mut online_state.repl.stash_in);
    // The containers the database keeps, once, on the world the server plays.
    if !online_state.stash.kept_put && script.as_deref().is_some_and(|s| s.rt.is_some()) {
        if chars.characters.store().is_none() {
            online_state.stash.kept_put = true;
        }
        if let Some(mut kept) = chars.characters.take_kept_containers() {
            online_state.stash.kept_put = true;
            let mut put = 0;
            // Set before the kept resets are made again below (`respawn`, §26.229).
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                rt.game.refill_containers = super::respawn::containers_all();
            }
            // Before the facts, which are newer: a plugin made anew with other FormIDs left
            // its old references' states on its new ones (§26.236).
            if super::snapshot::restored() {
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let moved = nvf_play::script::with_world(rt, sim, |rt| rt.game.world.drop_moved_states());
                    if !moved.is_empty() {
                        info!("snapshot: {} placed references are not the ones it kept (a plugin changed since): as placed again, {} to {}", moved.len(), moved[0], moved[moved.len() - 1]);
                    }
                }
            }
            // The world's facts after its snapshot first (§26.54): who died, what opened, what
            // was reset, and its clock, on the snapshot's world, before any row.
            if let Some((facts, days)) = chars.characters.take_kept_facts() {
                use super::server::revisions;
                let rev = revisions::restored_rev();
                match script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    Some(rt) if super::snapshot::restored() => {
                        let a = nvf_play::script::with_world(rt, sim, |rt| revisions::apply(&mut revisions::Live { game: &mut rt.game }, &facts, rev, days));
                        info!(
                            "revisions: the world is snapshot revision {rev}; {} facts kept after it put back ({} died, {} locks opened, {} clocks, {} reset, {} doors, {} quest stages, {} quests' flags, {} quest variables{}){}; this run's revision {}",
                            a.newer,
                            a.killed,
                            a.unlocked,
                            a.clocks,
                            a.reset,
                            a.doors,
                            a.stages,
                            a.quests,
                            a.vars,
                            if a.unknown > 0 { format!(", {} not known to this build", a.unknown) } else { String::new() },
                            if a.hours > 0.0 { format!("; its clock moved on {:.2} h to the days kept with the characters", a.hours) } else { String::new() },
                            revisions::current()
                        );
                    }
                    _ => info!("revisions: a new world (no snapshot restored): the {} facts kept are not put on it; this run's revision {}", facts.len(), revisions::current()),
                }
            }
            // The containers the server made at run time first (§26.46): there, under their
            // numbers (or new ones, their rows moved with them), and the numbers given from
            // now on above every one the database names.
            if let Some((rows, seeded, from)) = chars.characters.take_kept_placed() {
                use super::server::placed;
                let names: BTreeSet<String> = kept.iter().map(|(n, _)| n.clone()).collect();
                let out = placed::restore(&mut persist.placed, &mut placed::Live { world: &mut sim.world }, &rows, seeded, from, |r| names.contains(&owner(r)));
                let mut keep = out.put;
                for (old, new) in &out.moved {
                    // A bank's terminal under its new number (§26.59).
                    if chars.characters.banks.placed.remove(old) {
                        chars.characters.banks.placed.insert(*new);
                        chars.characters.banks.rev += 1;
                        if let Some(store) = chars.characters.store() {
                            store.set_meta(super::server::bank::META_TERMINALS, chars.characters.banks.placed_meta());
                        }
                    }
                    // A thing a player built under its new number (§26.130).
                    if super::server::building::renumber(*old, *new) {
                        if let Some(store) = chars.characters.store() {
                            store.set_meta(super::server::building::META_BUILT, super::server::building::meta());
                        }
                    }
                    // One of a capture point's under its new number (§26.294).
                    if super::server::captures::renumber(*old, *new) {
                        if let Some(store) = chars.characters.store() {
                            store.set_meta(super::server::captures::META_MADE, super::server::captures::meta());
                        }
                    }
                    // A bank's vault under its new number (§26.83).
                    if let Some(b) = chars.characters.banks.placed_vaults.remove(old) {
                        chars.characters.banks.placed_vaults.insert(*new, b);
                        if let Some(store) = chars.characters.store() {
                            store.set_meta(super::server::bank::META_VAULTS, chars.characters.banks.vaults_meta());
                        }
                    }
                    // A banker under its new number (§26.105).
                    if let Some(b) = chars.characters.banks.placed_bankers.remove(old) {
                        chars.characters.banks.placed_bankers.insert(*new, b);
                        chars.characters.banks.rev += 1;
                        if let Some(store) = chars.characters.store() {
                            store.set_meta(super::server::bank::META_BANKERS, chars.characters.banks.bankers_meta());
                        }
                    }
                    if let Some(e) = kept.iter_mut().find(|(n, _)| *n == owner(*old)) {
                        e.0 = owner(*new);
                        if let Some(k) = keep.iter_mut().find(|(r, _)| r.reference == *new) {
                            k.1 = Some(e.1.clone());
                        }
                    }
                }
                info!(
                    "placed: {} rows kept: {} stand as the snapshot had them, {} there again, {} placed again ({} under a new number), {} gone after the snapshot gone{}; new run-time numbers from {:#010X}",
                    rows.len(),
                    out.kept,
                    out.undeleted,
                    out.placed,
                    out.moved.len(),
                    out.removed,
                    if seeded { String::new() } else { format!(", {} of the snapshot kept as rows for the first time", out.seeded) },
                    sim.world.next_created()
                );
                if let Some(store) = chars.characters.store() {
                    store.set_placed(keep, out.gone, true);
                }
            }
            // A run-time reference's rows hold only on the world they were kept in: a
            // placed container's (above) always; another's (an actor's) only on the
            // snapshot (`online::snapshot`): a new world's references of those numbers are
            // others. Rows of a number no container has now (an older box's, its number
            // given again before §26.46) are kept in the database, not put anywhere.
            let snapshot = super::snapshot::restored();
            let mut orphans: Vec<&str> = Vec::new();
            for (name, rows) in &kept {
                let Some(c) = name.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()) else { continue };
                let run_time = FormId(c).is_dynamic();
                let holds = !run_time || persist.placed.is_kept(c) || (snapshot && sim.world.peek(FormId(c)).is_some_and(|s| sim.world.forms.sig(s.base) != Some(*b"CONT")));
                if !holds {
                    orphans.push(name);
                    continue;
                }
                if let Ok(inv) = sim.world.inventory_mut(FormId(c)) {
                    *inv = inventory_of(rows);
                    put += 1;
                } else if run_time {
                    orphans.push(name);
                }
            }
            // One a player changed whose clock does not run (changed before §26.229, or its
            // clock lost with the snapshot it was not in yet) starts it now, else it would
            // stay as it was left for good.
            if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                let refs: Vec<FormId> = kept.iter().filter_map(|(n, _)| n.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok())).map(FormId).collect();
                let started = nvf_play::script::with_world(rt, sim, |rt| {
                    let game = &mut rt.game;
                    refs.into_iter().filter(|&r| game.container_refills(r) && game.world.start_respawn_clock(r, fnv_sim::respawn_clocks::ClockKind::Opened)).count()
                });
                if started > 0 {
                    info!("respawn: {started} containers players changed had no clock running: started now");
                }
            }
            info!("stash: {put} of {} containers players changed are as the database keeps them", kept.len());
            online_state.stash.orphans = orphans.iter().map(|n| n.to_string()).collect();
            if !orphans.is_empty() {
                warn!("stash: {} containers' rows name a run-time number no container has now (kept in the database, not used): {}", orphans.len(), orphans.join(" "));
            }
            // The mines players had put down are not kept (§26.306).
            let mines = nvf_play::mines::clear_laid(sim);
            if mines > 0 {
                info!("mines: {mines} put down by players before the restart taken away");
            }
            // And the loose references the players' hands changed (§26.45).
            if let Some((rows, seeded)) = chars.characters.take_kept_loose() {
                let out = super::server::loose::restore(&mut super::server::loose::Live { world: &mut sim.world }, &rows, seeded);
                info!(
                    "loose: {} rows kept: {} drops lie as the snapshot had them, {} lie again, {} placed again ({} under a new number), {} taken items gone, {} drops picked up after the snapshot gone{}",
                    rows.len(),
                    out.kept,
                    out.lain,
                    out.placed,
                    out.gone.len(),
                    out.taken,
                    out.picked,
                    if seeded { String::new() } else { format!(", {} drops of the snapshot kept as rows for the first time", out.seeded) }
                );
                if let Some(store) = chars.characters.store() {
                    store.set_loose(out.put, out.gone, true);
                }
            }
        }
    }
    let st = &mut online_state.stash;
    st.watchers.retain(|_, ids| {
        ids.retain(|s| sessions.live(*s));
        !ids.is_empty()
    });
    let mut changed: BTreeSet<u32> = BTreeSet::new();
    let mut views_for: Vec<(u32, SessionId)> = Vec::new();
    let name = |id: nvf_net::sessions::SessionId| online_state.peers.of(id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {}", id.slot()));
    for (id, m) in heard {
        // A reference no player stood near yet has no state here: made now (its
        // contents rolled, as a cell's loading would), so it can be read and reached.
        if let Stash::Open { container } | Stash::Take { container, .. } | Stash::Put { container, .. } = m {
            let _ = sim.world.get(FormId(container));
        }
        match m {
            Stash::Open { container } => {
                // Another player's pockets are nobody's to look in.
                if script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_online_actor(FormId(container))) {
                    warn!("stash: {} would look in another player's pockets ({container:#010X}): refused", name(id));
                    continue;
                }
                if sim.world.peek(FormId(container)).and_then(|s| s.inventory.as_ref()).is_none() {
                    warn!("stash: {} opened {container:#010X}, which holds nothing here", name(id));
                    continue;
                }
                // One the server holds locked is not shown (§26.20): its lock was not
                // opened here (`checks::unlock`).
                if shut(sim, container, sessions.if_live(id)) {
                    warn!("stash: {} opened {} {container:#010X}, locked here: not shown", name(id), sim.ref_name(None, container).unwrap_or("?"));
                    srepl.stream.resend(id, container);
                    continue;
                }
                if let Some(s) = sim.world.peek(FormId(container)) {
                    info!("stash: {} opened {} {container:#010X} (base {}, cell {:?}, placed {}): {} stacks here", name(id), sim.ref_name(None, container).unwrap_or("?"), s.base, s.cell, sim.world.placed.get(FormId(container)).is_some(), s.inventory.as_ref().map_or(0, |i| i.len()));
                }
                let Some(session) = sessions.if_live(id) else { continue };
                // A bank's vault (§26.83): the player's own, once its character is here.
                if let Some(bank) = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| vault_of(&sim.world, rt, &chars.characters.banks, container)) {
                    let Some(own) = chars.characters.public_of(session) else {
                        warn!("stash: {} opened the vault {bank} before its character came: not shown", name(id));
                        continue;
                    };
                    // Its faction's, when a banker opened that one (§26.135) and it is of it still.
                    let account = match faction_vault(st, &factions, session, container, own, false) {
                        Ok(a) => a,
                        Err(why) => {
                            warn!("stash: {} opened its faction's vault at {bank}: {why}: not shown", name(id));
                            st.faction_vaults.remove(&(session, container));
                            continue;
                        }
                    };
                    let b = chars.characters.banks.bank_no(&bank);
                    let held = chars.characters.banks.vault(account, b).map_or(0, |i| i.len());
                    info!("stash: {} opens {} vault at {bank} ({container:#010X}): {held} stacks", name(id), if account == own { "its" } else { "its faction's" });
                    st.vaults.insert(container, b);
                }
                st.watchers.entry(container).or_default().insert(session);
                views_for.push((container, session));
            }
            Stash::Close { container } => {
                if let (Some(w), Some(session)) = (st.watchers.get_mut(&container), sessions.if_live(id)) {
                    w.remove(&session);
                }
                // A faction's vault is the faction's only while it is open (§26.135).
                if let Some(session) = sessions.if_live(id) {
                    st.faction_vaults.remove(&(session, container));
                }
            }
            Stash::Units { serial, units, .. } => {
                if let Some(session) = sessions.if_live(id) {
                    // A few a player at most: its moves' units come just before them.
                    if st.named.keys().filter(|(s, _)| *s == session).count() >= 16 {
                        st.named.retain(|(s, _), _| *s != session);
                    }
                    st.named.insert((session, serial), units);
                }
            }
            Stash::Take { serial, container, item, count } | Stash::Put { serial, container, item, count } if count > 0 => {
                let put = matches!(m, Stash::Put { .. });
                // The command's own number (§26.46): heard again, answered as the first
                // (its refusal again, or nothing) and not checked or made again.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "stash", serial });
                // Each view after this says it has this move (§26.221), made or refused.
                if let Some(k) = key {
                    let seen = st.moves_seen.entry(k.session).or_default();
                    *seen = (*seen).max(serial);
                }
                if let Some(again) = persist.ops.replay(key) {
                    if let Some(r) = again {
                        link.send_to(id, r);
                    }
                    continue;
                }
                let actor = online_state.peers.stand_in(id);
                // The reach read from the server's world itself, not lent to the scripts
                // (stage 5: the same rule, `fnv_game::online_fns::in_reach_of`).
                let reach = match (actor, script.as_deref().and_then(|s| s.rt.as_ref())) {
                    (Some(a), Some(_)) => fnv_game::online_fns::in_reach_of(&sim.world, a, FormId(container)),
                    _ => Err("no actor for the player here".into()),
                };
                // A vault a banker opened (§26.105): within reach of the banker will do.
                let reach = match (reach, actor, key.and_then(|k| st.by_banker.get(&(k.session, container)))) {
                    (Err(_), Some(a), Some(&banker)) => fnv_game::online_fns::in_reach_of(&sim.world, a, FormId(banker)).map_err(|e| format!("the banker: {e}")),
                    (r, ..) => r,
                };
                let (c, i) = (FormId(container), FormId(item));
                // A living actor's things are stolen, not taken (module notes); a
                // companion's are the players'.
                let reach = match script.as_deref().and_then(|s| s.rt.as_ref()) {
                    Some(rt) if reach.is_ok() && alive(sim, rt, container) && !rt.game.is_teammate(FormId(container)) => Err("a living actor's".to_string()),
                    // Nor does anything go in: nobody could take it out again.
                    Some(rt) if rt.game.keeps_things(FormId(container)) => Err("it keeps what it has".to_string()),
                    _ => reach,
                };
                // A capture point's chest (§26.293): the faction's that holds the point, and
                // nobody's while nobody does; theirs too only while it is open (§26.300).
                let reach = match (reach.is_ok(), super::captures::chest(container)) {
                    (true, Some((holder, point))) => {
                        let own = sessions.if_live(id).and_then(|s| chars.characters.public_of(s)).and_then(|own| factions.member_of(own)).map(|f| f.0);
                        let why = match holder {
                            None => Some("capture.chest-nobodys"),
                            h if own != h => Some("capture.chest-theirs"),
                            _ if shut(sim, container, sessions.if_live(id)) => Some("capture.chest-shut"),
                            _ => None,
                        };
                        match why {
                            Some(key) => {
                                let l = online_state.langs.get(&id).map_or(super::server::lang::ENGLISH, String::as_str);
                                link.send_to(id, repl::pack_notice(&super::server::lang::text(l, key, &[("name", &point)])));
                                Err(format!("a capture point's chest: {key}"))
                            }
                            None => reach,
                        }
                    }
                    // Locked here: its lock was not opened (§26.20).
                    _ => reach.and_then(|d| if locked(sim, container) { Err("locked here".to_string()) } else { Ok(d) }),
                };
                // The scripts' `can_take` hook (§26.63): a script may keep an item in.
                let reach = match (put, reach.is_ok(), sessions.if_live(id), scripts.as_deref_mut().filter(|s| s.hooks("can_take")), script.as_deref().and_then(|s| s.rt.as_ref())) {
                    (false, true, Some(session), Some(sc), Some(rt)) => {
                        let ed = |f: u32| rt.game.data.edid_of.get(&FormId(f)).cloned().unwrap_or_else(|| format!("{f:08X}"));
                        let item_ed = ed(item);
                        match sc.hook(&nvf_lua::Hook::CanTake { who: super::scripting::who_in(&online_state.peers, &sessions, session), container: ed(container), item: item_ed }) {
                            Some(nvf_lua::Answer::Allow(Err(why))) => Err(why),
                            _ => reach,
                        }
                    }
                    _ => reach,
                };
                // A player's house (§26.104): only its owner takes out of its containers
                // (its guests put in), unless the houses' rules let them.
                let reach = match (put, reach.is_ok(), sessions.if_live(id)) {
                    (false, true, Some(session)) if super::housing::take_rule(sim.world.peek(c).map(|s| s.cell).or_else(|| sim.world.placed.get(c).map(|p| p.cell)).flatten(), session) == Some(false) => {
                        let l = online_state.langs.get(&id).map_or(super::server::lang::ENGLISH, String::as_str);
                        link.send_to(id, repl::pack_notice(&super::server::lang::text(l, "house.no-take", &[])));
                        Err("another's house: only its owner takes here".to_string())
                    }
                    _ => reach,
                };
                // A bank's vault (§26.83): the player's own at that bank, and what it takes.
                let vault = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| vault_of(&sim.world, rt, &chars.characters.banks, container));
                let mut there = Holder::Container(c);
                let mut reach = reach.map(|_| ());
                if let Some(bank) = &vault {
                    let account = match sessions.if_live(id).and_then(|s| Some((s, chars.characters.public_of(s)?))) {
                        None => Err("no character for the player here".to_string()),
                        // Its faction's (§26.135): any member puts in, the ranks of
                        // `treasury-withdraw` take out.
                        Some((session, own)) => faction_vault(st, &factions, session, container, own, !put),
                    };
                    let at_faction = sessions.if_live(id).is_some_and(|s| st.faction_vaults.contains_key(&(s, container)));
                    if let (Err(why), true, false) = (&account, at_faction, put) {
                        let l = online_state.langs.get(&id).map_or(super::server::lang::ENGLISH, String::as_str);
                        let who = super::server::factions::withdrawers(super::server::factions::settings().withdraw_rank);
                        link.send_to(id, repl::pack_notice(&super::server::lang::text(l, "bank.faction-vault-no-take", &[("who", &who)])));
                        info!("stash: {} at its faction's vault: {why}", name(id));
                    }
                    match account {
                        Err(why) => reach = Err(why),
                        Ok(account) => {
                            let b = chars.characters.banks.bank_no(bank);
                            st.vaults.insert(container, b);
                            there = Holder::Vault(account, b);
                            if put && reach.is_ok() {
                                let settings = super::server::bank::settings();
                                let quest = sim.world.is_quest_item(i);
                                let weight_of = |f: u32| sim.forms.item(FormId(f)).and_then(|x| x.weight).unwrap_or(0.0).max(0.0);
                                let empty = fnv_sim::Inventory::new();
                                let inv = chars.characters.banks.vault(account, b).unwrap_or(&empty);
                                if let Some(text) = super::server::bank::vault_refusal(inv, item, count, quest, weight_of, &settings) {
                                    let l = online_state.langs.get(&id).map_or(super::server::lang::ENGLISH, String::as_str);
                                    let words = super::server::lang::text(l, text, &[("stacks", &settings.vault_stacks), ("weight", &settings.vault_weight)]);
                                    link.send_to(id, repl::pack_notice(&words));
                                    reach = Err(text.to_string());
                                }
                            }
                        }
                    }
                }
                let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, &sessions) };
                // The units the player's game named for this move (§26.200).
                let rows: Vec<(u8, Option<f32>, i32)> = key.and_then(|k| st.named.remove(&(k.session, serial))).unwrap_or_default().into_iter().filter(|u| u.0 == item && u.1 > 0).map(|(_, n, c, mods)| (mods, repl::condition_of_unit(c), n)).collect();
                let (done, reply, why) = stash_move_units(&mut persist.ops, &mut live, key, &name(id), (id, put), (there, container, item, count), reach, &rows);
                if !why.is_empty() {
                    warn!("stash: {} {} {count} of {} {} {c}: refused ({why})", name(id), if put { "put" } else { "took" }, sim.name(i).unwrap_or("?"), if put { "in" } else { "from" });
                }
                // What it showed moved and did not: its open list is told as it is, else it
                // keeps the refused item in it until it is opened again.
                if done < count {
                    if let Some(session) = sessions.if_live(id) {
                        views_for.push((container, session));
                    }
                }
                if done > 0 && vault.is_some() {
                    changed.insert(container);
                    st.moves += 1;
                    info!("stash: {} {} {done} of {} {} its vault at {}", name(id), if put { "put" } else { "took" }, sim.name(i).unwrap_or("?"), if put { "in" } else { "from" }, vault.as_deref().unwrap_or("?"));
                } else if done > 0 {
                    changed.insert(container);
                    st.moves += 1;
                    // A placed container that comes back starts its clock (`respawn`, §26.28,
                    // §26.229: without the Respawns flag too).
                    let started = script.as_deref_mut().and_then(|s| s.rt.as_mut()).is_some_and(|rt| nvf_play::script::with_world(rt, sim, |rt| rt.game.container_refills(c) && rt.game.world.start_respawn_clock(c, fnv_sim::respawn_clocks::ClockKind::Opened)));
                    if started {
                        info!("respawn: {} {c} was changed: its clock starts", sim.ref_name(None, container).unwrap_or("?"));
                    }
                    // Out of what another owns: a theft by the game's rules (§26.20). An
                    // actor's inventory (a body searched) is not owned through its cell.
                    let actor_inv = sim.world.placed.get(c).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE")) || container >= 0xFF00_0000;
                    if !put && !actor_inv {
                        chars.characters.crime(id, super::characters::Crime::TookFrom { container: c, item: i, count: done });
                    }
                    info!("stash: {} {} {done} of {} {} {}", name(id), if put { "put" } else { "took" }, sim.name(i).unwrap_or("?"), if put { "in" } else { "from" }, sim.ref_name(None, container).unwrap_or("?"));
                }
                if done < count && !put && done == 0 && why.is_empty() {
                    info!("stash: {} took {count} of {} from {c}, gone already (another player was first): given back", name(id), sim.name(i).unwrap_or("?"));
                }
                if let Some(r) = reply {
                    link.send_to(id, r);
                }
            }
            Stash::Steal { serial, victim, item, count, put } => {
                let actor = online_state.peers.stand_in(id);
                let sneaks = online_state.peers.of(id).and_then(|p| p.samples.back()).is_some_and(|(_, s)| s.has(nvf_net::net::flag::SNEAKING));
                let who = sessions.if_live(id).and_then(|s| sessions.name(s)).map_or_else(|| name(id), str::to_string);
                let (v, i) = (FormId(victim), FormId(item));
                // The steal's own number (its serial): heard again, answered as the first,
                // never rolled or made again.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "steal", serial });
                if let Some(e) = key.and_then(|k| persist.ops.seen(&k)) {
                    info!("stash: {}'s steal #{serial} heard again: {:?}", name(id), e.state);
                    if let (State::Saved | State::Refused(_), Some(r)) = (&e.state, &e.reply) {
                        link.send_to(id, r.clone());
                    }
                    continue;
                }
                let mut how = repl::stolen::REFUSED;
                let mut why = String::new();
                // Answered once saved (`server::ops`): a steal that came off.
                let mut answered = false;
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let held = super::characters::held_by(&chars.characters, online_state.peers.stand_in(id), &sim.world, id, item).unwrap_or(0);
                    let there = shown(sim, Some(rt), victim).get(&item).copied().unwrap_or(0);
                    why = match actor {
                        None => "no actor for the player here".into(),
                        Some(_) if !sneaks => "not sneaking".into(),
                        Some(_) if count <= 0 || count > if put { held } else { there } => format!("{count} of it, {} there", if put { held } else { there }),
                        Some(_) if st.caught.contains(&(victim, who.clone())) => {
                            how = repl::stolen::CAUGHT_BEFORE;
                            "caught before".into()
                        }
                        Some(a) => match nvf_play::script::with_world(rt, sim, |rt| (rt.game.in_reach(a, v), rt.game.pickpocket_refusal_by(v, a))) {
                            (Err(e), _) => e,
                            (_, Some(fnv_game::pickpocket::Refusal::NotAllowed)) => "it may not be pickpocketed".into(),
                            // One that caught another player is wary of everyone as the
                            // game's own flag has it; here each player is caught alone.
                            _ => String::new(),
                        },
                    };
                    if let (Some(a), true) = (actor, why.is_empty()) {
                        let worth = f64::from(sim.forms.item(i).and_then(|x| x.value).unwrap_or(0).max(0)) * f64::from(count);
                        let weight = f64::from(sim.forms.item(i).and_then(|x| x.weight).unwrap_or(0.0).max(0.0)) * f64::from(count);
                        match super::characters::pocket_chance(&chars.characters, id, Some(a), rt, sim, v, worth, weight) {
                            Err(e) => why = e,
                            Ok(chance) => {

                                let dice = st.dice.get_or_insert_with(|| fnv_combat::rng::SplitMix(nvf_net::net::new_token()));
                                let roll = (dice.next_f32() * 100.0) as i32;
                                let unseen = roll < chance;
                                info!("stash: {} {} {count} of {} {} {v}'s pocket: {roll} against {chance}: {}", name(id), if put { "places" } else { "steals" }, sim.name(i).unwrap_or("?"), if put { "in" } else { "from" }, if unseen { "unnoticed" } else { "caught" });
                                if unseen {
                                    // An operation: the whole count or nothing, both sides.
                                    let (player, pocket) = (Holder::Player(id), Holder::Container(v));
                                    let (from, to) = if put { (player, pocket) } else { (pocket, player) };
                                    let mut plan = Plan::new();
                                    plan.moving(from, to, &std::collections::BTreeMap::from([(item, i64::from(count))]));
                                    let detail = format!("{count} of {item:#010X}, {victim:#010X}: {roll} against {chance}");
                                    let reply = repl::pack_stash(&Stash::Stolen { serial, how: repl::stolen::DONE });
                                    let cmd = Command::new(if put { "plant" } else { "steal" }, &name(id), detail, plan).keyed(key).reply(reply);
                                    let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, &sessions) };
                                    match persist.ops.execute(&mut live, cmd) {
                                        Outcome::Done(_) => {
                                            how = repl::stolen::DONE;
                                            answered = key.is_some();
                                            if !put {
                                                chars.characters.stole(id, victim, item, count);
                                            }
                                            changed.insert(victim);
                                            st.moves += 1;
                                        }
                                        Outcome::Refused(e) => why = e.to_string(),
                                        Outcome::Repeat(_) => answered = true,
                                    }
                                } else {
                                    how = repl::stolen::CAUGHT;
                                    st.caught.insert((victim, who.clone()));
                                    nvf_play::script::with_world(rt, sim, |rt| rt.game.start_combat(v, a));
                                }
                                // One that came off is in the database with its operation.
                                if how != repl::stolen::DONE {
                                    if let Some(store) = chars.characters.store() {
                                        store.audit(if put { "plant" } else { "steal" }, &name(id), &format!("{count} of {item:#010X}, {victim:#010X}: {roll} against {chance}"));
                                    }
                                }
                            }
                        }
                    }
                }
                if !why.is_empty() {
                    info!("stash: {} would {} {count} of {} ({v}'s pocket): refused ({why})", name(id), if put { "place" } else { "steal" }, sim.name(i).unwrap_or("?"));
                }
                if !answered {
                    let reply = repl::pack_stash(&Stash::Stolen { serial, how });
                    if let Some(k) = key {
                        persist.ops.remember(k, if why.is_empty() { "caught".into() } else { why.clone() }, Some(reply.clone()));
                    }
                    link.send_to(id, reply);
                }
            }
            _ => {}
        }
    }
    // Changed elsewhere (a trade, a restock): sent again, kept when asked.
    for (c, save) in std::mem::take(&mut st.touched) {
        if save {
            if let (Some(store), Some(inv)) = (chars.characters.store(), sim.world.peek(FormId(c)).and_then(|s| s.inventory.as_ref())) {
                store.move_items(nvf_store::OWNER_CONTAINER, &owner(c), rows_of(inv), Vec::new());
            }
        }
        let restocked = st.restocked.remove(&c);
        for s in st.watchers.get(&c).into_iter().flatten() {
            if restocked {
                link.send_reliable(Some(s.slot()), repl::pack_trade(&Trade::Restocked { stock: c }));
            }
            views_for.push((c, *s));
        }
    }
    views_for.append(&mut st.owed);
    // Each move was kept in the database by its operation (a run-time reference's, a
    // body's, too: its rows are put back only on the world's snapshot, where it has the
    // same number).
    for c in &changed {
        for s in st.watchers.get(c).into_iter().flatten() {
            views_for.push((*c, *s));
        }
    }
    views_for.sort_unstable();
    views_for.dedup();
    // A container an operation changed and the database does not have yet: its view waits
    // for that operation's answer (§26.55), so a player is never shown a change a crash
    // would take back, and the answer always comes before the view.
    let unsaved = persist.ops.unsaved_containers();
    let unsaved_vaults = persist.ops.unsaved_vaults();
    // A vault's view is the player's own (§26.83), or its faction's (§26.135).
    let vault_for = |c: u32, s: SessionId| st.vaults.get(&c).and_then(|b| chars.characters.public_of(s).map(|own| (st.faction_vaults.get(&(s, c)).map_or(own, |f| super::server::factions::vault_account(*f)), *b)));
    views_for.retain(|&(c, id)| {
        let wait = unsaved.contains(&c) || vault_for(c, id).is_some_and(|v| unsaved_vaults.contains(&v));
        if wait {
            st.owed.push((c, id));
        }
        !wait
    });
    for (c, s) in views_for {
        // A capture point's chest whose minute is over is shown no more (only those: a
        // merchant's goods may lie in a chest that is locked).
        if super::captures::chest(c).is_some() && shut(sim, c, Some(s)) {
            continue;
        }
        st.serial = st.serial.wrapping_add(1);
        let items: Vec<(u32, i32)> = match vault_for(c, s) {
            Some((a, b)) => chars.characters.banks.vault(a, b).map(|inv| inv.iter().map(|(f, n)| (f.0, n)).collect::<BTreeMap<u32, i32>>().into_iter().collect()).unwrap_or_default(),
            None => shown(sim, script.as_deref().and_then(|s| s.rt.as_ref()), c).into_iter().collect(),
        };
        // The units that are not plain first (§26.200): the view that follows lists them so.
        let told = match vault_for(c, s) {
            Some((a, b)) => crate::online::stash::told_units(chars.characters.banks.vault(a, b)),
            // A body's with what it wears, and a whole weapon or piece of apparel too
            // (§26.201): the game that draws the body rolled its own condition for them.
            None => {
                let rt = script.as_deref().and_then(|s| s.rt.as_ref());
                let worn = !rt.is_some_and(|rt| alive(sim, rt, c)) || rt.is_some_and(|rt| rt.game.is_teammate(FormId(c)));
                let forms = sim.forms;
                crate::online::stash::told_view_units(sim.world.peek(FormId(c)).and_then(|x| x.inventory.as_ref()), worn, |f| forms.item(f).is_some_and(|i| matches!(i.kind, fnv_sim::forms::ItemKind::Weapon | fnv_sim::forms::ItemKind::Armor)))
            }
        };
        // Which of the player's own moves it has (§26.221), before its units and pages.
        let upto = st.moves_seen.get(&s).copied().unwrap_or(0);
        link.send_reliable(Some(s.slot()), repl::pack_stash(&Stash::Seen { container: c, serial: st.serial, upto }));
        for chunk in told.chunks(repl::TRADE_STACKS) {
            link.send_reliable(Some(s.slot()), repl::pack_stash(&Stash::Units { container: c, serial: st.serial, units: chunk.to_vec() }));
        }
        for page in repl::stash_pages(c, st.serial, &items) {
            link.send_reliable(Some(s.slot()), repl::pack_stash(&page));
        }
    }
    // What lies near each player (§26.65).
    if let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) {
        glance_server(&mut online_state.stash, link, &sessions, &online_state.peers, sim, rt, &unsaved, &chars.characters.banks);
    }
}

/// A player's take from or put in a shared container on the server (module notes;
/// §26.44, §26.46), after its own number was found new ([`super::server::ops::Ops::replay`]):
/// `reach` is the server's own check. As much as the giving side holds moves (the first
/// request read wins the last of an item; a put of what the player does not hold is
/// refused, it made no dupe), both sides at once, one operation kept as one. What came of
/// it: the count moved, the refusal of the rest to send (`gone`: within reach and still
/// short, another player took it first), and why none moved (empty: some did, or none was
/// there to take). The answer is kept under `key`, so a copy heard again gets it again.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::online) fn stash_move(ops: &mut super::server::ops::Ops, h: &mut impl Holdings, key: Option<Key>, who: &str, (id, put): (nvf_net::sessions::SessionId, bool), (there, container, item, count): (Holder, u32, u32, i32), reach: Result<(), String>) -> (i32, Option<Vec<u8>>, String) {
    stash_move_units(ops, h, key, who, (id, put), (there, container, item, count), reach, &[])
}

/// [`stash_move`], the units moved named (§26.200): `rows` (mods, condition, count) of the
/// side they leave, taken first.
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn stash_move_units(ops: &mut super::server::ops::Ops, h: &mut impl Holdings, key: Option<Key>, who: &str, (id, put): (nvf_net::sessions::SessionId, bool), (there, container, item, count): (Holder, u32, u32, i32), reach: Result<(), String>, rows: &[super::ops::UnitRow]) -> (i32, Option<Vec<u8>>, String) {
    let reached = reach.is_ok();
    let player = Holder::Player(id);
    let (from, to) = if put { (player, there) } else { (there, player) };
    let (done, why) = match reach {
        Err(why) => (0, why),
        Ok(()) => {
            let has = h.inventory(from).map_or(0, |inv| inv.free_count(FormId(item)));
            let n = count.min(has);
            let mut plan = Plan::new();
            plan.moving(from, to, &BTreeMap::from([(item, i64::from(n))]));
            let detail = format!("{n} of {item:#010X} {} {container:#010X}", if put { "in" } else { "from" });
            let mut cmd = Command::new(if put { "put" } else { "take" }, who, detail, plan).keyed(key);
            for &(mods, condition, k) in rows {
                cmd = cmd.units(from, item, mods, condition, k);
            }
            match ops.execute(h, cmd) {
                Outcome::Done(_) => (n, String::new()),
                // A take of what is no longer there: another player was first.
                Outcome::Refused(_) if !put && has == 0 => (0, String::new()),
                Outcome::Refused(why) => (0, why.to_string()),
                Outcome::Repeat(_) => (0, "heard again".into()),
            }
        }
    };
    let reply = (done < count).then(|| repl::pack_stash(&Stash::Refused { container, item, count: count - done, put, gone: !put && reached }));
    ops.answered(key, if why.is_empty() { "short" } else { &why }, reply.clone());
    (done, reply, why)
}

/// How often the server looks round its players for containers to tell of (§26.65).
pub(super) const GLANCE_EVERY: std::time::Duration = std::time::Duration::from_millis(250);

/// Containers told of to one player at most a look round.
pub(super) const GLANCE_BATCH: usize = 24;

/// A player is told of more only while its operations lane has room for this many more
/// items (`Link::room` counts each at the largest item's bytes): 352 x 1,100 bytes is about
/// three quarters of the default lane's 512 KB, so glances go out only while the lane
/// holds under about a quarter of it, and a crowded cell never sends the player away.
/// (512 asked for more room than the default lane has at all: no glance ever went out;
/// found by the batch-1 live check, §26.69.)
pub(super) const GLANCE_ROOM: usize = 352;

pub(super) fn hash_of(items: &[(u32, i32)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    items.hash(&mut h);
    h.finish()
}

/// The cells round reference `r` whose containers it is told of: its own, and in an
/// exterior the 3x3 cells round it (as `server::needs` reads its water).
pub(super) fn cells_round(sim: &nvf_play::sim::SimState, r: FormId) -> Vec<FormId> {
    let Some(s) = sim.world.peek(r) else { return Vec::new() };
    let (Some(cell), at) = (s.cell, s.pos) else { return Vec::new() };
    let placed = &sim.world.placed;
    let Some(w) = placed.world_of(cell) else { return vec![cell] };
    let (cx, cy) = fnv_world::cell_of(at[0], at[1]);
    let grid = placed.world_grid.get(&w);
    (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (cx + dx, cy + dy))).filter_map(|k| grid.and_then(|g| g.get(&k)).copied()).collect()
}

/// The server, after the moves of the frame (module notes, §26.65): each player in play is
/// told of the containers and bodies near it it does not know as they are.
///
/// `unsaved`: containers an operation changed that the database does not have yet: told of
/// once it has (as their views wait, §26.55).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn glance_server(st: &mut Stashes, link: &nvf_net::net::Link, sessions: &crate::online::Sessions, peers: &super::Peers, sim: &mut nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, unsaved: &BTreeSet<u32>, vaults: &super::server::bank::Banks) {
    let now = std::time::Instant::now();
    if st.glance_at.is_some_and(|t| now.duration_since(t) < GLANCE_EVERY) {
        return;
    }
    st.glance_at = Some(now);
    let ids: Vec<SessionId> = sessions.iter().filter(|e| e.closing.is_none()).map(|e| e.id).filter(|s| peers.of(*s).is_some()).collect();
    st.glanced.retain(|s, _| ids.contains(s));
    if ids.is_empty() {
        return;
    }
    // The bodies, by the cell they lie in: placed NPCs and creatures that died (a run-time
    // actor's number is not one the players' games share; a player's stand-in is not
    // looked in).
    let mut bodies: BTreeMap<FormId, Vec<FormId>> = BTreeMap::new();
    for (id, s) in sim.world.changed() {
        let Some(cell) = s.cell else { continue };
        if id.is_dynamic() || s.deleted() || !matches!(sim.world.placed.get(id).map(|p| p.sig), Some(sig) if &sig == b"ACHR" || &sig == b"ACRE") {
            continue;
        }
        if rt.game.is_dead(id) && !rt.game.is_online_actor(id) {
            bodies.entry(cell).or_default().push(id);
        }
    }
    // A body told of that lives again (a respawn, §26.28) is forgotten as told, so its
    // next body is told again even with the same contents (§26.220): its player's game
    // dropped its view of it when it came back (`client::world::respawned_npcs`).
    for known in st.glanced.values_mut() {
        known.retain(|&c, _| {
            let id = FormId(c);
            id.is_dynamic() || !matches!(sim.world.placed.get(id).map(|p| p.sig), Some(sig) if &sig == b"ACHR" || &sig == b"ACRE") || rt.game.is_dead(id)
        });
    }
    // And the containers the server made (a player's body, one an admin or a script
    // placed, §26.46): its games make them under the server's numbers.
    for (id, s) in sim.world.created() {
        if let Some(cell) = s.cell.filter(|_| !s.deleted() && sim.world.forms.sig(s.base).as_ref() == Some(b"CONT") && vaults.extra_vault(id.0).is_none()) {
            bodies.entry(cell).or_default().push(id);
        }
    }
    for s in ids {
        let Some(actor) = peers.stand_in(s) else { continue };
        let mut near: Vec<FormId> = Vec::new();
        for cell in cells_round(sim, actor) {
            let placed = &sim.world.placed;
            let forms = sim.world.forms;
            let list = st.cell_containers.entry(cell).or_insert_with(|| {
                placed.by_cell.get(&cell).into_iter().flatten().copied().filter(|&id| !placed.is_merchant_container(id) && placed.get(id).is_some_and(|p| &p.sig == b"REFR" && forms.sig(p.base).as_ref() == Some(b"CONT")) && vault_of(&sim.world, rt, vaults, id.0).is_none()).collect()
            });
            near.extend(list.iter().copied());
            near.extend(bodies.get(&cell).into_iter().flatten().copied());
        }
        let mut sent = 0;
        for c in near {
            if sent >= GLANCE_BATCH || !link.room(s.slot(), nvf_net::rel::Lane::Ops, GLANCE_ROOM) {
                break;
            }
            if unsaved.contains(&c.0) || shut(sim, c.0, Some(s)) || sim.world.peek(c).is_some_and(|r| r.deleted()) || !sim.world.is_enabled(c).unwrap_or(true) {
                continue;
            }
            // Rolled here as opening it would, if no one came near it yet.
            if sim.world.peek(c).is_none() && sim.world.get(c).is_err() {
                continue;
            }
            let items = told(shown(sim, Some(rt), c.0));
            let h = hash_of(&items);
            let known = st.glanced.entry(s).or_default();
            if known.get(&c.0) == Some(&h) {
                continue;
            }
            st.serial = st.serial.wrapping_add(1);
            for page in repl::glance_pages(c.0, st.serial, &items) {
                link.send_to(s, repl::pack_stash(&page));
            }
            known.insert(c.0, h);
            sent += 1;
            st.glances += 1;
        }
        if sent > 0 {
            info!("stash: {} told of {sent} containers or bodies near it ({} known)", peers.of(s).map_or_else(|| format!("player {}", s.slot()), |p| p.name.clone()), st.glanced.get(&s).map_or(0, |k| k.len()));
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
