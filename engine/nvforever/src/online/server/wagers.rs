//! The server's side of [`crate::online::wagers`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::wagers::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl;
use nvf_play::online::minigames::tables::game;
use nvf_play::wager::{Payer, TRADE};
use nvf_net::sessions::SessionId;

/// The most caps a stake against the house may be [design: the games' own bets are tens].
pub(super) const HOUSE_STAKE: i64 = 2000;

/// How long a stake stays up, and how long a win waits for a stake still on its way (another
/// player's message), seconds [design].
pub(super) const STAKE_KEEP: f32 = 2.0 * 3600.0;

pub(super) const WAIT: f32 = 5.0;

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn wagers_server(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    tables: Option<ResMut<nvf_play::online::minigames::tables::Tables>>,
) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let now = time.elapsed_secs();
    let heard = std::mem::take(&mut online_state.repl.wager_in);
    if online_state.link.is_none() {
        chars.ledger = Ledger::default();
        return;
    }
    // The players here: each live session with its stand-in.
    let here: Vec<SessionId> = sessions.iter().filter(|e| e.closing.is_none() && online_state.peers.of(e.id).is_some()).map(|e| e.id).collect();
    let l = &mut chars.ledger;
    if let Some(mut t) = tables {
        // The table's rolls name their player by its public id (§26.57): its session now.
        l.rolls.extend(t.rolls.drain(..).filter_map(|p| Some((sessions.by_public(p.player)?, game::SLOTS, i64::from(p.bet), i64::from(p.bet) * i64::from(p.multiple)))));
        // A roulette spin replaces the player's spin not paid before it (a lost answer).
        for p in t.roulette_pays.drain(..) {
            let Some(id) = sessions.by_public(p.player) else { continue };
            l.rolls.retain(|r| !(r.0 == id && r.1 == game::ROULETTE));
            l.rolls.push((id, game::ROULETTE, i64::from(p.bet), i64::from(p.pay)));
        }
    }
    l.rolls.retain(|r| here.contains(&r.0));
    // A player gone leaves its stakes to those it played.
    l.open.retain(|s| now - s.at < STAKE_KEEP && (s.id.is_some_and(|i| here.contains(&i)) || s.with.iter().any(|w| here.contains(w))));
    for s in l.open.iter_mut().filter(|s| s.id.is_some_and(|i| !here.contains(&i))) {
        s.id = None;
    }
    let mut due: Vec<(SessionId, repl::Wager, f32)> = heard.into_iter().map(|(id, w)| (id, w, now)).collect();
    due.extend(std::mem::take(&mut l.waiting));
    due.retain(|d| here.contains(&d.0));
    if due.is_empty() {
        // The book's own changes (stakes run out, players gone), kept.
        if let Some(sim) = sim.as_deref_mut() {
            keep_book(online_state, chars, &mut persist, &sessions, &mut sim.world);
        }
        return;
    }
    // A world or its scripts loading: the stakes wait with those waiting already.
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else {
        chars.ledger.waiting.extend(due);
        return;
    };
    for (id, w, since) in due {
        let who = sessions.name(id).unwrap_or("?").to_string();
        // What is up at that game before it, for the scripts' `casino_win`.
        let staked = payer_of(w.payer).map_or(0, |p| chars.ledger.up(id, w.game, p, if matches!(p, Payer::Casino | Payer::Npc) { w.place } else { 0 }));
        match one(online_state, chars, &mut persist, &sessions, sim, rt, id, &who, &w, now) {
            Ok(Some(line)) => {
                info!("wagers: {who} {line}");
                // A trade's money goes through the book too, and is no bet.
                if w.game != TRADE && w.change != 0 {
                    super::scripting::casino(super::scripting::who(online_state, &sessions, id), &w, staked);
                }
                if let Some(store) = chars.characters.store() {
                    store.audit("wager", &who, &line);
                }
            }
            Ok(None) => {}
            Err(why) if why == LATE && now - since < WAIT => chars.ledger.waiting.push((id, w, since)),
            Err(why) => {
                warn!("wagers: {who}: {} of {:#010X} ({}) refused: {why}", w.change, w.item, word(w.game));
                if let Some(store) = chars.characters.store() {
                    store.audit("wager refused", &who, &format!("{} of {:#010X} ({}): {why}", w.change, w.item, word(w.game)));
                }
                chars.characters.recount(id, w.item);
            }
        }
    }
    // What changed the book alone this frame (a stake lost), kept.
    keep_book(online_state, chars, &mut persist, &sessions, &mut sim.world);
}

