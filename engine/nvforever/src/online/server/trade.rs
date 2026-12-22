//! Barter and crafting made by an online server (private fork, docs/design/online-server.md
//! §18.3, phase P6): the server's world holds the merchants' goods, and a player's items
//! move by the server's word, not its own game's.
//!
//! - **A client** (`nvf_play::menu::OnlineTrade`): an accepted barter or a recipe made is
//!   asked of the server (`nvf_net::repl::Trade::Barter` / `Craft`) and moves nothing in
//!   its game until the answer: `Done` makes it there as the menu would have, `Refused`
//!   moves nothing and the menu says why.
//! - **The server** makes a barter only when the player's actor stands within
//!   reach of the merchant or of its terminal (`fnv_game::Game::merchant_in_reach`,
//!   §26.237), the merchant's goods are in the container the server's own world gives it (`nvf_play::menu::merchant_stock`), that
//!   container still holds what is bought and the caps it pays, and the caps paid are
//!   within [`most_paid`]. A barter is one operation (`server::ops`, stage 4): each side's
//!   lines made whole first (a form named twice is one total), the goods and caps checked
//!   against both the merchant's container and the player's character as a whole (a
//!   holder's whole outflow of each form) and moved together, at once, kept in the
//!   database as one (the container's rows, the character's, the operation's line). A
//!   recipe is made when the server's data has it with the same ingredients and outputs;
//!   its ingredients and outputs go on the stand-in, one operation too.
//! - A player's own side short of what its stand-in holds (what it sells, the caps it
//!   pays, a recipe's ingredients) is **refused** (stage 1; "unverified" before it).
//! - **Answered once saved**: `Done` goes when the database has the operation; a barter or
//!   recipe heard again (its serial, from the same session) is answered as the first and
//!   never made again.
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
//! - **The units of a barter** (§26.200): the player's game names the rows it sells and
//!   buys ([`Trade::Units`], each item's condition and mods) just before the barter; the
//!   server moves those units (`ops::take_rows`: the like ones it holds) and prices them
//!   as it holds them ([`rows_worth`]), so a worn item sold as a whole one is refused.
//!   The merchant's goods are told with their condition (`Stash::Units`), and a
//!   container's take and put name their units the same way.
//! - **A recipe's skill** (§26.198) is asked of the player's character on the server; a
//!   recipe made below it is refused. **What a sale fetches by the units held**
//!   ([`held_most`]): only logged and written to the audit for now, never refused.
//!
//! Not yet [design]: a recipe's conditions, a script's discount (`ShowBarterMenu`) and
//! SetBarterPriceMult, which run in the player's game. Log: `trade: ...`.
//!
//! The player's side, `trades_client`, is `online::client::trade` (online-server.md §26.156).

use crate::online::server::ops::{Command, Holder, Key, Live, Outcome, State};
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::online::ops::{normalize, Plan, Refusal};
use fnv_sim::FormId;
use nvf_net::repl::{self, Trade};
use std::collections::BTreeMap;
use nvf_play::menu::barter::{round_price, Prices};

/// The most one unit of `item` can be worth when a player sells it: its value at full
/// condition with every mod a weapon can carry (the server moves form and count, not the
/// units' condition and mods).
pub(super) fn unit_most(forms: &fnv_sim::forms::FormStore, item: u32) -> f32 {
    let v = forms.item(FormId(item)).and_then(|i| i.worth()).unwrap_or(0).max(0);
    (v + forms.mods_value(FormId(item), 0xFF).max(0)) as f32
}

/// What `n` units of `item` fetch at most by what `holder` (a player's stand-in) holds:
/// its `n` dearest units of it, each at its own condition and mods, times `sell_m` and
/// rounded as the menu rounds a line (§26.198). Units it does not hold fetch nothing.
pub(super) fn held_most(world: &fnv_sim::World<'_>, prices: &Prices, holder: FormId, sell_m: f32, item: u32, n: i32) -> f64 {
    let v = world.forms.item(FormId(item)).and_then(|i| i.worth()).unwrap_or(0).max(0);
    let groups = world.peek(holder).and_then(|s| s.inventory.as_ref()).into_iter().flat_map(|i| i.groups()).filter(|g| g.0 .0 == item);
    let mut units: Vec<(f32, i32)> = groups.map(|(_, e, k)| (prices.value_at(v, e.condition) + world.forms.mods_value(FormId(item), e.mods).max(0) as f32, k)).collect();
    units.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut left, mut sum) = (n.max(0), 0.0);
    for (value, k) in units {
        let take = k.clamp(0, left);
        sum += f64::from(round_price(value * sell_m)) * f64::from(take);
        left -= take;
        if left == 0 {
            break;
        }
    }
    sum
}

