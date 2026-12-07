//! Barter and crafting made by an online server (private fork, docs/design/online-server.md
//! §18.3, phase P6): the server's world holds the merchants' goods, and a player's items
//! move by the server's word, not its own game's.
//!
//! - **A client** (`nvf_play::menu::OnlineTrade`): an accepted barter or a recipe made is
//!   asked of the server (`nvf_net::repl::Trade::Barter` / `Craft`) and moves nothing in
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
//! - **The merchant's goods and prices** (§26.35): a client's barter menu opening tells the
//!   server ([`Trade::Open`]); the server sends the goods it holds as a shared container's
//!   view (`online::stash`, again whenever they change: another player's trade, a
//!   restock) and its prices ([`Trade::Prices`]: per unit of value, by the Barter skill of
//!   the player's character on the server, `fBarterBuyBase` and the rest, and the
//!   merchant's multipliers in the server's vendors file, `server::vendors`), which the
//!   menu takes in place of its own game's (its price tweaks off). A barter is made only
//!   at those prices: the caps paid at most what the items sold fetch at full condition
//!   with every mod they can carry, less what the items bought cost at the lowest
//!   condition the merchant holds them at ([`most_paid`]).
//!
//! Not yet [design]: an item's condition and mods (the server moves form and count; the
//! view lists the merchant's goods whole), the player's skill for a recipe's requirement,
//! a script's discount (`ShowBarterMenu`) and SetBarterPriceMult, which run in the
//! player's game. Log: `trade: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Trade};
use std::collections::BTreeMap;

use nvf_play::menu::barter::{round_price, Prices};

/// The most one unit of `item` can be worth when a player sells it: its value at full
/// condition with every mod a weapon can carry (the server moves form and count, not the
/// units' condition and mods).
fn unit_most(forms: &fnv_sim::forms::FormStore, item: u32) -> f32 {
    let v = forms.item(FormId(item)).and_then(|i| i.worth()).unwrap_or(0).max(0);
    (v + forms.mods_value(FormId(item), 0xFF).max(0)) as f32
}

/// The least one unit of `item` in `stock` is worth: the lowest condition the merchant
/// holds it at (an item without one taken as whole, which a menu prices at or above),
/// with its mods.
fn unit_least(world: &fnv_sim::World<'_>, prices: &Prices, stock: FormId, item: u32) -> f32 {
    let v = world.forms.item(FormId(item)).and_then(|i| i.worth()).unwrap_or(0).max(0);
    let units = world.peek(stock).and_then(|s| s.inventory.as_ref()).into_iter().flat_map(|i| i.groups()).filter(|g| g.0 .0 == item);
    units.map(|(_, e, _)| prices.value_at(v, Some(e.condition.unwrap_or(1.0))) + world.forms.mods_value(FormId(item), e.mods).max(0) as f32).reduce(f32::min).unwrap_or(v as f32)
}

/// The most caps a player may be paid (negative: the least it pays) for selling `sell` and
/// buying `buy` out of `stock` at the multipliers `[buy, sell]` (module notes): each line
/// rounded as the menu rounds it (`nvf_play::menu::barter::balance`), and a cap for the
/// sum's rounding.
fn most_paid(world: &fnv_sim::World<'_>, prices: &Prices, stock: FormId, [buy_m, sell_m]: [f32; 2], sell: &[(u32, i32)], buy: &[(u32, i32)]) -> i64 {
    let sold: f64 = sell.iter().map(|&(f, n)| f64::from(round_price(unit_most(world.forms, f) * sell_m)) * f64::from(n)).sum();
    let bought: f64 = buy.iter().map(|&(f, n)| f64::from(round_price(unit_least(world, prices, stock, f) * buy_m)) * f64::from(n)).sum();
    (sold - bought).round() as i64 + 1
}