/// Who pays, as the message says it.
fn payer_of(p: u8) -> Option<Payer> {
    Some(match p {
        0 => Payer::Casino,
        1 => Payer::House,
        2 => Payer::Npc,
        3 => Payer::Players,
        _ => return None,
    })
}

/// [`one`]'s refusal of a win whose stakes may still come.
pub(super) const LATE: &str = "no such stakes against it";

/// One move of player `id` (module notes): what was done in words (`None`: nothing), or why
/// not.
#[allow(clippy::too_many_arguments)]
pub(super) fn one(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, id: SessionId, who: &str, w: &repl::Wager, now: f32) -> Result<Option<String>, String> {
    let caps = nvf_play::menu::model::CAPS;
    let payer = payer_of(w.payer).ok_or_else(|| format!("payer {}", w.payer))?;
    // Only a casino and an NPC are somewhere: every other stake is one book.
    let place = if matches!(payer, Payer::Casino | Payer::Npc) { w.place } else { 0 };
    let item = FormId(w.item);
    let name = sim.name(item).unwrap_or("?").to_string();
    let n = i64::from(w.change);
    let limit = match payer {
        Payer::Casino => {
            let def = rt.game.data.casinos.get(&FormId(place)).ok_or("not a casino")?;
            let max = def.max_winnings;
            if fnv_game::casino::chip(&rt.game, FormId(place)) != Some(item) {
                return Err("not that casino's chip".into());
            }
            Some(max)
        }
        Payer::House if item != caps => return Err("the house pays caps".into()),
        Payer::Npc if item != caps && !nvf_play::caravan::CURRENCY.contains(&item) => return Err("no money".into()),
        _ => None,
    };
    let npc = FormId(place);
    if payer == Payer::Npc {
        let actor = online_state.peers.stand_in(id).ok_or("no body here yet")?;
        // The reach read from the server's world itself (stage 5, `in_reach_of`).
        fnv_game::online_fns::in_reach_of(&sim.world, actor, npc)?;
        if rt.game.is_dead(npc) || rt.game.is_online_actor(npc) {
            return Err("it plays no game".into());
        }
    }
    let holders: Vec<FormId> = sim.refs.get(npc).and_then(|p| p.merchant_container).into_iter().chain([npc]).collect();
    let bans = !rt.game.tweaks.no_casino_bans;
    if n < 0 {
        let k = -n;
        if let Some(max) = limit {
            let won = chars.characters.casino_net(id, FormId(place));
            if bans && fnv_game::casino::winnings_level(won, max) >= 4 {
                return Err(format!("banned there ({won} won)"));
            }
        }
        if payer == Payer::House && k > HOUSE_STAKE {
            return Err(format!("more than {HOUSE_STAKE} against the house"));
        }
        if payer == Payer::Players && w.with.is_empty() {
            return Err("against nobody".into());
        }
        // Up in the book and off the character as one (an operation: checked against what
        // it holds, made whole, kept with the book's rows); refused, the book is as it was.
        let before = chars.ledger.clone();
        // One stake up at a time, but what is added at a blackjack hand, the several kinds
        // of money of one ante, and what is put up for other players.
        let gone = if matches!(payer, Payer::Casino | Payer::House) && w.game != game::BLACKJACK { lost_book(&mut chars.ledger, id, w.game, payer, place, limit) } else { 0 };
        let amount = if payer == Payer::Npc { worth(sim, item, k) } else { k };
        let character = chars.characters.character_of(id).unwrap_or_default().to_string();
        let key = chars.ledger.new_key();
        let with = w.with.iter().filter_map(|&n| sessions.by_public(n)).collect();
        chars.ledger.open.push(Stake { id: Some(id), game: w.game, payer, place, item: w.item, amount, with, at: now, key, character, count: k, first: amount });
        if let Err(why) = own_change(online_state, chars, &mut *persist, sessions, sim, id, who, w, -k, "stake") {
            chars.ledger = before;
            return Err(why);
        }
        lost_kept(chars, id, place, limit, gone);
        return Ok(Some(format!("stakes {k} {name} ({}, {payer:?})", word(w.game))));
    }
    if n == 0 {
        let gone = lost(chars, id, w.game, payer, place, limit);
        if payer == Payer::Npc && gone > 0 {
            let _ = sim.world.add_item(holders[0], caps, gone.min(i64::from(i32::MAX)) as i32);
        }
        return Ok((gone > 0).then(|| format!("loses its stake of {gone} ({})", word(w.game))));
    }
    let l = &mut chars.ledger;
    let staked = l.up(id, w.game, payer, place);
    match payer {
        Payer::Casino => {
            let max = limit.unwrap_or(0);
            let allowed = match w.game {
                // Blackjack (§26.177): what the server's own round brings back for the
                // chips it staked; nothing when the server dealt no such round.
                game::BLACKJACK => match l.rolls.iter().position(|r| r.0 == id && r.1 == game::BLACKJACK && r.2 == staked) {
                    Some(i) => l.rolls.remove(i).3,
                    None => 0,
                },
                // The slots: the roll's pay, or the bet back when the server rolled none.
                game::SLOTS => match l.rolls.iter().position(|r| r.0 == id && r.1 == game::SLOTS && r.2 == staked && r.3 == n) {
                    Some(i) => l.rolls.remove(i).3,
                    None if !l.rolls.iter().any(|r| r.0 == id && r.1 == game::SLOTS && r.2 == staked) => staked,
                    None => 0,
                },
                // Roulette (§26.60): what the server's spin brings back for the bets it
                // was told of (a bet added after them wins nothing), or the bet back when the
                // server spun none for this player.
                _ => match l.rolls.iter().position(|r| r.0 == id && r.1 == w.game) {
                    Some(i) => l.rolls.remove(i).3,
                    None => staked,
                },
            };
            if staked == 0 || n > allowed {
                return Err(format!("{n} for a stake of {staked}, at most {allowed}"));
            }
            let won = chars.characters.casino_net(id, FormId(place)) + n - staked;
            if bans && won > 2 * i64::from(max) + 1000 {
                return Err(format!("{won} won there, far over its limit of {max}"));
            }
            // Out of the book and on the character as one: a win that cannot be given
            // leaves the stake up.
            let before = chars.ledger.clone();
            chars.ledger.own(id, w.game, payer, place);
            if let Err(why) = own_change(online_state, chars, &mut *persist, sessions, sim, id, who, w, n, "win") {
                chars.ledger = before;
                return Err(why);
            }
            chars.characters.casino_won(id, FormId(place), n - staked, max);
            Ok(Some(format!("is paid {n} {name} for {staked} ({}; {won} won there, limit {max})", word(w.game))))
        }
        Payer::House => {
            let seats = nvf_play::poker::OPPONENTS as i64 * i64::from(nvf_play::poker::OPPONENT_STACK.1.max(nvf_play::poker::BUY_IN));
            let allowed = if w.game == game::POKER { staked + seats } else { staked * 3 };
            if staked == 0 || n > allowed {
                return Err(format!("{n} for a stake of {staked}, at most {allowed}"));
            }
            if n - staked > l.house_left(who, now) {
                return Err(format!("over the house's limit of {HOUSE_HOUR} an hour"));
            }
            let before = chars.ledger.clone();
            let l = &mut chars.ledger;
            l.own(id, w.game, payer, place);
            l.house_paid(who, n - staked);
            if let Err(why) = own_change(online_state, chars, &mut *persist, sessions, sim, id, who, w, n, "win") {
                chars.ledger = before;
                return Err(why);
            }
            Ok(Some(format!("is paid {n} {name} for {staked} ({})", word(w.game))))
        }
        Payer::Npc => {
            let v = worth(sim, item, n);
            if staked == 0 || v > staked * 2 {
                return Err(format!("{v} for a stake of {staked}"));
            }
            // Change out of its own stake: the rest stays up.
            if v < staked {
                let before = chars.ledger.clone();
                let l = &mut chars.ledger;
                let mut left = v;
                for s in l.open.iter_mut().filter(|s| s.is(id, w.game, payer, place)) {
                    let k = s.amount.min(left);
                    s.amount -= k;
                    left -= k;
                }
                l.open.retain(|s| s.amount > 0);
                if let Err(why) = own_change(online_state, chars, &mut *persist, sessions, sim, id, who, w, n, "win") {
                    chars.ledger = before;
                    return Err(why);
                }
                return Ok(Some(format!("takes {n} {name} of its stake back ({})", word(w.game))));
            }
            let owed = u32::try_from(v - staked).unwrap_or(u32::MAX);
            // The NPC's side first (its caps and notes, `caravan::pay`), then what it paid
            // on the character; what it could not pay is not won.
            if super::characters::held(online_state, chars, &sim.world, id, w.item).is_none() {
                return Err("no character known".into());
            }
            chars.ledger.own(id, w.game, payer, place);
            let paid = nvf_play::caravan::pay(&mut sim.world, sim.forms, &holders, owed);
            let got = (n - i64::from(paid.short)).max(0);
            if got > 0 {
                own_change(online_state, chars, &mut *persist, sessions, sim, id, who, w, got, "win")?;
            }
            if got < n {
                chars.characters.recount(id, w.item);
            }
            Ok(Some(format!("is paid {got} {name} for {staked} ({})", word(w.game))))
        }
        Payer::Players => {
            // Out of the pot (or, a drinking contest's NPCs, the house): checked first,
            // then on the character, then taken out of the book.
            let pot = l.in_pot(id, w.game, w.item);
            let house = if pot >= n {
                0
            } else {
                // A drinking contest's other drinkers may be NPCs: the house pays for them.
                let left = l.house_left(who, now);
                if w.game != game::DRINK || item != caps || staked == 0 || n > staked * 8 || n - pot > left {
                    return Err(LATE.into());
                }
                n - pot
            };
            let before = chars.ledger.clone();
            let l = &mut chars.ledger;
            l.pot(id, w.game, w.item, n - house);
            if house > 0 {
                l.house_paid(who, house);
            }
            if let Err(why) = own_change(online_state, chars, &mut *persist, sessions, sim, id, who, w, n, "win") {
                chars.ledger = before;
                return Err(why);
            }
            Ok(Some(format!("gets {n} {name} ({})", word(w.game))))
        }
    }
}

