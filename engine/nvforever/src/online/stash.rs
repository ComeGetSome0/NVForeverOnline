//! Shared containers on an online server (private fork, docs/design/online-server.md §18.1,
//! D10, phase P7): every container and body is one, in the server's world; whoever takes
//! an item first has it. Online keeps its own rule (each player loots its own copy,
//! online-replication.md §6.4): none of this runs there.
//!
//! - **A client** with a container's menu open (not a pickpocket's) tells the server
//!   (`nvf_net::repl::Stash::Open`), and puts the contents the server sends in place of
//!   its own game's roll ([`Stash::View`]: its menu shows the server's). Its menu moves
//!   items in its own game at once; each frame the container's counts are compared with
//!   the last known, and what went out is a `Take`, what came in a `Put`. A move the
//!   server does not take comes back as `Refused`, and the client undoes it in its
//!   player's inventory.
//! - **The server** sends a container's contents to each player that has it open, again
//!   whenever they change; takes a `Take` only when the player's actor stands within
//!   `fnv_game::remote_talk::REACH` of it and the item is still there (the first request
//!   read wins; the rest of a take is refused), and a `Put` only within reach and of what
//!   the player's character holds. Each move is an operation (`server::ops`, stage 4): the
//!   container and the character changed together, at once, and kept in the database as
//!   one (the container's rows, the character's, the operation's line); a container a
//!   player changed is kept as rows of `items` (owner kind `container`) and put back on
//!   the world when the server starts again.
//!
//! - **Pockets** (§26.6). A pocket is seen as a container is (but what its owner wears),
//!   and the server rolls: the client's menu asks for each move ([`Stash::Steal`]) and
//!   moves nothing until the answer. The server takes it only from a player that sneaks
//!   within reach of a living actor that may be pickpocketed
//!   (`Game::pickpocket_refusal_by`), with the item there (or, placing, held by the player),
//!   and rolls the game's chance with the player's character (`characters::pocket_chance`).
//!   A steal that comes off is an operation keyed by its serial, answered once the
//!   database has it; the same serial heard again is answered as the first.
//!   Noticed: the victim turns on that player and lets it try no more this run. Karma and
//!   the theft are the server's. A plain take from a living actor that is not a companion
//!   is refused.
//!
//! - **Locks and owners** (§26.20): a container the server holds locked is neither shown
//!   nor taken from or put in (a player's picking is checked first, `checks::unlock`); a
//!   take out of one another owns is a theft by the game's rules on the player's character
//!   (`characters::Crime`).
//!
//! - **A merchant's goods** (§26.35): a barter menu's merchant container is watched as a
//!   container is (`online::trade` starts the watch on [`Trade::Open`]), so the menu lists
//!   the server's goods, changed for everyone by a trade or a restock
//!   (`server::vendors`). The menu's own moves are the server's answer to the trade, never
//!   a `Take` or a `Put`.
//!
//! - **What lies near** (§26.65): the server tells each player the contents of the
//!   containers and bodies in its cell (and the exterior cells round it) as it comes near,
//!   and again whenever they change, whoever or whatever changed them (`Stash::Glance`,
//!   [`glance_server`]; a few a frame, while the player's operations lane has room). Its
//!   game keeps them in place of its own roll ([`Stashes::server_view`], mirrored into its
//!   world), so the crosshair's "[Empty]" (`nvf_play::activate::holds_nothing`) and Quick
//!   Loot (`nvf_play::quick_loot`, whose takes are told as an open menu's) read the
//!   server's. A container the server holds locked, a merchant's and a run-time actor's
//!   body are not told of; the containers the server made (players' bodies) are.
//!
//! Not yet [design]: an item's condition and mods (the view carries form and count; a
//! taken weapon is whole); the owner's side that sees a theft turning on the player, a menu
//! that waits for the server's contents before it lists, refilling (§18.1), players'
//! bodies (§11.1). Log: `stash: ...`.

use super::server::ops::{Command, Holder, Holdings, Key, Live, Outcome, State};
use super::OnlineState;
use bevy::prelude::*;
use fnv_game::online::ops::Plan;
use fnv_sim::FormId;
use nvf_net::repl::{self, Stash, Trade};
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};

