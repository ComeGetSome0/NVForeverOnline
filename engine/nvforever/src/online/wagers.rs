//! Gambling and trades between players, kept by an online server (private fork,
//! docs/design/online-server.md §26.6). A player's items are the server's
//! (`server::holdings`): a win its game alone knows of would be taken back at the next sync.
//!
//! - **A client** sends what each game moves (`nvf_play::wager`) as it moves it
//!   (`nvf_net::repl::Wager`).
//! - **The server** takes a **stake** off the player's stand-in when it is there, and keeps
//!   it in the [`Ledger`]; gives a **win** only against a stake, and only so much:
//!   - *a casino* pays its chip: at the slots and the roulette wheel exactly what the
//!     server's own roll paid (`nvf_play::slots`, `nvf_play::roulette`, §26.59); at
//!     blackjack at most what the table's best bet pays. The player's net winnings there are kept with its character
//!     (`Character::casino_earnings`), and at the casino's own limit it is banned, as the
//!     game's rules have it; a win far over that limit is not given.
//!   - *the house* (poker, darts, pool and fillet against opponents the game makes up): at
//!     most three times the stake (poker: the other seats' stacks), and at most
//!     [`HOUSE_HOUR`] caps won an hour by one account.
//!   - *an NPC* (caravan): at most the stake, out of the caps and notes the NPC and its
//!     merchant container have in the server's world; a stake lost goes to it.
//!   - *players*: out of the stakes the others put up against this player, and its own; so
//!     a pot pays only what was put in. A trade is the same: the goods are put up for the
//!     buyer, the caps for the seller.
//!
//!   A refused one is answered with the server's counts (`Kept::recount`). Each is in the
//!   audit. The player's own side of each (a stake off its character, a win on it) is an
//!   operation (`server::ops`, stage 4): checked against what it holds and made before
//!   the book changes, kept in the database at once. A win is given only against a stake
//!   still in the book, so a win heard twice finds none the second time.
//!
//! - **The book is kept** (§26.45): every stake up is a row of the database (`stakes`,
//!   its character, its item and how many were taken off it), put up and taken out in the
//!   same operation as the character's side (a stake with the caps it took off, a win with
//!   the caps it gives); what changes the book alone (a stake lost, a player gone, a stake
//!   run out) is kept at the end of the frame. A server that starts with stakes kept (it
//!   stopped or fell with a game open) gives each back to its character once, before any
//!   character is read (`nvf_store::Store::return_stakes`): an open game is not played on
//!   after a restart, its stakes are returned. A stake against an NPC is returned in what
//!   was staked, so much of it as is still up.
//!
//! Not yet [design]: the blackjack cards are still the client's (the slots' reels and the
//! roulette wheel are the server's): a forged client may win each hand, within the limits
//! above.
//! Log: `wagers: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl;
use nvf_play::online::minigames::tables::game;
use nvf_play::wager::{Payer, TRADE};
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;

/// The most caps an account may win of the house in an hour [design].
const HOUSE_HOUR: i64 = 5000;
/// The most caps a stake against the house may be [design: the games' own bets are tens].
const HOUSE_STAKE: i64 = 2000;
/// How long a stake stays up, and how long a win waits for a stake still on its way (another
/// player's message), seconds [design].
const STAKE_KEEP: f32 = 2.0 * 3600.0;
const WAIT: f32 = 5.0;

/// The most a casino's table pays for one chip staked, the stake with it: a blackjack
/// [design: 3, over its 2.5]. The slots and roulette pay what the server's roll does.
fn best(g: u8) -> Option<i64> {
    match g {
        game::BLACKJACK => Some(3),
        _ => None,
    }
}

/// A stake put up.
#[derive(Clone, Debug)]
struct Stake {
    /// Its player's session; none once that player is gone (its stakes stay for those it
    /// played).
    id: Option<SessionId>,
    game: u8,
    payer: Payer,
    place: u32,
    item: u32,
    amount: i64,
    /// The players it was put up against, by session (the wire names them by their
    /// number, turned into sessions as the stake is taken).
    with: Vec<SessionId>,
    at: f32,
    /// Its row in the database (module notes): its id, its character, how many of `item`
    /// were taken off it and the amount they made then (against an NPC, their worth).
    key: String,
    character: String,
    count: i64,
    first: i64,
}