/// Player `id`'s own side of move `w`: `change` of its item off its character (below 0: a
/// stake) or on it (a win), one operation (`server::ops`: checked against what it holds,
/// made at once, kept in the database) with the book's change made before it (module
/// notes). Why not, if not: the caller puts the book back as it was.
#[allow(clippy::too_many_arguments)]
pub(super) fn own_change(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, id: SessionId, who: &str, w: &repl::Wager, change: i64, kind: &'static str) -> Result<(), String> {
    use super::server::ops::{Command, Holder, Live, Outcome};
    let mut plan = fnv_game::online::ops::Plan::new();
    if change < 0 {
        plan.take(Holder::Player(id), w.item, -change);
    } else {
        plan.give(Holder::Player(id), w.item, change);
    }
    let detail = format!("{change} of {:#010X} ({}, payer {}, at {:#010X})", w.item, word(w.game), w.payer, w.place);
    let (put, gone) = chars.ledger.diff();
    let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
    match persist.ops.execute(&mut live, Command::new(kind, who, detail, plan).book(put, gone)) {
        Outcome::Done(_) | Outcome::Repeat(_) => {
            chars.ledger.saved();
            Ok(())
        }
        Outcome::Refused(why) => Err(why.to_string()),
    }
}

/// What changed the book alone this frame (a stake lost, a player gone, a stake run out),
/// kept as one operation of its own (module notes).
pub(super) fn keep_book(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, world: &mut fnv_sim::World<'_>) {
    use super::server::ops::{Command, Live};
    let (put, gone) = chars.ledger.diff();
    if put.is_empty() && gone.is_empty() {
        return;
    }
    let detail = format!("{} stakes up or changed, {} out", put.len(), gone.len());
    let mut live = Live { world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
    persist.ops.keep(&mut live, Command::new("book", "server", detail, fnv_game::online::ops::Plan::new()).book(put, gone));
    chars.ledger.saved();
}

/// What `k` of `item` count as, staked against an NPC (its notes and coins count as caps).
pub(super) fn worth(sim: &nvf_play::sim::SimState, item: FormId, k: i64) -> i64 {
    if item == nvf_play::menu::model::CAPS {
        k
    } else {
        k * i64::from(sim.forms.item(item).and_then(|i| i.value).unwrap_or(0).max(0))
    }
}

/// Player `id`'s stakes of `g` there are lost: how much. A casino's keeps count.
pub(in crate::online) fn lost(chars: &mut crate::online::ServerCharacters, id: SessionId, g: u8, payer: Payer, place: u32, limit: Option<u32>) -> i64 {
    let gone = lost_book(&mut chars.ledger, id, g, payer, place, limit);
    lost_kept(chars, id, place, limit, gone);
    gone
}

/// [`lost`]'s side in the book: the stakes out, the slots' roll done with.
pub(super) fn lost_book(l: &mut Ledger, id: SessionId, g: u8, payer: Payer, place: u32, limit: Option<u32>) -> i64 {
    let gone = l.own(id, g, payer, place);
    if limit.is_some() && gone > 0 {
        // Its roll (one that paid nothing) is done with.
        if let Some(i) = l.rolls.iter().position(|r| matches!(g, game::SLOTS | game::BLACKJACK) && r.0 == id && r.1 == g && r.2 == gone) {
            l.rolls.remove(i);
        }
    }
    gone
}

/// [`lost`]'s side on the character: a casino's keeps count.
pub(super) fn lost_kept(chars: &mut crate::online::ServerCharacters, id: SessionId, place: u32, limit: Option<u32>, gone: i64) {
    if let (Some(max), true) = (limit, gone > 0) {
        chars.characters.casino_won(id, FormId(place), -gone, max);
    }
}