/// A view's or a glance's pages as they come (page, stacks).
type Pages = BTreeMap<u16, Vec<(u32, i32)>>;

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Stashes {
    /// The server: who has each container open.
    watchers: BTreeMap<u32, BTreeSet<SessionId>>,
    serial: u32,
    /// The server: the containers kept in the database were put on its world.
    kept_put: bool,
    /// The server: the containers' rows of the database that name a run-time number no
    /// container had at start (their owners, `0x…`), kept and not used (§26.46); the
    /// operator's `orphans` lists them and `orphans clear` deletes them.
    pub(in crate::online) orphans: Vec<String>,
    /// The client: the container whose menu is open, its counts as last known, and the
    /// server's view in pages (its serial).
    open: Option<u32>,
    known: BTreeMap<u32, i32>,
    pages: BTreeMap<u16, Vec<(u32, i32)>>,
    page_serial: Option<u32>,
    /// The client: the open menu lists the server's contents already (its own game's roll
    /// before the first view).
    viewed: bool,
    /// The server: who each actor has caught (by account's name), and its dice.
    caught: BTreeSet<(u32, String)>,
    dice: Option<fnv_combat::rng::SplitMix>,
    /// The client: the open container is a pocket; its moves asked and not answered.
    pocket: bool,
    asked_steals: Vec<(u32, nvf_play::menu::model::StealAsk)>,
    /// The client: the open container is a barter's merchant container (the merchant).
    barter: Option<u32>,
    /// The server: views owed (a barter menu opened, `watch`), and containers changed
    /// outside this module (a trade, a restock: `touched`), with whether the database
    /// keeps them now.
    owed: Vec<(u32, SessionId)>,
    touched: BTreeMap<u32, bool>,
    /// The server: merchant containers restocked (`restocked`), told to their watchers
    /// before their view. The client: the open merchant's next view is a restock.
    restocked: BTreeSet<u32>,
    /// Moves sent or taken, for the log.
    pub moves: u32,
    /// The server: what each player was last told of each container near it (a hash of
    /// its contents), when the last look round was, and each cell's containers.
    glanced: BTreeMap<SessionId, BTreeMap<u32, u64>>,
    glance_at: Option<std::time::Instant>,
    cell_containers: BTreeMap<FormId, Vec<FormId>>,
    /// Containers told of (`Stash::Glance`), for the log.
    pub glances: u32,
    /// The server: the bank vaults' containers opened (§26.83), each its bank's number.
    vaults: BTreeMap<u32, u16>,
    /// The server: the vaults a banker opened for a player (§26.105), each with its
    /// banker: its takes and puts are within reach when the banker is.
    pub(in crate::online) by_banker: BTreeMap<(SessionId, u32), u32>,
    /// The server: the vaults a banker opened for a player as its faction's (§26.135),
    /// each with the faction: the player sees and moves the faction's vault there, not its
    /// own, until it closes it.
    pub(in crate::online) faction_vaults: BTreeMap<(SessionId, u32), u32>,
    /// The client: the server's contents of the containers it told of (a glance or a
    /// view), their glances' pages, those to put in this game's world, whether
    /// `nvf_play::menu::OnlineTrade::held` is behind, and when the world was last held
    /// to them.
    server_view: BTreeMap<u32, Vec<(u32, i32)>>,
    glance_pages: BTreeMap<u32, (u32, Pages)>,
    to_mirror: BTreeSet<u32>,
    view_dirty: bool,
    mirrored_at: Option<std::time::Instant>,
}

impl Stashes {
    /// The server: player `id` has container `c` open (a barter's merchant container): it
    /// is sent `c`'s contents now and whenever they change.
    pub(super) fn watch(&mut self, c: u32, s: SessionId) {
        self.watchers.entry(c).or_default().insert(s);
        self.owed.push((c, s));
    }

    /// The server: container `c` changed outside this module: every player watching it is
    /// sent it again, and with `save` the database keeps it.
    pub(super) fn touched(&mut self, c: u32, save: bool) {
        *self.touched.entry(c).or_default() |= save;
    }

    /// The server: merchant container `c` was restocked: its watchers are told so (not
    /// another player's barter) and sent it again (the database keeps it by the restock's
    /// operation, `server::vendors`).
    pub(super) fn restocked(&mut self, c: u32) {
        self.touched(c, false);
        self.restocked.insert(c);
    }

    /// The client: the server restocked merchant container `c` ([`Trade::Restocked`]): if
    /// its menu is open, the next view is told as a restock, not as goods bought.
    pub(super) fn heard_restock(&mut self, c: u32) {
        if self.open == Some(c) {
            self.restocked.insert(c);
        }
    }

    /// The server: the containers the database keeps were put on the world (or there is no
    /// database): a restock made now is not undone by them.
    pub(super) fn kept_put(&self) -> bool {
        self.kept_put
    }
}

/// A container's counts by form, in `world`.
fn counts(world: &fnv_sim::World<'_>, c: u32) -> BTreeMap<u32, i32> {
    world.peek(FormId(c)).and_then(|s| s.inventory.as_ref()).map(|inv| inv.iter().map(|(f, n)| (f.0, n)).collect()).unwrap_or_default()
}