/// A barter's rows of units by form (`ops::UnitRow`).
pub(super) type FormRows = BTreeMap<u32, Vec<super::ops::UnitRow>>;
/// [`UNITS`]' table.
type Named = BTreeMap<(nvf_net::sessions::SessionId, u32), [Vec<nvf_net::repl::TradeUnit>; 2]>;

/// The units each player's next barter moves ([`Trade::Units`], §26.200), by session and
/// the barter's serial: sold, bought. One a session: a new one drops the old.
pub(super) static UNITS: std::sync::Mutex<Named> = std::sync::Mutex::new(BTreeMap::new());

/// A barter's rows of units by form, as `ops` takes them (mods, condition, count); `None`
/// when they do not add up to `whole` (the barter's own lines): a count below 1, a form
/// the barter does not name, or a total that is not the line's.
pub(super) fn rows_of(units: &[nvf_net::repl::TradeUnit], whole: &BTreeMap<u32, i64>) -> Option<FormRows> {
    let mut rows: FormRows = BTreeMap::new();
    for &(f, n, c, mods) in units {
        if n < 1 || !whole.contains_key(&f) {
            return None;
        }
        rows.entry(f).or_default().push((mods, repl::condition_of_unit(c), n));
    }
    let total = |f: &u32| rows.get(f).map_or(0, |r| r.iter().map(|x| i64::from(x.2)).sum::<i64>());
    whole.iter().all(|(f, &n)| total(f) == n).then_some(rows)
}

/// What the units `rows` of `holder` are worth at `mult` a unit of value, as the menu
/// rounds each: the very units `ops` will take (`ops::take_rows` on a copy of the
/// holder's items), each at its own condition and mods. `None`: no such holder.
pub(super) fn rows_worth(world: &fnv_sim::World<'_>, prices: &Prices, holder: FormId, mult: f32, rows: &FormRows) -> Option<f64> {
    let mut probe = world.peek(holder)?.inventory.clone()?;
    let mut sum = 0.0;
    for (&f, r) in rows {
        let v = world.forms.item(FormId(f)).and_then(|i| i.worth()).unwrap_or(0).max(0);
        let n = r.iter().map(|x| x.2).sum();
        for (e, k) in super::ops::take_rows(&mut probe, FormId(f), n, r) {
            let unit = prices.value_at(v, e.condition) + world.forms.mods_value(FormId(f), e.mods).max(0) as f32;
            sum += f64::from(round_price(unit * mult)) * f64::from(k);
        }
    }
    Some(sum)
}

/// The least one unit of `item` in `stock` is worth: the lowest condition the merchant
/// holds it at (an item without one taken as whole, which a menu prices at or above),
/// with its mods.
pub(super) fn unit_least(world: &fnv_sim::World<'_>, prices: &Prices, stock: FormId, item: u32) -> f32 {
    let v = world.forms.item(FormId(item)).and_then(|i| i.worth()).unwrap_or(0).max(0);
    let units = world.peek(stock).and_then(|s| s.inventory.as_ref()).into_iter().flat_map(|i| i.groups()).filter(|g| g.0 .0 == item);
    units.map(|(_, e, _)| prices.value_at(v, Some(e.condition.unwrap_or(1.0))) + world.forms.mods_value(FormId(item), e.mods).max(0) as f32).reduce(f32::min).unwrap_or(v as f32)
}

