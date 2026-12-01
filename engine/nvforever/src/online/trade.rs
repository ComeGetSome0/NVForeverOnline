//! Barter and crafting made by an online server (private fork, docs/design/online-server.md
//! §18.3, phase P6): the server's world holds the merchants' goods, and a player's items
//! move by the server's word, not its own game's.
//!
//! - **A client** (`nvf_play::menu::OnlineTrade`): an accepted barter or a recipe made is
//!   asked of the server (`nvf_coop::repl::Trade::Barter` / `Craft`) and moves nothing in
//!   its game until the answer: `Done` makes it there as the menu would have, `Refused`
//!   moves nothing and the menu says why.
//! - **The server** makes a barter only when the player's actor stands within
//!   `fnv_game::remote_talk::REACH` of the merchant, the merchant's goods are in the
//!   container the server's own world gives it (`nvf_play::menu::merchant_stock`), that
//!   container still holds what is bought and the caps it pays, and the caps paid are
//!   within [`price_bound`]. It moves the goods and caps in the merchant's container (kept
//!   in the database as `online::stash` keeps a container) and the player's side on its
//!   stand-in (`online::characters`: the server's items are the truth, stage 1). A recipe is
//!   made when the server's data has it with the same ingredients and outputs; its
//!   ingredients and outputs go on the stand-in. Every trade is in the audit.
//! - A player's own side short of what its stand-in holds (what it sells, the caps it
//!   pays, a recipe's ingredients) is **refused** (stage 1; "unverified" before it).
//!
//! Not yet [design]: the barter menu lists the client's own roll of the merchant's goods
//! (one the server no longer has is refused at the accept), an item's condition and mods
//! (the server moves form and count), the player's skill for a recipe's requirement and
//! the Barter skill's prices (the server bounds the price, it does not work it out).
//! Log: `trade: ...`.

use super::Coop;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_coop::repl::{self, Trade};
use std::collections::BTreeMap;

/// Caps a player may be paid for what it sells, per unit of its value: a sale fetches at
/// most the item's value (barter-menu.md §4); the rest is for the value its mods add,
/// which the server does not see [design].
const SELL_SLACK: f64 = 1.25;

/// Caps a player pays for what it buys, at least, per unit of its value: a purchase costs
/// at least the item's value at the rules' prices (barter-menu.md §4); a script's
/// multiplier or a discount may lower it, so half [design].
const BUY_FLOOR: f64 = 0.5;

/// The most caps a player may be paid in a trade that sells items worth `sold` and buys
/// items worth `bought` (`units`: the units sold, one cap each for an item worth nothing
/// that a tweak prices) [design].
fn price_bound(sold: i64, bought: i64, units: i64) -> i64 {
    (sold as f64 * SELL_SLACK).ceil() as i64 + units - (bought as f64 * BUY_FLOOR).floor() as i64
}

/// Items' value, (form, count).
fn worth(forms: &fnv_sim::forms::FormStore, items: &[(u32, i32)]) -> i64 {
    items.iter().map(|&(f, n)| i64::from(forms.item(FormId(f)).and_then(|i| i.worth()).unwrap_or(0)) * i64::from(n)).sum()
}

/// A player's game, each frame (module notes): its barter and crafting asked of the
/// server, and the server's answers taken.
pub fn trades_client(mut coop: ResMut<Coop>, mut online: Option<ResMut<nvf_play::menu::OnlineTrade>>) {
    let coop = &mut *coop;
    let heard = std::mem::take(&mut coop.repl.trade_in);
    let on = coop.server_heard();
    let Some(ot) = online.as_deref_mut() else { return };
    ot.on = on;
    let Some(link) = coop.link.as_ref().filter(|_| on) else { return };
    {
        for (serial, ask) in std::mem::take(&mut ot.asks) {
            // What it takes from the player, its own game's moves once the server says
            // Done: no use of its own (`holdings`).
            let takes: Vec<(u32, i32)> = match &ask {
                nvf_play::menu::TradeAsk::Barter { sell, paid, .. } => sell.iter().copied().chain((*paid < 0).then_some((nvf_play::menu::model::CAPS.0, -*paid))).collect(),
                nvf_play::menu::TradeAsk::Craft { times, uses, .. } => uses.iter().map(|&(f, n)| (f, n.saturating_mul(*times as i32))).collect(),
            };
            coop.characters.trade_takes.insert(serial, takes);
            let m = match ask {
                nvf_play::menu::TradeAsk::Barter { merchant, stock, sell, buy, paid } => Trade::Barter { serial, merchant, stock, sell, buy, paid },
                nvf_play::menu::TradeAsk::Craft { recipe, times, uses, makes } => Trade::Craft { serial, recipe, times: times.min(i32::MAX as u32) as i32, uses, makes },
            };
            link.send_reliable(None, repl::pack_trade(&m));
        }
        for (_, m) in heard {
            match m {
                Trade::Done { serial } => {
                    for (f, n) in coop.characters.trade_takes.remove(&serial).unwrap_or_default() {
                        coop.characters.excuse(f, n);
                    }
                    ot.answers.push((serial, None));
                }
                Trade::Refused { serial, why } => {
                    coop.characters.trade_takes.remove(&serial);
                    ot.answers.push((serial, Some(why)));
                }
                _ => {}
            }
        }
    }
}