/// What `c` shows a player: a living actor's pocket lists nothing it wears.
fn shown(sim: &nvf_play::sim::SimState, rt: Option<&nvf_play::script::Runtime>, c: u32) -> BTreeMap<u32, i32> {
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
fn alive(sim: &nvf_play::sim::SimState, rt: &nvf_play::script::Runtime, c: u32) -> bool {
    let base = sim.world.peek(FormId(c)).map(|s| s.base).or_else(|| sim.base_of(c));
    (rt.game.is_online_actor(FormId(c)) || base.and_then(|b| sim.forms.sig(b)).is_some_and(|s| matches!(&s, b"NPC_" | b"CREA"))) && !rt.game.is_dead(FormId(c))
}

/// Whether the server holds container `c` locked (a lock no player opened here).
fn locked(sim: &nvf_play::sim::SimState, c: u32) -> bool {
    sim.world.lock_of(FormId(c)).is_some_and(|l| l.locked)
}

/// The bank whose vault container `c` is (§26.83, `server::bank::ESP_VAULT`): the Editor
/// ID of the reference when it starts with `NVFBankVault`, else of its base. A player who
/// opens one sees its own vault at that bank, not the container's contents.
pub(in crate::online) fn vault_of(world: &fnv_sim::World<'_>, rt: &nvf_play::script::Runtime, banks: &super::server::bank::Banks, c: u32) -> Option<String> {
    // One an admin put down (`bank vault-place`), or one in a banker's cell (§26.105).
    if let Some(b) = banks.extra_vault(c) {
        return Some(b.to_string());
    }
    let prefix = super::server::bank::ESP_VAULT.to_ascii_lowercase();
    let is = |e: &str| e.to_ascii_lowercase().starts_with(&prefix);
    let placed = world.placed.get(FormId(c));
    if let Some(e) = placed.and_then(|p| p.edid.as_deref()).filter(|e| is(e)) {
        return Some(e.to_string());
    }
    let base = world.peek(FormId(c)).map(|s| s.base).or(placed.map(|p| p.base))?;
    rt.game.data.edid_of.get(&base).filter(|e| is(e)).cloned()
}

/// The vault account player `session` (its own `own`) uses at vault container `c`: its
/// faction's when a banker opened that one for it (§26.135), else its own. Refused when it
/// is of that faction no more, or, taking out (`take`), when its rank does not take out.
fn faction_vault(st: &Stashes, factions: &super::factions::Factions, session: SessionId, c: u32, own: u32, take: bool) -> Result<u32, String> {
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
            info!("stash: {put} of {} containers players changed are as the database keeps them", kept.len());
            online_state.stash.orphans = orphans.iter().map(|n| n.to_string()).collect();
            if !orphans.is_empty() {
                warn!("stash: {} containers' rows name a run-time number no container has now (kept in the database, not used): {}", orphans.len(), orphans.join(" "));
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
                if locked(sim, container) {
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
            Stash::Take { serial, container, item, count } | Stash::Put { serial, container, item, count } if count > 0 => {
                let put = matches!(m, Stash::Put { .. });
                // The command's own number (§26.46): heard again, answered as the first
                // (its refusal again, or nothing) and not checked or made again.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "stash", serial });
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
                    _ => reach,
                };
                // Locked here: its lock was not opened (§26.20).
                let reach = reach.and_then(|d| if locked(sim, container) { Err("locked here".to_string()) } else { Ok(d) });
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
                let (done, reply, why) = stash_move(&mut persist.ops, &mut live, key, &name(id), (id, put), (there, container, item, count), reach);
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
                    // A placed container that respawns starts its clock (`respawn`, §26.28).
                    let respawning = sim.world.placed.get(c).is_some_and(|p| &p.sig == b"REFR") && sim.world.peek(c).is_some_and(|s| sim.world.container_respawns(s.base));
                    if respawning && sim.world.start_respawn_clock(c, fnv_sim::respawn_clocks::ClockKind::Opened) {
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
        st.serial = st.serial.wrapping_add(1);
        let items: Vec<(u32, i32)> = match vault_for(c, s) {
            Some((a, b)) => chars.characters.banks.vault(a, b).map(|inv| inv.iter().map(|(f, n)| (f.0, n)).collect::<BTreeMap<u32, i32>>().into_iter().collect()).unwrap_or_default(),
            None => shown(sim, script.as_deref().and_then(|s| s.rt.as_ref()), c).into_iter().collect(),
        };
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
pub(in crate::online) fn stash_move(ops: &mut super::server::ops::Ops, h: &mut impl Holdings, key: Option<Key>, who: &str, (id, put): (nvf_net::sessions::SessionId, bool), (there, container, item, count): (Holder, u32, u32, i32), reach: Result<(), String>) -> (i32, Option<Vec<u8>>, String) {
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
            let cmd = Command::new(if put { "put" } else { "take" }, who, detail, plan).keyed(key);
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
    let heard = std::mem::take(&mut online_state.repl.stash_in);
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
    // A pocket's moves are the server's answers ([`Stash::Stolen`]), and a barter's the
    // server's answer to the trade: known again, never told.
    if let Some(c) = st.open.filter(|_| st.barter.is_some()) {
        st.known = counts(&sim.world, c);
    }
    if let Some(c) = st.open.filter(|_| !st.pocket && st.barter.is_none()) {
        let now = counts(&sim.world, c);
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
                link.send_reliable(None, repl::pack_stash(&m));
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
    if open != st.open || barter != st.barter {
        if let Some(old) = st.open {
            link.send_reliable(None, repl::pack_stash(&Stash::Close { container: old }));
        }
        st.open = open;
        st.barter = barter;
        st.pages.clear();
        st.page_serial = None;
        st.viewed = false;
        if let Some(c) = open {
            st.known = counts(&sim.world, c);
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
                // the player is told (§18.1; this player's own moves are known already).
                for (f, had) in st.known.iter().filter(|_| st.viewed && !st.pocket && !restock) {
                    let now = whole.iter().filter(|(g, _)| g == f).map(|(_, n)| *n).sum::<i32>();
                    // A merchant's caps go and come with every trade: not told.
                    if now < *had && !(st.barter.is_some() && *f == nvf_play::menu::model::CAPS.0) {
                        let what = sim.name(FormId(*f)).unwrap_or("Something");
                        let line = if st.barter.is_some() { format!("{what} was bought by another player") } else { format!("{what} was taken by another player") };
                        info!("stash: {line} ({} of {had})", had - now);
                        if let Some(c) = corner.as_deref_mut() {
                            c.push(line.into());
                        }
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
                    st.server_view.insert(container, told(whole.iter().fold(BTreeMap::new(), |mut m, &(f, n)| {
                        *m.entry(f).or_default() += n;
                        m
                    })));
                    st.view_dirty = true;
                }
                if let Ok(mine) = sim.world.inventory_mut(FormId(container)) {
                    *mine = inv;
                    st.viewed = true;
                    st.known = counts(&sim.world, container);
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
const MIRROR_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// Container `c` in this game's world as the server told of it (`items`): its stacks with
/// extra data (worn, a condition) kept as far as the server's counts go, the rest plain.
/// `make`: give it a state if it has none (else it is left until it has). Whether it changed.
fn mirror(world: &mut fnv_sim::World<'_>, c: u32, items: &[(u32, i32)], make: bool) -> bool {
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
fn held_as(local: Option<&fnv_sim::Inventory>, items: &[(u32, i32)]) -> fnv_sim::Inventory {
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

impl Stashes {
    /// A closed session's share (`server::sessions::release`): the containers it watched
    /// and what it was owed.
    pub(in crate::online) fn forget(&mut self, s: SessionId) {
        for w in self.watchers.values_mut() {
            w.remove(&s);
        }
        self.watchers.retain(|_, w| !w.is_empty());
        self.owed.retain(|(_, id)| *id != s);
        self.glanced.remove(&s);
        self.by_banker.retain(|(o, _), _| *o != s);
        self.faction_vaults.retain(|(o, _), _| *o != s);
    }
}

/// How often the server looks round its players for containers to tell of (§26.65).
const GLANCE_EVERY: std::time::Duration = std::time::Duration::from_millis(250);
/// Containers told of to one player at most a look round.
const GLANCE_BATCH: usize = 24;
/// A player is told of more only while its operations lane has room for this many more
/// items (`Link::room` counts each at the largest item's bytes): 352 x 1,100 bytes is about
/// three quarters of the default lane's 512 KB, so glances go out only while the lane
/// holds under about a quarter of it, and a crowded cell never sends the player away.
/// (512 asked for more room than the default lane has at all: no glance ever went out;
/// found by the batch-1 live check, §26.69.)
const GLANCE_ROOM: usize = 352;

/// A container's contents as told: sorted, nothing of none.
fn told(items: BTreeMap<u32, i32>) -> Vec<(u32, i32)> {
    items.into_iter().filter(|(_, n)| *n > 0).collect()
}

fn hash_of(items: &[(u32, i32)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    items.hash(&mut h);
    h.finish()
}

/// The cells round reference `r` whose containers it is told of: its own, and in an
/// exterior the 3x3 cells round it (as `server::needs` reads its water).
fn cells_round(sim: &nvf_play::sim::SimState, r: FormId) -> Vec<FormId> {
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
            if unsaved.contains(&c.0) || locked(sim, c.0) || sim.world.peek(c).is_some_and(|r| r.deleted()) || !sim.world.is_enabled(c).unwrap_or(true) {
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