/// The most caps a player may be paid (negative: the least it pays) for selling `sell` and
/// buying `buy` out of `stock` at the multipliers `[buy, sell]` (module notes): each line
/// rounded as the menu rounds it (`nvf_play::menu::barter::balance`), and a cap for the
/// sum's rounding.
pub(super) fn most_paid(world: &fnv_sim::World<'_>, prices: &Prices, stock: FormId, [buy_m, sell_m]: [f32; 2], sell: &[(u32, i32)], buy: &[(u32, i32)]) -> i64 {
    let sold: f64 = sell.iter().map(|&(f, n)| f64::from(round_price(unit_most(world.forms, f) * sell_m)) * f64::from(n)).sum();
    let bought: f64 = buy.iter().map(|&(f, n)| f64::from(round_price(unit_least(world, prices, stock, f) * buy_m)) * f64::from(n)).sum();
    (sold - bought).round() as i64 + 1
}

/// The prices player `id` trades at with `merchant` (module notes): per unit of value,
/// `[buying, selling]`, by its character's Barter skill on the server and the merchant's
/// multipliers in the vendors file. Selling never fetches more than buying costs, so no
/// multiplier makes caps out of nothing.
pub(super) fn prices_for(chars: &crate::online::ServerCharacters, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, id: nvf_net::sessions::SessionId, actor: Option<FormId>, merchant: u32) -> Result<[f32; 2], String> {
    let skill = super::characters::as_character(&chars.characters, id, actor, rt, sim, |g| fnv_game::functions::actor_value_capped(g, FormId::PLAYER_REF, fnv_game::actor_values::BARTER))? as f32;
    let p = Prices::from_settings(sim.forms);
    let [vb, vs] = super::server::vendors::mults(merchant);
    let [sb, ss] = SCRIPT_MULTS.lock().ok().and_then(|m| m.get(&(id, merchant)).copied()).unwrap_or([1.0, 1.0]);
    let buy = p.buying(skill, 0) * vb * sb;
    let sell = (p.selling(skill, 0) * vs * ss).min(buy);
    Ok([buy, sell])
}

/// What the scripts' `barter_price` hook made of a player's prices with a merchant when the
/// barter opened (§26.63): factors on buying and selling, kept for its barters.
pub(super) static SCRIPT_MULTS: std::sync::Mutex<std::collections::BTreeMap<(nvf_net::sessions::SessionId, u32), [f32; 2]>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The `barter_price` hook on prices `[buy, sell]` just made (module notes): the prices sent.
pub(super) fn script_prices(scripts: Option<&mut super::scripting::Scripts>, who: nvf_lua::Who, id: nvf_net::sessions::SessionId, merchant: u32, [buy, sell]: [f32; 2]) -> [f32; 2] {
    let Some(sc) = scripts.filter(|s| s.hooks("barter_price")) else { return [buy, sell] };
    let (old_b, old_s) = SCRIPT_MULTS.lock().ok().and_then(|mut m| m.remove(&(id, merchant))).map_or((1.0, 1.0), |f| (f[0], f[1]));
    // The prices without the factor kept from before.
    let (base_b, base_s) = (buy / old_b, sell / old_s);
    let mut ask = |price: f32, buying: bool| match sc.hook(&nvf_lua::Hook::BarterPrice { who: who.clone(), merchant: format!("{merchant:08X}"), price: f64::from(price), buying }) {
        Some(nvf_lua::Answer::Number(n)) if n.is_finite() && n > 0.0 => (n as f32).clamp(0.001, 1000.0),
        _ => price,
    };
    let nb = ask(base_b, true);
    let ns = ask(base_s, false).min(nb);
    if let Ok(mut m) = SCRIPT_MULTS.lock() {
        m.retain(|(s, _), _| *s != id);
        if (nb, ns) != (base_b, base_s) {
            m.insert((id, merchant), [nb / base_b.max(1e-6), ns / base_s.max(1e-6)]);
        }
    }
    [nb, ns]
}

