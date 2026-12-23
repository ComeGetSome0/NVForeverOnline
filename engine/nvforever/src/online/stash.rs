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

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl;
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, BTreeSet};

/// A view's or a glance's pages as they come (page, stacks).
type Pages = BTreeMap<u16, Vec<(u32, i32)>>;

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Stashes {
    /// The server: who has each container open.
    pub(crate) watchers: BTreeMap<u32, BTreeSet<SessionId>>,
    pub(crate) serial: u32,
    /// The server: the containers kept in the database were put on its world.
    pub(crate) kept_put: bool,
    /// The server: the containers' rows of the database that name a run-time number no
    /// container had at start (their owners, `0x…`), kept and not used (§26.46); the
    /// operator's `orphans` lists them and `orphans clear` deletes them.
    pub(in crate::online) orphans: Vec<String>,
    /// The client: the container whose menu is open, its counts as last known, and the
    /// server's view in pages (its serial).
    pub(crate) open: Option<u32>,
    pub(crate) known: BTreeMap<u32, i32>,
    /// The client: the open container's units as last known (item, condition's wire
    /// value, mods), to tell the server which a move was of (§26.200); and the units the
    /// server told of for the view coming (its serial).
    pub(crate) known_units: BTreeMap<(u32, i32, u8), i32>,
    pub(crate) view_units: (Option<u32>, Vec<repl::TradeUnit>),
    /// The server: the units each player's next take or put names, by session and the
    /// move's serial (§26.200).
    pub(in crate::online) named: BTreeMap<(SessionId, u32), Vec<repl::TradeUnit>>,
    /// The server: the last take or put serial of each player it made or refused, told
    /// before each view (`Stash::Seen`, §26.221).
    pub(in crate::online) moves_seen: BTreeMap<SessionId, u32>,
    /// The client: the open container's own moves told and not yet in a view (serial,
    /// form, count: a take less than 0), kept on top of an older view (§26.221); and the
    /// last of them the view coming has (its serial, that move's).
    pub(crate) in_flight: Vec<(u32, u32, i32)>,
    /// The client: the server's stream the open container was asked on
    /// (`Repl::generation`): asked again on a new one (§26.251).
    pub(crate) generation: u32,
    pub(crate) view_upto: Option<(u32, u32)>,
    /// The client: the merchant's view (its units and pages) heard while this player's own
    /// barter waited for its answer (§26.226): taken once the answer settled the trade, so
    /// the goods bought are still in the merchant's list when the trade moves them.
    pub(crate) barter_held: Vec<(SessionId, repl::Stash)>,
    pub(crate) pages: BTreeMap<u16, Vec<(u32, i32)>>,
    pub(crate) page_serial: Option<u32>,
    /// The client: the open menu lists the server's contents already (its own game's roll
    /// before the first view).
    pub(crate) viewed: bool,
    /// The server: who each actor has caught (by account's name), and its dice.
    pub(crate) caught: BTreeSet<(u32, String)>,
    pub(crate) dice: Option<fnv_combat::rng::SplitMix>,
    /// The client: the open container is a pocket; its moves asked and not answered.
    pub(crate) pocket: bool,
    pub(crate) asked_steals: Vec<(u32, nvf_play::menu::model::StealAsk)>,
    /// The client: the open container is a barter's merchant container (the merchant).
    pub(crate) barter: Option<u32>,
    /// The server: views owed (a barter menu opened, `watch`), and containers changed
    /// outside this module (a trade, a restock: `touched`), with whether the database
    /// keeps them now.
    pub(crate) owed: Vec<(u32, SessionId)>,
    pub(crate) touched: BTreeMap<u32, bool>,
    /// The server: merchant containers restocked (`restocked`), told to their watchers
    /// before their view. The client: the open merchant's next view is a restock.
    pub(crate) restocked: BTreeSet<u32>,
    /// Moves sent or taken, for the log.
    pub moves: u32,
    /// The server: what each player was last told of each container near it (a hash of
    /// its contents), when the last look round was, and each cell's containers.
    pub(crate) glanced: BTreeMap<SessionId, BTreeMap<u32, u64>>,
    pub(crate) glance_at: Option<std::time::Instant>,
    pub(crate) cell_containers: BTreeMap<FormId, Vec<FormId>>,
    /// Containers told of (`Stash::Glance`), for the log.
    pub glances: u32,
    /// The server: the bank vaults' containers opened (§26.83), each its bank's number.
    pub(crate) vaults: BTreeMap<u32, u16>,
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
    pub(crate) server_view: BTreeMap<u32, Vec<(u32, i32)>>,
    pub(crate) glance_pages: BTreeMap<u32, (u32, Pages)>,
    pub(crate) to_mirror: BTreeSet<u32>,
    pub(crate) view_dirty: bool,
    pub(crate) mirrored_at: Option<std::time::Instant>,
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
pub(crate) fn counts(world: &fnv_sim::World<'_>, c: u32) -> BTreeMap<u32, i32> {
    world.peek(FormId(c)).and_then(|s| s.inventory.as_ref()).map(|inv| inv.iter().map(|(f, n)| (f.0, n)).collect()).unwrap_or_default()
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

impl Stashes {
    /// A stream started again (`server::retell`): the containers near `s` are told again.
    /// The one it has open it opens again itself (`client::stash`).
    pub(in crate::online) fn tell_again(&mut self, s: SessionId) {
        self.glanced.remove(&s);
    }

    /// A closed session's share (`server::sessions::release`): the containers it watched
    /// and what it was owed.
    pub(in crate::online) fn forget(&mut self, s: SessionId) {
        for w in self.watchers.values_mut() {
            w.remove(&s);
        }
        self.watchers.retain(|_, w| !w.is_empty());
        self.owed.retain(|(_, id)| *id != s);
        self.glanced.remove(&s);
        self.moves_seen.remove(&s);
        self.by_banker.retain(|(o, _), _| *o != s);
        self.faction_vaults.retain(|(o, _), _| *o != s);
    }
}

/// A container's contents as told: sorted, nothing of none.
/// The units container `c` holds, by (item, condition's wire value, mods): not the worn
/// ones.
pub(crate) fn units(world: &fnv_sim::World<'_>, c: u32) -> BTreeMap<(u32, i32, u8), i32> {
    let mut out = BTreeMap::new();
    for (f, e, n) in world.peek(FormId(c)).and_then(|s| s.inventory.as_ref()).into_iter().flat_map(|i| i.groups()) {
        if !e.equipped && !e.live {
            *out.entry((f.0, repl::unit_condition(e.condition), e.mods)).or_default() += n;
        }
    }
    out
}

/// The units of `inv` that are not plain (a condition, mods; not worn), for a view's
/// [`repl::Stash::Units`] (§26.200).
pub(crate) fn told_units(inv: Option<&fnv_sim::Inventory>) -> Vec<repl::TradeUnit> {
    inv.into_iter().flat_map(|i| i.groups()).filter(|(_, e, _)| !e.equipped && !e.live && (e.condition.is_some() || e.mods != 0)).map(|(f, e, n)| (f.0, n, repl::unit_condition(e.condition), e.mods)).collect()
}

/// The units of `inv` for a view of a container or a body (§26.201): those that are not
/// plain, and every unit of an item `rolled` names (a weapon, apparel: a player's game
/// rolls the condition of those on a body it draws itself, so a whole one is told too);
/// with `worn` the worn ones too (a body's, shown with what it wears), first, so that the
/// game gives its worn marks to those.
pub(crate) fn told_view_units(inv: Option<&fnv_sim::Inventory>, worn: bool, rolled: impl Fn(FormId) -> bool) -> Vec<repl::TradeUnit> {
    let mut all: Vec<_> = inv.into_iter().flat_map(|i| i.groups()).filter(|(f, e, _)| (worn || !e.equipped) && !e.live && (e.condition.is_some() || e.mods != 0 || rolled(*f))).collect();
    all.sort_by_key(|g| !g.1.equipped);
    all.into_iter().map(|(f, e, n)| (f.0, n, repl::unit_condition(e.condition), e.mods)).collect()
}

/// `inv` with the units the server told of (§26.200): of each item named, so many of its
/// plain units (not worn, no condition or mods of this game's own) are these.
pub(crate) fn with_units(inv: &fnv_sim::Inventory, told: &[repl::TradeUnit]) -> fnv_sim::Inventory {
    with_units_worn(inv, told, false)
}

/// [`with_units`]; with `worn` (a view of a container or a body, §26.201) the worn units
/// of the items named are the server's too: as many of the units told, the first ones,
/// are worn as were worn here.
pub(crate) fn with_units_worn(inv: &fnv_sim::Inventory, told: &[repl::TradeUnit], worn: bool) -> fnv_sim::Inventory {
    use fnv_sim::inventory::Extra;
    let named: std::collections::BTreeSet<u32> = told.iter().map(|u| u.0).collect();
    let mut out = fnv_sim::Inventory::new();
    let mut free: BTreeMap<u32, i32> = BTreeMap::new();
    let mut on: BTreeMap<u32, i32> = BTreeMap::new();
    for (f, e, n) in inv.groups() {
        if named.contains(&f.0) && (worn || !e.equipped) && !e.live {
            *free.entry(f.0).or_default() += n;
            if e.equipped {
                *on.entry(f.0).or_default() += n;
            }
        } else {
            out.add_extra(f, n, e);
        }
    }
    for &(f, n, c, mods) in told {
        let left = free.entry(f).or_default();
        let k = n.clamp(0, *left);
        if k > 0 {
            let w = on.entry(f).or_default();
            let put_on = k.min(*w);
            *w -= put_on;
            let unit = Extra { condition: repl::condition_of_unit(c), mods, ..Default::default() };
            if put_on > 0 {
                out.add_extra(FormId(f), put_on, Extra { equipped: true, ..unit });
            }
            if k > put_on {
                out.add_extra(FormId(f), k - put_on, unit);
            }
            *left -= k;
        }
    }
    for (f, n) in free.into_iter().filter(|(_, n)| *n > 0) {
        // What the server did not tell of an item it named: plain, worn as it was.
        let w = on.remove(&f).unwrap_or(0).min(n);
        if w > 0 {
            out.add_extra(FormId(f), w, Extra { equipped: true, ..Default::default() });
        }
        if n > w {
            out.add(FormId(f), n - w);
        }
    }
    out
}

pub(crate) fn told(items: BTreeMap<u32, i32>) -> Vec<(u32, i32)> {
    items.into_iter().filter(|(_, n)| *n > 0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_sim::inventory::Extra;

    /// A body's view (§26.201): the rifle it wears and a whole one are told, and the game
    /// that rolled its own condition for them takes the server's, the worn one still worn.
    #[test]
    fn a_bodys_worn_unit_is_the_servers() {
        const RIFLE: FormId = FormId(0x7EA24);
        let at = |c: f32, equipped: bool| Extra { condition: Some(c), equipped, ..Default::default() };
        let mut server = fnv_sim::Inventory::new();
        server.add(RIFLE, 1);
        server.add_extra(RIFLE, 1, at(0.4, true));
        let told = told_view_units(Some(&server), true, |_| true);
        assert_eq!(told, vec![(RIFLE.0, 1, 4_000, 0), (RIFLE.0, 1, -1, 0)]);
        // A living holder's worn unit is not told, nor a plain unit of no rolled kind.
        assert!(told_view_units(Some(&server), false, |_| false).is_empty());
        let mut here = fnv_sim::Inventory::new();
        here.add_extra(RIFLE, 1, at(0.3, true));
        here.add_extra(RIFLE, 1, at(0.7, false));
        let got = with_units_worn(&here, &told, true);
        assert!(got.is_equipped(RIFLE));
        assert_eq!(got.condition_in_use(RIFLE), Some(0.4));
        let spare: Vec<_> = got.groups().filter(|g| !g.1.equipped).map(|g| (g.1.condition, g.2)).collect();
        assert_eq!(spare, vec![(None, 1)]);
        // Without the worn ones (a player's own items, a merchant): the worn unit is this game's.
        assert_eq!(with_units(&here, &told).condition_in_use(RIFLE), Some(0.3));
    }
}