impl Stake {
    fn is(&self, id: SessionId, g: u8, payer: Payer, place: u32) -> bool {
        self.id == Some(id) && self.game == g && self.payer == payer && self.place == place
    }

    /// Whether player `id` may be paid of it.
    fn pays(&self, id: SessionId, g: u8, item: u32) -> bool {
        self.payer == Payer::Players && self.game == g && self.item == item && (self.id == Some(id) || self.with.contains(&id))
    }
}

/// The server's book (module notes).
#[derive(Default, Clone)]
pub struct Ledger {
    /// The stakes as the database keeps them (as of the last operation that changed it).
    kept: BTreeMap<String, nvf_store::StakeRow>,
    /// This run's mark in the stakes' ids, and the number of the last.
    run: u64,
    serial: u64,
    open: Vec<Stake>,
    /// Wins of other players' stakes that wait for them.
    waiting: Vec<(SessionId, repl::Wager, f32)>,
    /// What each account won of the house, and since when.
    house: BTreeMap<String, (f32, i64)>,
    /// The server's rolls not yet paid, at the slots and the roulette wheels (§26.59):
    /// player, game, bet, what it pays.
    rolls: Vec<(SessionId, u8, i64, i64)>,
}

impl Ledger {
    /// A new stake's id: unique over the server's runs.
    fn new_key(&mut self) -> String {
        if self.run == 0 {
            self.run = nvf_net::net::new_token();
        }
        self.serial += 1;
        format!("{:x}:{}", self.run, self.serial)
    }

    /// The stakes up as rows (module notes): what each would give back.
    fn rows(&self) -> BTreeMap<String, nvf_store::StakeRow> {
        self.open
            .iter()
            .filter(|s| s.amount > 0)
            .map(|s| {
                let count = if s.amount >= s.first || s.first <= 0 { s.count } else { s.count * s.amount / s.first };
                let detail = format!("{} ({:?} at {:#010X})", word(s.game), s.payer, s.place);
                (s.key.clone(), nvf_store::StakeRow { id: s.key.clone(), character: s.character.clone(), form: s.item, count: count.clamp(0, i64::from(i32::MAX)) as i32, detail })
            })
            .collect()
    }

    /// What the database is to keep of the book now: stakes up or changed, stakes gone.
    fn diff(&self) -> (Vec<nvf_store::StakeRow>, Vec<String>) {
        let now = self.rows();
        let put = now.values().filter(|r| self.kept.get(&r.id) != Some(r)).cloned().collect();
        let gone = self.kept.keys().filter(|k| !now.contains_key(*k)).cloned().collect();
        (put, gone)
    }

    /// The book's change went to the database (an operation made).
    fn saved(&mut self) {
        self.kept = self.rows();
    }

    /// What player `id` has up at `g` there.
    fn up(&self, id: SessionId, g: u8, payer: Payer, place: u32) -> i64 {
        self.open.iter().filter(|s| s.is(id, g, payer, place)).map(|s| s.amount).sum()
    }

    /// Take player `id`'s stakes of `g` there out of the book: how much they were.
    fn own(&mut self, id: SessionId, g: u8, payer: Payer, place: u32) -> i64 {
        let sum = self.up(id, g, payer, place);
        self.open.retain(|s| !s.is(id, g, payer, place));
        sum
    }

    /// Take `n` of `item` out of player `id`'s own stakes of `g` and those put up against it;
    /// `false` (and nothing taken) when they come to less.
    fn pot(&mut self, id: SessionId, g: u8, item: u32, n: i64) -> bool {
        if self.in_pot(id, g, item) < n {
            return false;
        }
        let mut left = n;
        for own in [true, false] {
            for s in self.open.iter_mut().filter(|s| s.pays(id, g, item) && (s.id == Some(id)) == own) {
                let k = s.amount.min(left);
                s.amount -= k;
                left -= k;
            }
        }
        self.open.retain(|s| s.amount > 0);
        true
    }

    /// What [`Ledger::pot`] could take.
    fn in_pot(&self, id: SessionId, g: u8, item: u32) -> i64 {
        self.open.iter().filter(|s| s.pays(id, g, item)).map(|s| s.amount).sum()
    }

    /// Caps `who` may still win of the house now.
    fn house_left(&mut self, who: &str, now: f32) -> i64 {
        let e = self.house.entry(who.to_string()).or_insert((now, 0));
        if now - e.0 >= 3600.0 {
            *e = (now, 0);
        }
        HOUSE_HOUR - e.1
    }