/// The server, each frame (module notes): the barter and crafting its players ask for.
pub fn trades_server(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut scripts: Option<NonSendMut<super::scripting::Scripts>>) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    if online_state.link.is_none() {
        online_state.repl.trade_in.clear();
        return;
    }
    // A world loading: the trades wait in their queue.
    let Some(sim) = sim.as_deref_mut() else { return };
    let heard = std::mem::take(&mut online_state.repl.trade_in);
    if heard.is_empty() {
        return;
    }
    for (id, m) in heard {
        let who = online_state.peers.of(id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {}", id.slot()));
        // A barter's or a recipe's own number (its serial, `server::ops`): heard again, it
        // is answered as the first and never made again.
        let key = |kind: &'static str, serial: u32| sessions.if_live(id).map(|session| Key { session, kind, serial });
        let keyed = match &m {
            Trade::Barter { serial, .. } => key("barter", *serial),
            Trade::Craft { serial, .. } => key("craft", *serial),
            _ => None,
        };
        if let Some(e) = keyed.and_then(|k| persist.ops.seen(&k)) {
            info!("trade: {who}'s trade #{} heard again: {:?}", keyed.map_or(0, |k| k.serial), e.state);
            if let (State::Saved | State::Refused(_), Some(r), Some(link)) = (&e.state, &e.reply, online_state.link.as_ref()) {
                link.send_to(id, r.clone());
            }
            continue;
        }
        let (serial, answer) = match m {
            Trade::Barter { serial, merchant, stock, sell, buy, paid } => {
                let actor = online_state.peers.stand_in(id);
                let answer = barter(online_state, chars, &mut persist, &sessions, sim, script.as_deref_mut(), (id, keyed, serial), &who, actor, (merchant, stock), &sell, &buy, paid);
                (serial, answer)
            }
            Trade::Craft { serial, recipe, times, uses, makes } => (serial, craft(online_state, chars, &mut persist, &sessions, sim, script.as_deref_mut(), (id, keyed, serial), &who, recipe, times, &uses, &makes)),
            Trade::Open { merchant, stock } => {
                let actor = online_state.peers.stand_in(id);
                match open(chars, sim, script.as_deref_mut(), id, actor, merchant) {
                    Ok((own, prices)) => {
                        let w = super::scripting::who(online_state, &sessions, id);
                        let [buy, sell] = script_prices(scripts.as_deref_mut(), w, id, merchant, prices);
                        if own != stock {
                            info!("trade: {who}'s game has {merchant:#010X}'s goods in {stock:#010X}, the server's are in {own:#010X}");
                        }
                        info!("trade: {who} opened barter with {} ({merchant:#010X}): buying {buy:.3}, selling {sell:.3} a unit of value", sim.ref_name(None, merchant).unwrap_or("?"));
                        if let Some(session) = sessions.if_live(id) {
                            online_state.stash.watch(own, session);
                        }
                        if let Some(link) = online_state.link.as_ref() {
                            link.send_to(id, repl::pack_trade(&Trade::Prices { merchant, stock: own, buy, sell }));
                        }
                    }
                    Err(why) => {
                        warn!("trade: {who} opened barter with {merchant:#010X}: nothing sent ({why})");
                        // The menu waits for goods that will not come: the player is told
                        // (§26.230).
                        if let Some(link) = online_state.link.as_ref() {
                            let l = online_state.langs.get(&id).map_or(super::server::lang::ENGLISH, String::as_str);
                            link.send_to(id, repl::pack_notice(&super::server::lang::text(l, "trade.no-goods", &[])));
                        }
                    }
                }
                continue;
            }
            Trade::Units { serial, sold, bought } => {
                if let (Some(session), Ok(mut u)) = (sessions.if_live(id), UNITS.lock()) {
                    u.retain(|(s, _), _| *s != session && sessions.if_live(*s).is_some());
                    u.insert((session, serial), [sold, bought]);
                }
                continue;
            }
            Trade::Done { .. } | Trade::Refused { .. } | Trade::Prices { .. } | Trade::Restocked { .. } => continue,
        };
        // Made: its `Done` goes once the database has it (`server::ops`). Refused: at once.
        let Err(why) = answer else { continue };
        info!("trade: {who}'s trade refused: {why}");
        let reply = repl::pack_trade(&Trade::Refused { serial, why: why.clone() });
        if let Some(k) = keyed {
            persist.ops.remember(k, why, Some(reply.clone()));
        }
        if let Some(link) = online_state.link.as_ref() {
            link.send_to(id, reply);
        }
    }
}

/// A refusal of an operation in the words a player is shown, `whose` side short (module
/// notes).
pub(super) fn refused_in_words(why: &Refusal<Holder>, stock: Option<FormId>) -> &'static str {
    match why {
        Refusal::Short { holder: Holder::Player(_), .. } => "You do not have that",
        Refusal::Short { holder, form, .. } if Some(*holder) == stock.map(Holder::Container) && *form == nvf_play::menu::model::CAPS.0 => "The merchant does not have the caps",
        Refusal::Short { .. } => "The merchant no longer has that",
        Refusal::Unknown { .. } => "No such item here",
        _ => "That trade cannot be made",
    }
}