/// The server, each frame (module notes): the barter and crafting its players ask for.
pub fn trades_server(mut coop: ResMut<Coop>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, progress: Option<Res<nvf_play::coop_progress::CoopProgress>>) {
    let coop = &mut *coop;
    let heard = std::mem::take(&mut coop.repl.trade_in);
    if coop.link.is_none() {
        return;
    }
    if heard.is_empty() {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    for (id, m) in heard {
        let who = coop.peers.get(&id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {id}"));
        let (serial, answer) = match m {
            Trade::Barter { serial, merchant, stock, sell, buy, paid } => {
                let actor = progress.as_deref().and_then(|p| p.peer_actors.get(&id).copied());
                let answer = barter(coop, sim, script.as_deref_mut(), id, &who, actor, (merchant, stock), &sell, &buy, paid);
                (serial, answer)
            }
            Trade::Craft { serial, recipe, times, uses, makes } => (serial, craft(coop, sim, script.as_deref_mut(), id, &who, recipe, times, &uses, &makes)),
            Trade::Done { .. } | Trade::Refused { .. } => continue,
        };
        let reply = match answer {
            Ok(()) => Trade::Done { serial },
            Err(why) => {
                info!("trade: {who}'s trade refused: {why}");
                Trade::Refused { serial, why }
            }
        };
        if let Some(link) = coop.link.as_ref() {
            link.send_reliable(Some(id), repl::pack_trade(&reply));
        }
    }
}

/// A player's own items short of what its stand-in holds: refused (module notes).
fn check_own(coop: &Coop, world: &fnv_sim::World<'_>, id: u8, who: &str, items: &[(u32, i32)], what: &str) -> Result<(), String> {
    for &(f, n) in items {
        let has = super::characters::held(coop, world, id, f).ok_or("Your character is not ready on the server")?;
        if has < n {
            warn!("trade: {who} {what} {n} of {f:#010X}, the server holds {has}: refused");
            if let Some(store) = coop.characters.store() {
                store.audit("refused", who, &format!("{what} {n} of {f:#010X}, {has} held"));
            }
            return Err("You do not have that".into());
        }
    }
    Ok(())
}

/// The server's barter (module notes): `Ok` made, else why not.
#[allow(clippy::too_many_arguments)]
fn barter(coop: &mut Coop, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, id: u8, who: &str, actor: Option<FormId>, (merchant, stock): (u32, u32), sell: &[(u32, i32)], buy: &[(u32, i32)], paid: i32) -> Result<(), String> {
    let refuse = |why: &str| Err(why.to_string());
    if sell.iter().chain(buy).any(|&(_, n)| n <= 0) || (sell.is_empty() && buy.is_empty()) {
        return refuse("That trade cannot be made");
    }
    let Some(actor) = actor else { return refuse("No body for you here yet") };
    let Some(script) = script else { return refuse("The server is not ready") };
    let reach = script.rt.as_mut().map(|rt| nvf_play::script::with_world(rt, sim, |rt| rt.game.in_reach(actor, FormId(merchant))));
    if let Some(Err(why)) = reach {
        info!("trade: {who} out of reach of {merchant:#010X}: {why}");
        return refuse("Too far away to trade");
    }
    let own = nvf_play::menu::merchant_stock(Some(script), sim, FormId(merchant));
    if own.0 != stock {
        info!("trade: {who} traded with {merchant:#010X} from {stock:#010X}; the server's goods are in {own}");
        return refuse("That merchant's goods are elsewhere");
    }
    let stock = FormId(stock);
    let caps = nvf_play::menu::model::CAPS;
    for &(f, n) in buy {
        if sim.world.item_count(stock, FormId(f)).unwrap_or(0) < n {
            return refuse("The merchant no longer has that");
        }
    }
    if paid > 0 && sim.world.item_count(stock, caps).unwrap_or(0) < paid {
        return refuse("The merchant does not have the caps");
    }
    let (sold, bought) = (worth(sim.forms, sell), worth(sim.forms, buy));
    let units: i64 = sell.iter().map(|&(_, n)| i64::from(n)).sum();
    if i64::from(paid) > price_bound(sold, bought, units) {
        warn!("trade: {who} asked {paid} caps for items worth {sold}, buying items worth {bought}: refused");
        if let Some(store) = coop.characters.store() {
            store.audit("refused", who, &format!("barter at {merchant:#010X}: {paid} caps for {sold} sold, {bought} bought"));
        }
        return refuse("The merchant will not pay that");
    }
    check_own(coop, &sim.world, id, who, sell, "sold")?;
    if paid < 0 {
        check_own(coop, &sim.world, id, who, &[(caps.0, -paid)], "paid")?;
    }
    // Made: the merchant's container, then the player's stand-in.
    for &(f, n) in sell {
        sim.world.add_item(stock, FormId(f), n).map_err(|e| format!("{e:?}"))?;
        coop.characters.moved(id, f, -n);
    }
    for &(f, n) in buy {
        let took = sim.world.remove_item(stock, FormId(f), n).unwrap_or(0);
        coop.characters.moved(id, f, took);
    }
    match paid {
        p if p > 0 => {
            let took = sim.world.remove_item(stock, caps, p).unwrap_or(0);
            coop.characters.moved(id, caps.0, took);
        }
        p if p < 0 => {
            sim.world.add_item(stock, caps, -p).map_err(|e| format!("{e:?}"))?;
            coop.characters.moved(id, caps.0, p);
        }
        _ => {}
    }
    coop.stash.moves += 1;
    let mut by: BTreeMap<u32, i32> = BTreeMap::new();
    for &(f, n) in sell {
        *by.entry(f).or_default() -= n;
    }
    for &(f, n) in buy {
        *by.entry(f).or_default() += n;
    }
    *by.entry(caps.0).or_default() += paid;
    by.retain(|_, n| *n != 0);
    if let (Some(store), Some(inv)) = (coop.characters.store(), sim.world.peek(stock).and_then(|s| s.inventory.as_ref())) {
        store.move_items(nvf_store::OWNER_CONTAINER, &super::stash::owner(stock.0), super::stash::rows_of(inv), vec![(who.to_string(), by.into_iter().collect())]);
        store.audit("barter", who, &format!("{merchant:#010X}: sold {sell:?}, bought {buy:?}, {paid} caps"));
    }
    info!("trade: {who} traded with {} ({merchant:#010X}): sold {} stacks, bought {}, {paid} caps", sim.ref_name(None, merchant).unwrap_or("?"), sell.len(), buy.len());
    Ok(())
}

/// The server's crafting (module notes): `Ok` made, else why not.
#[allow(clippy::too_many_arguments)]
fn craft(coop: &mut Coop, sim: &nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, id: u8, who: &str, recipe: u32, times: i32, uses: &[(u32, i32)], makes: &[(u32, i32)]) -> Result<(), String> {
    if !(1..=10_000).contains(&times) {
        return Err("That cannot be made".into());
    }
    let Some(rt) = script.and_then(|s| s.rt.as_mut()) else { return Err("The server is not ready".into()) };
    let Some(r) = rt.game.data.recipes.get(&FormId(recipe)) else {
        warn!("trade: {who} made {recipe:#010X}, no recipe here");
        return Err("No such recipe here".into());
    };
    let list = |l: &[(FormId, u32)]| l.iter().map(|&(f, k)| (f.0, k as i32)).collect::<Vec<_>>();
    let (ours_in, ours_out) = (list(&r.ingredients), list(&r.outputs));
    if ours_in != uses || ours_out != makes {
        warn!("trade: {who} made {:?} with {uses:?} into {makes:?}; the server's recipe is {ours_in:?} into {ours_out:?}: refused", r.name);
        return Err("That recipe is not the server's".into());
    }
    let scale = |l: &[(u32, i32)]| l.iter().map(|&(f, k)| (f, k.saturating_mul(times))).collect::<Vec<_>>();
    let (used, made) = (scale(&ours_in), scale(&ours_out));
    check_own(coop, &sim.world, id, who, &used, "used")?;
    for &(f, n) in &used {
        coop.characters.moved(id, f, -n);
    }
    for &(f, n) in &made {
        coop.characters.moved(id, f, n);
    }
    if let Some(store) = coop.characters.store() {
        store.audit("craft", who, &format!("{times} x {recipe:#010X}: used {used:?}, made {made:?}"));
    }
    info!("trade: {who} made {times} x {:?}", r.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_price_bound_pays_at_most_a_little_over_what_is_sold_less_half_what_is_bought() {
        assert_eq!(price_bound(100, 0, 1), 126);
        assert_eq!(price_bound(0, 100, 0), -50);
        // Buying an item worth 100 for 40 caps (paid -40) is under the floor; for 60 it is not.
        assert!(-40 > price_bound(0, 100, 0));
        assert!(-60 <= price_bound(0, 100, 0));
        // Selling junk worth nothing: a cap a unit.
        assert_eq!(price_bound(0, 0, 3), 3);
    }
}