/// The prices player `id` trades at with `merchant` (module notes): per unit of value,
/// `[buying, selling]`, by its character's Barter skill on the server and the merchant's
/// multipliers in the vendors file. Selling never fetches more than buying costs, so no
/// multiplier makes caps out of nothing.
fn prices_for(online_state: &OnlineState, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, id: u8, actor: Option<FormId>, merchant: u32) -> Result<[f32; 2], String> {
    let skill = super::characters::as_character(&online_state.characters, id, actor, rt, sim, |g| fnv_game::functions::actor_value_capped(g, FormId::PLAYER_REF, fnv_game::actor_values::BARTER))? as f32;
    let p = Prices::from_settings(sim.forms);
    let [vb, vs] = super::server::vendors::mults(merchant);
    let buy = p.buying(skill, 0) * vb;
    let sell = (p.selling(skill, 0) * vs).min(buy);
    Ok([buy, sell])
}

/// A player's game, each frame (module notes): its barter and crafting asked of the
/// server, and the server's answers taken.
pub fn trades_client(mut online_state: ResMut<OnlineState>, mut online: Option<ResMut<nvf_play::menu::OnlineTrade>>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.trade_in);
    let on = online_state.server_heard();
    let Some(ot) = online.as_deref_mut() else { return };
    ot.on = on;
    let Some(link) = online_state.link.as_ref().filter(|_| on) else { return };
    {
        for (serial, ask) in std::mem::take(&mut ot.asks) {
            // What it takes from the player, its own game's moves once the server says
            // Done: no use of its own (`holdings`).
            let takes: Vec<(u32, i32)> = match &ask {
                nvf_play::menu::TradeAsk::Barter { sell, paid, .. } => sell.iter().copied().chain((*paid < 0).then_some((nvf_play::menu::model::CAPS.0, -*paid))).collect(),
                nvf_play::menu::TradeAsk::Craft { times, uses, .. } => uses.iter().map(|&(f, n)| (f, n.saturating_mul(*times as i32))).collect(),
            };
            online_state.characters.trade_takes.insert(serial, takes);
            let m = match ask {
                nvf_play::menu::TradeAsk::Barter { merchant, stock, sell, buy, paid } => Trade::Barter { serial, merchant, stock, sell, buy, paid },
                nvf_play::menu::TradeAsk::Craft { recipe, times, uses, makes } => Trade::Craft { serial, recipe, times: times.min(i32::MAX as u32) as i32, uses, makes },
            };
            link.send_reliable(None, repl::pack_trade(&m));
        }
        for (_, m) in heard {
            match m {
                Trade::Done { serial } => {
                    for (f, n) in online_state.characters.trade_takes.remove(&serial).unwrap_or_default() {
                        online_state.characters.excuse(f, n);
                    }
                    ot.answers.push((serial, None));
                }
                Trade::Refused { serial, why } => {
                    online_state.characters.trade_takes.remove(&serial);
                    ot.answers.push((serial, Some(why)));
                }
                Trade::Prices { merchant, stock, buy, sell } => {
                    info!("trade: the server's prices with {merchant:#010X} (goods in {stock:#010X}): buying {buy:.3}, selling {sell:.3}");
                    ot.prices.push((merchant, [buy, sell]));
                }
                Trade::Restocked { stock } => online_state.stash.heard_restock(stock),
                _ => {}
            }
        }
    }
}