/// A barter menu opened (module notes): the server's container of `merchant`'s goods
/// (made now if no player stood near it yet) and the player's prices.
pub(super) fn open(chars: &crate::online::ServerCharacters, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, id: nvf_net::sessions::SessionId, actor: Option<FormId>, merchant: u32) -> Result<(u32, [f32; 2]), String> {
    let actor = actor.ok_or("no body for the player here yet")?;
    let script = script.ok_or("the server is not ready")?;
    let rt = script.rt.as_ref().ok_or("the server is not ready")?;
    // The reach read from the server's world itself (stage 5).
    rt.game.merchant_in_reach(&sim.world, actor, FormId(merchant)).map_err(|e| format!("out of reach: {e}"))?;
    let stock = nvf_play::menu::merchant_stock(Some(&mut *script), sim, FormId(merchant));
    sim.world.get(stock).map_err(|e| format!("{e:?}"))?;
    let rt = script.rt.as_mut().ok_or("the server is not ready")?;
    let mults = prices_for(chars, sim, rt, id, Some(actor), merchant)?;
    Ok((stock.0, mults))
}

/// The server's barter (module notes): `Ok` made, else why not.
#[allow(clippy::too_many_arguments)]
pub(super) fn barter(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, (id, key, serial): (nvf_net::sessions::SessionId, Option<Key>, u32), who: &str, actor: Option<FormId>, (merchant, stock): (u32, u32), sell: &[(u32, i32)], buy: &[(u32, i32)], paid: i32) -> Result<(), String> {
    let refuse = |why: &str| Err(why.to_string());
    // Each side's lines made whole first: a form named twice is one total (module notes).
    let whole = |lines: &[(u32, i32)]| if lines.is_empty() { Ok(BTreeMap::new()) } else { normalize::<Holder>(lines) };
    let (Ok(sold), Ok(bought)) = (whole(sell), whole(buy)) else { return refuse("That trade cannot be made") };
    if sold.is_empty() && bought.is_empty() {
        return refuse("That trade cannot be made");
    }
    let lines = |m: &BTreeMap<u32, i64>| m.iter().map(|(&f, &n)| (f, n.min(i64::from(i32::MAX)) as i32)).collect::<Vec<_>>();
    let (sell, buy) = (lines(&sold), lines(&bought));
    let (sell, buy) = (sell.as_slice(), buy.as_slice());
    let Some(actor) = actor else { return refuse("No body for you here yet") };
    let Some(script) = script else { return refuse("The server is not ready") };
    // The reach read from the server's world itself (stage 5).
    let reach = script.rt.as_ref().map(|rt| rt.game.merchant_in_reach(&sim.world, actor, FormId(merchant)));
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
    let Some(rt) = script.rt.as_mut() else { return refuse("The server is not ready") };
    let mults = match prices_for(chars, sim, rt, id, Some(actor), merchant) {
        Ok(m) => m,
        Err(why) => {
            info!("trade: {who}'s prices: {why}");
            return refuse("Your character is not ready on the server");
        }
    };
    // The units the player's game named for this barter (§26.200): moved as named and
    // priced as the server holds them. Without them (an older game, a bot): any units, at
    // the bounds.
    let named = key.and_then(|k| UNITS.lock().ok().and_then(|mut u| u.remove(&(k.session, serial))));
    let rows = match &named {
        Some([s, b]) => match (rows_of(s, &sold), rows_of(b, &bought)) {
            (Some(s), Some(b)) => Some([s, b]),
            _ => {
                warn!("trade: {who}'s barter names units that are not its lines: refused");
                return refuse("That trade cannot be made");
            }
        },
        None => None,
    };
    let prices = Prices::from_settings(sim.forms);
    let by_units = rows.as_ref().and_then(|[s, b]| Some((rows_worth(&sim.world, &prices, actor, mults[1], s)?, rows_worth(&sim.world, &prices, stock, mults[0], b)?)));
    let most = match by_units {
        // A cap for the sum's rounding and a hundredth for a condition told a frame late.
        Some((fetch, cost)) => (fetch * 1.01 - cost).round() as i64 + 1,
        None => most_paid(&sim.world, &prices, stock, mults, sell, buy),
    };
    if i64::from(paid) > most {
        warn!("trade: {who} asked {paid} caps (the server's prices allow {most}: buying {:.3}, selling {:.3}) for {sell:?}, buying {buy:?}: refused", mults[0], mults[1]);
        if let Some(store) = chars.characters.store() {
            store.audit("refused", who, &format!("barter at {merchant:#010X}: {paid} caps, at most {most} at the server's prices"));
        }
        // With its units named, the price parts only by their condition: said so.
        return refuse(if by_units.is_some() { "Not the price of those items as the server holds them" } else { "That is not the merchant's price" });
    }
    // What the stand-in's own units fetch (§26.198): the condition and mods the server
    // holds them at. Only said for now: a player's game keeps its units' condition
    // itself (a repair is not the server's yet), so the two may part honestly.
    if by_units.is_none() {
        let held: f64 = sell.iter().map(|&(f, n)| held_most(&sim.world, &prices, actor, mults[1], f, n)).sum();
        let bought: f64 = buy.iter().map(|&(f, n)| f64::from(round_price(unit_least(&sim.world, &prices, stock, f) * mults[0])) * f64::from(n)).sum();
        let by_held = (held - bought).round() as i64 + 1;
        if i64::from(paid) > by_held {
            warn!("trade: {who} is paid {paid} caps for {sell:?}, buying {buy:?}; the units its character holds on the server fetch {by_held} (made: the limit is {most})");
            if let Some(store) = chars.characters.store() {
                store.audit("noted", who, &format!("barter at {merchant:#010X}: {paid} caps, {by_held} by the condition of the units held"));
            }
        }
    }
    // One operation (`server::ops`): what the player sells and the caps it pays out of
    // its character into the merchant's goods, what it buys and the caps it is paid the
    // other way, checked whole against both sides (a holder's whole outflow of each form)
    // and made at once; its `Done` once the database has it.
    let (player, goods) = (Holder::Player(id), Holder::Container(stock));
    let mut plan = Plan::new();
    plan.moving(player, goods, &sold).moving(goods, player, &bought);
    if paid > 0 {
        plan.take(goods, caps.0, i64::from(paid)).give(player, caps.0, i64::from(paid));
    } else if paid < 0 {
        plan.take(player, caps.0, -i64::from(paid)).give(goods, caps.0, -i64::from(paid));
    }
    let detail = format!("{merchant:#010X}: sold {sell:?}, bought {buy:?}, {paid} caps");
    let mut cmd = Command::new("barter", who, detail, plan).keyed(key).reply(repl::pack_trade(&Trade::Done { serial }));
    if let Some([s, b]) = &rows {
        for (holder, side) in [(player, s), (goods, b)] {
            for (&f, r) in side {
                for &(mods, condition, n) in r {
                    cmd = cmd.units(holder, f, mods, condition, n);
                }
            }
        }
    }
    let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
    match persist.ops.execute(&mut live, cmd) {
        Outcome::Done(_) => {}
        Outcome::Repeat(_) => return Ok(()),
        Outcome::Refused(why) => {
            warn!("trade: {who}'s barter at {merchant:#010X} refused: {why}");
            if matches!(why, Refusal::Short { holder: Holder::Player(_), .. }) {
                if let Some(store) = chars.characters.store() {
                    store.audit("refused", who, &format!("barter at {merchant:#010X}: {why}"));
                }
            }
            return refuse(refused_in_words(&why, Some(stock)));
        }
    }
    // With no session to answer once saved (none known), it is answered now.
    if key.is_none() {
        if let Some(link) = online_state.link.as_ref() {
            link.send_to(id, repl::pack_trade(&Trade::Done { serial }));
        }
    }
    online_state.stash.moves += 1;
    // Every player with this merchant's menu open sees the goods as they are now.
    online_state.stash.touched(stock.0, false);
    info!("trade: {who} traded with {} ({merchant:#010X}): sold {} stacks, bought {}, {paid} caps (at most {most})", sim.ref_name(None, merchant).unwrap_or("?"), sell.len(), buy.len());
    Ok(())
}