    /// `who` won `n` of the house.
    fn house_paid(&mut self, who: &str, n: i64) {
        if let Some(e) = self.house.get_mut(who) {
            e.1 += n.max(0);
        }
    }
}

/// A player's game, each frame (module notes).
pub fn wagers_client(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>) {
    let chars = &mut *chars;
    let on = online_state.server_heard();
    nvf_play::wager::set_online(on);
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref().filter(|_| on) else { return };
    for w in nvf_play::wager::take() {
        chars.characters.excuse(w.item, w.falls);
        info!("wagers: told the server: {} of {:#010X} ({}, {:?})", w.change, w.item, word(w.game), w.payer);
        link.send_reliable(None, repl::pack_wager(&repl::Wager { game: w.game, payer: w.payer as u8, place: w.place, item: w.item, change: w.change, with: w.with }));
    }
}

/// A game in words.
fn word(g: u8) -> &'static str {
    if g == TRADE {
        "a trade"
    } else {
        game::word(g)
    }
}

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
        match one(online_state, chars, &mut persist, &sessions, sim, rt, id, &who, &w, now) {
            Ok(Some(line)) => {
                info!("wagers: {who} {line}");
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

/// [`one`]'s refusal of a win whose stakes may still come.
const LATE: &str = "no such stakes against it";

/// One move of player `id` (module notes): what was done in words (`None`: nothing), or why
/// not.
#[allow(clippy::too_many_arguments)]
fn one(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, id: SessionId, who: &str, w: &repl::Wager, now: f32) -> Result<Option<String>, String> {
    let caps = nvf_play::menu::model::CAPS;
    let payer = match w.payer {
        0 => Payer::Casino,
        1 => Payer::House,
        2 => Payer::Npc,
        3 => Payer::Players,
        p => return Err(format!("payer {p}")),
    };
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
            let allowed = match best(w.game) {
                Some(m) => staked * m,
                // The slots: the roll's pay, or the bet back when the server rolled none.
                None if w.game == game::SLOTS => match l.rolls.iter().position(|r| r.0 == id && r.1 == game::SLOTS && r.2 == staked && r.3 == n) {
                    Some(i) => l.rolls.remove(i).3,
                    None if !l.rolls.iter().any(|r| r.0 == id && r.1 == game::SLOTS && r.2 == staked) => staked,
                    None => 0,
                },
                // Roulette (§26.59): what the server's spin brings back for the bets it
                // was told of (a bet added after them wins nothing), or the bet back when the
                // server spun none for this player.
                None => match l.rolls.iter().position(|r| r.0 == id && r.1 == w.game) {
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
fn own_change(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, sim: &mut nvf_play::sim::SimState, id: SessionId, who: &str, w: &repl::Wager, change: i64, kind: &'static str) -> Result<(), String> {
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
fn keep_book(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sessions: &nvf_net::sessions::Sessions, world: &mut fnv_sim::World<'_>) {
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
fn worth(sim: &nvf_play::sim::SimState, item: FormId, k: i64) -> i64 {
    if item == nvf_play::menu::model::CAPS {
        k
    } else {
        k * i64::from(sim.forms.item(item).and_then(|i| i.value).unwrap_or(0).max(0))
    }
}

/// Player `id`'s stakes of `g` there are lost: how much. A casino's keeps count.
fn lost(chars: &mut crate::online::ServerCharacters, id: SessionId, g: u8, payer: Payer, place: u32, limit: Option<u32>) -> i64 {
    let gone = lost_book(&mut chars.ledger, id, g, payer, place, limit);
    lost_kept(chars, id, place, limit, gone);
    gone
}

/// [`lost`]'s side in the book: the stakes out, the slots' roll done with.
fn lost_book(l: &mut Ledger, id: SessionId, g: u8, payer: Payer, place: u32, limit: Option<u32>) -> i64 {
    let gone = l.own(id, g, payer, place);
    if limit.is_some() && gone > 0 {
        // Its roll (one that paid nothing) is done with.
        if let Some(i) = l.rolls.iter().position(|r| g == game::SLOTS && r.0 == id && r.1 == g && r.2 == gone) {
            l.rolls.remove(i);
        }
    }
    gone
}

/// [`lost`]'s side on the character: a casino's keeps count.
fn lost_kept(chars: &mut crate::online::ServerCharacters, id: SessionId, place: u32, limit: Option<u32>, gone: i64) {
    if let (Some(max), true) = (limit, gone > 0) {
        chars.characters.casino_won(id, FormId(place), -gone, max);
    }
}

impl Ledger {
    /// A closed session's share (`server::sessions::release`): its stakes go to those it
    /// played (as when it leaves), and a new player in its slot is none of theirs.
    pub(in crate::online) fn forget(&mut self, slot: SessionId) {
        for s in &mut self.open {
            if s.id == Some(slot) {
                s.id = None;
            }
            s.with.retain(|w| *w != slot);
        }
        self.open.retain(|s| s.id.is_some() || !s.with.is_empty());
        self.waiting.retain(|w| w.0 != slot);
        self.rolls.retain(|r| r.0 != slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(n: u8) -> SessionId {
        SessionId::new(n, 1)
    }

    fn stake(id: u8, amount: i64, with: &[u8]) -> Stake {
        Stake { id: Some(who(id)), game: game::CARAVAN, payer: Payer::Players, place: 0, item: 15, amount, with: with.iter().map(|&w| who(w)).collect(), at: 0.0, key: format!("k{id}"), character: format!("c{id}"), count: amount, first: amount }
    }

    #[test]
    fn a_pot_pays_only_what_was_put_in_it() {
        let mut l = Ledger { open: vec![stake(1, 50, &[2]), stake(2, 50, &[1]), stake(3, 900, &[4])], ..Default::default() };
        assert!(!l.pot(who(1), game::CARAVAN, 15, 101), "more than both stakes");
        assert!(!l.pot(who(1), game::DARTS, 15, 10), "another game's");
        assert!(l.pot(who(1), game::CARAVAN, 15, 100));
        assert!(!l.pot(who(2), game::CARAVAN, 15, 1), "the loser finds nothing left");
        assert_eq!(l.open.len(), 1, "strangers' stakes are not touched");
        assert!(l.pot(who(3), game::CARAVAN, 15, 900), "a stake taken back");
    }

    #[test]
    fn the_house_pays_so_much_an_hour() {
        let mut l = Ledger::default();
        assert_eq!(l.house_left("a", 0.0), HOUSE_HOUR);
        l.house_paid("a", HOUSE_HOUR);
        assert_eq!(l.house_left("a", 10.0), 0);
        assert_eq!(l.house_left("b", 10.0), HOUSE_HOUR);
        assert_eq!(l.house_left("a", 3601.0), HOUSE_HOUR);
    }

    /// The book as the database is to keep it: a stake up is a row, a stake partly paid
    /// out gives back what is left of it, one gone is out (module notes).
    #[test]
    fn the_book_tells_what_to_keep() {
        let mut l = Ledger { open: vec![stake(1, 50, &[2]), stake(2, 50, &[1])], ..Default::default() };
        let (put, gone) = l.diff();
        assert_eq!((put.len(), gone.len()), (2, 0));
        assert_eq!((put[0].character.as_str(), put[0].count), ("c1", 50));
        l.saved();
        assert_eq!(l.diff(), (Vec::new(), Vec::new()), "nothing new");
        // An NPC's: 4 notes worth 40; 25 of it paid out: 1 note's worth left (15 of 40).
        l.open.push(Stake { payer: Payer::Npc, item: 0x99, count: 4, first: 40, amount: 15, key: "n".into(), ..stake(3, 15, &[]) });
        assert!(l.pot(who(1), game::CARAVAN, 15, 100));
        let (put, gone) = l.diff();
        assert_eq!(gone, vec!["k1".to_string(), "k2".to_string()]);
        assert_eq!((put.len(), put[0].form, put[0].count), (1, 0x99, 1));
        assert!(l.new_key() != l.new_key());
    }

    #[test]
    fn a_stake_is_taken_once() {
        let s = Stake { payer: Payer::House, game: game::DARTS, ..stake(1, 30, &[]) };
        let mut l = Ledger { open: vec![s.clone(), Stake { id: Some(who(2)), ..s }], ..Default::default() };
        assert_eq!(l.own(who(1), game::DARTS, Payer::House, 0), 30);
        assert_eq!(l.own(who(1), game::DARTS, Payer::House, 0), 0);
        assert_eq!(l.open.len(), 1);
    }
}