/// The server, each frame (module notes): the barter and crafting its players ask for.
pub fn trades_server(mut online_state: ResMut<OnlineState>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, progress: Option<Res<nvf_play::online::progress::OnlineProgress>>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.trade_in);
    if online_state.link.is_none() {
        return;
    }
    if heard.is_empty() {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    for (id, m) in heard {
        let who = online_state.peers.get(&id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {id}"));
        let (serial, answer) = match m {
            Trade::Barter { serial, merchant, stock, sell, buy, paid } => {
                let actor = progress.as_deref().and_then(|p| p.peer_actors.get(&id).copied());
                let answer = barter(online_state, sim, script.as_deref_mut(), id, &who, actor, (merchant, stock), &sell, &buy, paid);
                (serial, answer)
            }
            Trade::Craft { serial, recipe, times, uses, makes } => (serial, craft(online_state, sim, script.as_deref_mut(), id, &who, recipe, times, &uses, &makes)),
            Trade::Open { merchant, stock } => {
                let actor = progress.as_deref().and_then(|p| p.peer_actors.get(&id).copied());
                match open(online_state, sim, script.as_deref_mut(), id, actor, merchant) {
                    Ok((own, [buy, sell])) => {
                        if own != stock {
                            info!("trade: {who}'s game has {merchant:#010X}'s goods in {stock:#010X}, the server's are in {own:#010X}");
                        }
                        info!("trade: {who} opened barter with {} ({merchant:#010X}): buying {buy:.3}, selling {sell:.3} a unit of value", sim.ref_name(None, merchant).unwrap_or("?"));
                        online_state.stash.watch(own, id);
                        if let Some(link) = online_state.link.as_ref() {
                            link.send_reliable(Some(id), repl::pack_trade(&Trade::Prices { merchant, stock: own, buy, sell }));
                        }
                    }
                    Err(why) => info!("trade: {who} opened barter with {merchant:#010X}: nothing sent ({why})"),
                }
                continue;
            }
            Trade::Done { .. } | Trade::Refused { .. } | Trade::Prices { .. } | Trade::Restocked { .. } => continue,
        };
        let reply = match answer {
            Ok(()) => Trade::Done { serial },
            Err(why) => {
                info!("trade: {who}'s trade refused: {why}");
                Trade::Refused { serial, why }
            }
        };
        if let Some(link) = online_state.link.as_ref() {
            link.send_reliable(Some(id), repl::pack_trade(&reply));
        }
    }
}

/// A barter menu opened (module notes): the server's container of `merchant`'s goods
/// (made now if no player stood near it yet) and the player's prices.
fn open(online_state: &OnlineState, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, id: u8, actor: Option<FormId>, merchant: u32) -> Result<(u32, [f32; 2]), String> {
    let actor = actor.ok_or("no body for the player here yet")?;
    let script = script.ok_or("the server is not ready")?;
    let rt = script.rt.as_mut().ok_or("the server is not ready")?;
    nvf_play::script::with_world(rt, sim, |rt| rt.game.in_reach(actor, FormId(merchant))).map_err(|e| format!("out of reach: {e}"))?;
    let stock = nvf_play::menu::merchant_stock(Some(&mut *script), sim, FormId(merchant));
    sim.world.get(stock).map_err(|e| format!("{e:?}"))?;
    let rt = script.rt.as_mut().ok_or("the server is not ready")?;
    let mults = prices_for(online_state, sim, rt, id, Some(actor), merchant)?;
    Ok((stock.0, mults))
}

/// A player's own items short of what its stand-in holds: refused (module notes).
fn check_own(online_state: &OnlineState, world: &fnv_sim::World<'_>, id: u8, who: &str, items: &[(u32, i32)], what: &str) -> Result<(), String> {
    for &(f, n) in items {
        let has = super::characters::held(online_state, world, id, f).ok_or("Your character is not ready on the server")?;
        if has < n {
            warn!("trade: {who} {what} {n} of {f:#010X}, the server holds {has}: refused");
            if let Some(store) = online_state.characters.store() {
                store.audit("refused", who, &format!("{what} {n} of {f:#010X}, {has} held"));
            }
            return Err("You do not have that".into());
        }
    }
    Ok(())
}

/// The server's barter (module notes): `Ok` made, else why not.
#[allow(clippy::too_many_arguments)]
fn barter(online_state: &mut OnlineState, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, id: u8, who: &str, actor: Option<FormId>, (merchant, stock): (u32, u32), sell: &[(u32, i32)], buy: &[(u32, i32)], paid: i32) -> Result<(), String> {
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
    let own = nvf_play::menu::merchant_stock(Some(&mut *script), sim, FormId(merchant));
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
    let Some(rt) = script.rt.as_mut() else { return refuse("The server is not ready") };
    let mults = match prices_for(online_state, sim, rt, id, Some(actor), merchant) {
        Ok(m) => m,
        Err(why) => {
            info!("trade: {who}'s prices: {why}");
            return refuse("Your character is not ready on the server");
        }
    };
    let most = most_paid(&sim.world, &Prices::from_settings(sim.forms), stock, mults, sell, buy);
    if i64::from(paid) > most {
        warn!("trade: {who} asked {paid} caps (the server's prices allow {most}: buying {:.3}, selling {:.3}) for {sell:?}, buying {buy:?}: refused", mults[0], mults[1]);
        if let Some(store) = online_state.characters.store() {
            store.audit("refused", who, &format!("barter at {merchant:#010X}: {paid} caps, at most {most} at the server's prices"));
        }
        return refuse("That is not the merchant's price");
    }
    check_own(online_state, &sim.world, id, who, sell, "sold")?;
    if paid < 0 {
        check_own(online_state, &sim.world, id, who, &[(caps.0, -paid)], "paid")?;
    }
    // Made: the merchant's container, then the player's stand-in.
    for &(f, n) in sell {
        sim.world.add_item(stock, FormId(f), n).map_err(|e| format!("{e:?}"))?;
        online_state.characters.moved(id, f, -n);
    }
    for &(f, n) in buy {
        let took = sim.world.remove_item(stock, FormId(f), n).unwrap_or(0);
        online_state.characters.moved(id, f, took);
    }
    match paid {
        p if p > 0 => {
            let took = sim.world.remove_item(stock, caps, p).unwrap_or(0);
            online_state.characters.moved(id, caps.0, took);
        }
        p if p < 0 => {
            sim.world.add_item(stock, caps, -p).map_err(|e| format!("{e:?}"))?;
            online_state.characters.moved(id, caps.0, p);
        }
        _ => {}
    }
    online_state.stash.moves += 1;
    let mut by: BTreeMap<u32, i32> = BTreeMap::new();
    for &(f, n) in sell {
        *by.entry(f).or_default() -= n;
    }
    for &(f, n) in buy {
        *by.entry(f).or_default() += n;
    }
    *by.entry(caps.0).or_default() += paid;
    by.retain(|_, n| *n != 0);
    if let (Some(store), Some(inv)) = (online_state.characters.store(), sim.world.peek(stock).and_then(|s| s.inventory.as_ref())) {
        store.move_items(nvf_store::OWNER_CONTAINER, &super::stash::owner(stock.0), super::stash::rows_of(inv), vec![(who.to_string(), by.into_iter().collect())]);
        store.audit("barter", who, &format!("{merchant:#010X}: sold {sell:?}, bought {buy:?}, {paid} caps"));
    }
    // Every player with this merchant's menu open sees the goods as they are now.
    online_state.stash.touched(stock.0, false);
    info!("trade: {who} traded with {} ({merchant:#010X}): sold {} stacks, bought {}, {paid} caps (at most {most})", sim.ref_name(None, merchant).unwrap_or("?"), sell.len(), buy.len());
    Ok(())
}

/// The server's crafting (module notes): `Ok` made, else why not.
#[allow(clippy::too_many_arguments)]
fn craft(online_state: &mut OnlineState, sim: &nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, id: u8, who: &str, recipe: u32, times: i32, uses: &[(u32, i32)], makes: &[(u32, i32)]) -> Result<(), String> {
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
    check_own(online_state, &sim.world, id, who, &used, "used")?;
    for &(f, n) in &used {
        online_state.characters.moved(id, f, -n);
    }
    for &(f, n) in &made {
        online_state.characters.moved(id, f, n);
    }
    if let Some(store) = online_state.characters.store() {
        store.audit("craft", who, &format!("{times} x {recipe:#010X}: used {used:?}, made {made:?}"));
    }
    info!("trade: {who} made {times} x {:?}", r.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selling_never_fetches_more_than_buying_costs_at_any_skill() {
        let p = Prices::default();
        for skill in [0.0, 25.0, 50.0, 100.0] {
            assert!(p.selling(skill, 0) <= p.buying(skill, 0));
        }
    }
}