/// The server's crafting (module notes): `Ok` made, else why not.
#[allow(clippy::too_many_arguments)]
pub(super) fn craft(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, script: Option<&mut nvf_play::script::ScriptState>, (id, key, serial): (nvf_net::sessions::SessionId, Option<Key>, u32), who: &str, recipe: u32, times: i32, uses: &[(u32, i32)], makes: &[(u32, i32)]) -> Result<(), String> {
    if !(1..=10_000).contains(&times) {
        return Err("That cannot be made".into());
    }
    let Some(rt) = script.and_then(|s| s.rt.as_mut()) else { return Err("The server is not ready".into()) };
    let data = rt.game.data;
    let Some(r) = data.recipes.get(&FormId(recipe)) else {
        warn!("trade: {who} made {recipe:#010X}, no recipe here");
        return Err("No such recipe here".into());
    };
    let list = |l: &[(FormId, u32)]| l.iter().map(|&(f, k)| (f.0, k as i32)).collect::<Vec<_>>();
    let (ours_in, ours_out) = (list(&r.ingredients), list(&r.outputs));
    if ours_in != uses || ours_out != makes {
        warn!("trade: {who} made {:?} with {uses:?} into {makes:?}; the server's recipe is {ours_in:?} into {ours_out:?}: refused", r.name);
        return Err("That recipe is not the server's".into());
    }
    // The recipe's skill, of the player's character on the server (§26.198).
    if let Some((code, level)) = r.skill.filter(|&(_, level)| level > 0) {
        let actor = online_state.peers.stand_in(id);
        match super::characters::as_character(&chars.characters, id, actor, rt, sim, |g| fnv_game::functions::actor_value_capped(g, FormId::PLAYER_REF, code)) {
            Ok(has) if has + 0.5 >= f64::from(level) => {}
            Ok(has) => {
                warn!("trade: {who} made {:?} with its skill at {has:.0}, the recipe asks {level}: refused", r.name);
                if let Some(store) = chars.characters.store() {
                    store.audit("refused", who, &format!("craft {recipe:#010X}: skill {has:.0} of {level}"));
                }
                return Err("Your skill is too low for that".into());
            }
            Err(why) => {
                info!("trade: {who}'s skill for {:?}: {why}", r.name);
                return Err("Your character is not ready on the server".into());
            }
        }
    }
    let scale = |l: &[(u32, i32)]| l.iter().map(|&(f, k)| (f, k.saturating_mul(times))).collect::<Vec<_>>();
    let (used, made) = (scale(&ours_in), scale(&ours_out));
    let name = r.name.clone();
    // One operation: the ingredients (made whole, a form named twice is one total) off
    // the character and the outputs on it, at once; its `Done` once the database has it.
    let (Ok(used_whole), Ok(made_whole)) = (normalize::<Holder>(&used), normalize::<Holder>(&made)) else { return Err("That cannot be made".into()) };
    let mut plan = Plan::new();
    for (&f, &n) in &used_whole {
        plan.take(Holder::Player(id), f, n);
    }
    for (&f, &n) in &made_whole {
        plan.give(Holder::Player(id), f, n);
    }
    let detail = format!("{times} x {recipe:#010X}: used {used:?}, made {made:?}");
    let cmd = Command::new("craft", who, detail, plan).keyed(key).reply(repl::pack_trade(&Trade::Done { serial }));
    let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
    match persist.ops.execute(&mut live, cmd) {
        Outcome::Done(_) | Outcome::Repeat(_) => {}
        Outcome::Refused(why) => {
            warn!("trade: {who} made {times} x {name:?}: refused ({why})");
            if let Some(store) = chars.characters.store() {
                store.audit("refused", who, &format!("craft {recipe:#010X}: {why}"));
            }
            return Err(refused_in_words(&why, None).into());
        }
    }
    if key.is_none() {
        if let Some(link) = online_state.link.as_ref() {
            link.send_to(id, repl::pack_trade(&Trade::Done { serial }));
        }
    }
    info!("trade: {who} made {times} x {name:?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use nvf_play::menu::barter::Prices;

    #[test]
    fn selling_never_fetches_more_than_buying_costs_at_any_skill() {
        let p = Prices::default();
        for skill in [0.0, 25.0, 50.0, 100.0] {
            assert!(p.selling(skill, 0) <= p.buying(skill, 0));
        }
    }
}
