//! Gambling and trades between players, kept by an online server (private fork,
//! docs/design/online-server.md §26.6). A player's items are the server's
//! (`server::holdings`): a win its game alone knows of would be taken back at the next sync.
//!
//! - **A client** sends what each game moves (`nvf_play::wager`) as it moves it
//!   (`nvf_net::repl::Wager`).
//! - **The server** takes a **stake** off the player's stand-in when it is there, and keeps
//!   it in the [`Ledger`]; gives a **win** only against a stake, and only so much:
//!   - *a casino* pays its chip: at the slots exactly what the server's own roll paid
//!     (`nvf_play::slots`, the host rolls); at blackjack and roulette at most what the
//!     table's best bet pays. The player's net winnings there are kept with its character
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
//! Not yet [design]: the cards and the wheel are still the client's (the slots' reels are
//! the server's): a forged client may win each time, within the limits above.
//! Log: `wagers: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl;
use nvf_play::online::minigames::tables::game;
use nvf_play::wager::{Payer, TRADE};
use std::collections::BTreeMap;

/// The most caps an account may win of the house in an hour [design].
const HOUSE_HOUR: i64 = 5000;
/// The most caps a stake against the house may be [design: the games' own bets are tens].
const HOUSE_STAKE: i64 = 2000;
/// How long a stake stays up, and how long a win waits for a stake still on its way (another
/// player's message), seconds [design].
const STAKE_KEEP: f32 = 2.0 * 3600.0;
const WAIT: f32 = 5.0;

/// The most a casino's table pays for one chip staked, the stake with it: a straight-up
/// number at roulette; a blackjack [design: 3, over its 2.5].
fn best(g: u8) -> Option<i64> {
    match g {
        game::ROULETTE => Some(36),
        game::BLACKJACK => Some(3),
        _ => None,
    }
}

/// A stake put up.
#[derive(Clone, Debug)]
struct Stake {
    id: u8,
    game: u8,
    payer: Payer,
    place: u32,
    item: u32,
    amount: i64,
    with: Vec<u8>,
    at: f32,
}

impl Stake {
    fn is(&self, id: u8, g: u8, payer: Payer, place: u32) -> bool {
        self.id == id && self.game == g && self.payer == payer && self.place == place
    }

    /// Whether player `id` may be paid of it.
    fn pays(&self, id: u8, g: u8, item: u32) -> bool {
        self.payer == Payer::Players && self.game == g && self.item == item && (self.id == id || self.with.contains(&id))
    }
}

/// The server's book (module notes).
#[derive(Default)]
pub struct Ledger {
    open: Vec<Stake>,
    /// Wins of other players' stakes that wait for them.
    waiting: Vec<(u8, repl::Wager, f32)>,
    /// What each account won of the house, and since when.
    house: BTreeMap<String, (f32, i64)>,
    /// The server's rolls at the slots not yet paid: player, bet, what it pays.
    rolls: Vec<(u8, i64, i64)>,
}

impl Ledger {
    /// What player `id` has up at `g` there.
    fn up(&self, id: u8, g: u8, payer: Payer, place: u32) -> i64 {
        self.open.iter().filter(|s| s.is(id, g, payer, place)).map(|s| s.amount).sum()
    }

    /// Take player `id`'s stakes of `g` there out of the book: how much they were.
    fn own(&mut self, id: u8, g: u8, payer: Payer, place: u32) -> i64 {
        let sum = self.up(id, g, payer, place);
        self.open.retain(|s| !s.is(id, g, payer, place));
        sum
    }

    /// Take `n` of `item` out of player `id`'s own stakes of `g` and those put up against it;
    /// `false` (and nothing taken) when they come to less.
    fn pot(&mut self, id: u8, g: u8, item: u32, n: i64) -> bool {
        if self.in_pot(id, g, item) < n {
            return false;
        }
        let mut left = n;
        for own in [true, false] {
            for s in self.open.iter_mut().filter(|s| s.pays(id, g, item) && (s.id == id) == own) {
                let k = s.amount.min(left);
                s.amount -= k;
                left -= k;
            }
        }
        self.open.retain(|s| s.amount > 0);
        true
    }

    /// What [`Ledger::pot`] could take.
    fn in_pot(&self, id: u8, g: u8, item: u32) -> i64 {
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
pub fn wagers_client(mut online_state: ResMut<OnlineState>) {
    let on = online_state.server_heard();
    nvf_play::wager::set_online(on);
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref().filter(|_| on) else { return };
    for w in nvf_play::wager::take() {
        online_state.characters.excuse(w.item, w.falls);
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
pub fn wagers_server(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    tables: Option<ResMut<nvf_play::online::minigames::tables::Tables>>,
) {
    let online_state = &mut *online_state;
    let now = time.elapsed_secs();
    let heard = std::mem::take(&mut online_state.repl.wager_in);
    if online_state.link.is_none() {
        online_state.ledger = Ledger::default();
        return;
    }
    let here: Vec<u8> = online_state.peers.keys().copied().collect();
    let l = &mut online_state.ledger;
    if let Some(mut t) = tables {
        l.rolls.extend(t.rolls.drain(..).map(|p| (p.player, i64::from(p.bet), i64::from(p.bet) * i64::from(p.multiple))));
    }
    l.rolls.retain(|r| here.contains(&r.0));
    // A player gone leaves its stakes to those it played (its id may be another's later).
    l.open.retain(|s| now - s.at < STAKE_KEEP && (here.contains(&s.id) || s.with.iter().any(|w| here.contains(w))));
    for s in l.open.iter_mut().filter(|s| !here.contains(&s.id)) {
        s.id = u8::MAX;
    }
    let mut due: Vec<(u8, repl::Wager, f32)> = heard.into_iter().map(|(id, w)| (id, w, now)).collect();
    due.extend(std::mem::take(&mut l.waiting));
    due.retain(|d| here.contains(&d.0));
    if due.is_empty() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    for (id, w, since) in due {
        let who = online_state.account_in(id).unwrap_or("?").to_string();
        match one(online_state, sim, rt, id, &who, &w, now) {
            Ok(Some(line)) => {
                info!("wagers: {who} {line}");
                if let Some(store) = online_state.characters.store() {
                    store.audit("wager", &who, &line);
                }
            }
            Ok(None) => {}
            Err(why) if why == LATE && now - since < WAIT => online_state.ledger.waiting.push((id, w, since)),
            Err(why) => {
                warn!("wagers: {who}: {} of {:#010X} ({}) refused: {why}", w.change, w.item, word(w.game));
                if let Some(store) = online_state.characters.store() {
                    store.audit("wager refused", &who, &format!("{} of {:#010X} ({}): {why}", w.change, w.item, word(w.game)));
                }
                online_state.characters.recount(id, w.item);
            }
        }
    }
}

/// [`one`]'s refusal of a win whose stakes may still come.
const LATE: &str = "no such stakes against it";

/// One move of player `id` (module notes): what was done in words (`None`: nothing), or why
/// not.
fn one(online_state: &mut OnlineState, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, id: u8, who: &str, w: &repl::Wager, now: f32) -> Result<Option<String>, String> {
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
        let actor = online_state.peers.get(&id).and_then(|p| p.actor).ok_or("no body here yet")?;
        nvf_play::script::with_world(rt, sim, |rt| rt.game.in_reach(actor, npc))?;
        if rt.game.is_dead(npc) || rt.game.is_online_actor(npc) {
            return Err("it plays no game".into());
        }
    }
    let holders: Vec<FormId> = sim.refs.get(npc).and_then(|p| p.merchant_container).into_iter().chain([npc]).collect();
    let bans = !rt.game.tweaks.no_casino_bans;
    if n < 0 {
        let k = -n;
        if let Some(max) = limit {
            let won = online_state.characters.casino_net(id, FormId(place));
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
        // Off the character first (an operation: checked against what it holds, made
        // whole, kept); only then is it up.
        own_change(online_state, sim, id, who, w, -k, "stake")?;
        // One stake up at a time, but what is added at a blackjack hand, the several kinds
        // of money of one ante, and what is put up for other players.
        if matches!(payer, Payer::Casino | Payer::House) && w.game != game::BLACKJACK {
            lost(online_state, id, w.game, payer, place, limit);
        }
        let amount = if payer == Payer::Npc { worth(sim, item, k) } else { k };
        online_state.ledger.open.push(Stake { id, game: w.game, payer, place, item: w.item, amount, with: w.with.clone(), at: now });
        return Ok(Some(format!("stakes {k} {name} ({}, {payer:?})", word(w.game))));
    }
    if n == 0 {
        let gone = lost(online_state, id, w.game, payer, place, limit);
        if payer == Payer::Npc && gone > 0 {
            let _ = sim.world.add_item(holders[0], caps, gone.min(i64::from(i32::MAX)) as i32);
        }
        return Ok((gone > 0).then(|| format!("loses its stake of {gone} ({})", word(w.game))));
    }
    let l = &mut online_state.ledger;
    let staked = l.up(id, w.game, payer, place);
    match payer {
        Payer::Casino => {
            let max = limit.unwrap_or(0);
            let allowed = match best(w.game) {
                Some(m) => staked * m,
                // The slots: the roll's pay, or the bet back when the server rolled none.
                None => match l.rolls.iter().position(|r| r.0 == id && r.1 == staked && r.2 == n) {
                    Some(i) => l.rolls.remove(i).2,
                    None if !l.rolls.iter().any(|r| r.0 == id && r.1 == staked) => staked,
                    None => 0,
                },
            };
            if staked == 0 || n > allowed {
                return Err(format!("{n} for a stake of {staked}, at most {allowed}"));
            }
            let won = online_state.characters.casino_net(id, FormId(place)) + n - staked;
            if bans && won > 2 * i64::from(max) + 1000 {
                return Err(format!("{won} won there, far over its limit of {max}"));
            }
            // On the character first: a win that cannot be given leaves the stake up.
            own_change(online_state, sim, id, who, w, n, "win")?;
            online_state.ledger.own(id, w.game, payer, place);
            online_state.characters.casino_won(id, FormId(place), n - staked, max);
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
            own_change(online_state, sim, id, who, w, n, "win")?;
            let l = &mut online_state.ledger;
            l.own(id, w.game, payer, place);
            l.house_paid(who, n - staked);
            Ok(Some(format!("is paid {n} {name} for {staked} ({})", word(w.game))))
        }
        Payer::Npc => {
            let v = worth(sim, item, n);
            if staked == 0 || v > staked * 2 {
                return Err(format!("{v} for a stake of {staked}"));
            }
            // Change out of its own stake: the rest stays up.
            if v < staked {
                own_change(online_state, sim, id, who, w, n, "win")?;
                let l = &mut online_state.ledger;
                let mut left = v;
                for s in l.open.iter_mut().filter(|s| s.is(id, w.game, payer, place)) {
                    let k = s.amount.min(left);
                    s.amount -= k;
                    left -= k;
                }
                l.open.retain(|s| s.amount > 0);
                return Ok(Some(format!("takes {n} {name} of its stake back ({})", word(w.game))));
            }
            let owed = u32::try_from(v - staked).unwrap_or(u32::MAX);
            // The NPC's side first (its caps and notes, `caravan::pay`), then what it paid
            // on the character; what it could not pay is not won.
            if super::characters::held(online_state, &sim.world, id, w.item).is_none() {
                return Err("no character known".into());
            }
            online_state.ledger.own(id, w.game, payer, place);
            let paid = nvf_play::caravan::pay(&mut sim.world, sim.forms, &holders, owed);
            let got = (n - i64::from(paid.short)).max(0);
            if got > 0 {
                own_change(online_state, sim, id, who, w, got, "win")?;
            }
            if got < n {
                online_state.characters.recount(id, w.item);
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
            own_change(online_state, sim, id, who, w, n, "win")?;
            let l = &mut online_state.ledger;
            l.pot(id, w.game, w.item, n - house);
            if house > 0 {
                l.house_paid(who, house);
            }
            Ok(Some(format!("gets {n} {name} ({})", word(w.game))))
        }
    }
}

/// Player `id`'s own side of move `w`: `change` of its item off its character (below 0: a
/// stake) or on it (a win), one operation (`server::ops`: checked against what it holds,
/// made at once, kept in the database). Why not, if not.
fn own_change(online_state: &mut OnlineState, sim: &mut nvf_play::sim::SimState, id: u8, who: &str, w: &repl::Wager, change: i64, kind: &'static str) -> Result<(), String> {
    use super::server::ops::{Command, Holder, Live, Outcome};
    let mut plan = fnv_game::online::ops::Plan::new();
    if change < 0 {
        plan.take(Holder::Player(id), w.item, -change);
    } else {
        plan.give(Holder::Player(id), w.item, change);
    }
    let detail = format!("{change} of {:#010X} ({}, payer {}, at {:#010X})", w.item, word(w.game), w.payer, w.place);
    let mut live = Live { world: &mut sim.world, kept: &mut online_state.characters, actors: Live::actors_of(&online_state.peers) };
    match online_state.ops.execute(&mut live, Command::new(kind, who, detail, plan)) {
        Outcome::Done(_) | Outcome::Repeat(_) => Ok(()),
        Outcome::Refused(why) => Err(why.to_string()),
    }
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
fn lost(online_state: &mut OnlineState, id: u8, g: u8, payer: Payer, place: u32, limit: Option<u32>) -> i64 {
    let gone = online_state.ledger.own(id, g, payer, place);
    if let (Some(max), true) = (limit, gone > 0) {
        online_state.characters.casino_won(id, FormId(place), -gone, max);
        // Its roll (one that paid nothing) is done with.
        if let Some(i) = online_state.ledger.rolls.iter().position(|r| g == game::SLOTS && r.0 == id && r.1 == gone) {
            online_state.ledger.rolls.remove(i);
        }
    }
    gone
}

impl Ledger {
    /// A closed session's share (`server::sessions::release`): its stakes go to those it
    /// played (as when it leaves), and a new player in its slot is none of theirs.
    pub(in crate::online) fn forget(&mut self, slot: u8) {
        for s in &mut self.open {
            if s.id == slot {
                s.id = u8::MAX;
            }
            s.with.retain(|w| *w != slot);
        }
        self.open.retain(|s| s.id != u8::MAX || !s.with.is_empty());
        self.waiting.retain(|w| w.0 != slot);
        self.rolls.retain(|r| r.0 != slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stake(id: u8, amount: i64, with: &[u8]) -> Stake {
        Stake { id, game: game::CARAVAN, payer: Payer::Players, place: 0, item: 15, amount, with: with.to_vec(), at: 0.0 }
    }

    #[test]
    fn a_pot_pays_only_what_was_put_in_it() {
        let mut l = Ledger { open: vec![stake(1, 50, &[2]), stake(2, 50, &[1]), stake(3, 900, &[4])], ..Default::default() };
        assert!(!l.pot(1, game::CARAVAN, 15, 101), "more than both stakes");
        assert!(!l.pot(1, game::DARTS, 15, 10), "another game's");
        assert!(l.pot(1, game::CARAVAN, 15, 100));
        assert!(!l.pot(2, game::CARAVAN, 15, 1), "the loser finds nothing left");
        assert_eq!(l.open.len(), 1, "strangers' stakes are not touched");
        assert!(l.pot(3, game::CARAVAN, 15, 900), "a stake taken back");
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

    #[test]
    fn a_stake_is_taken_once() {
        let s = Stake { payer: Payer::House, game: game::DARTS, ..stake(1, 30, &[]) };
        let mut l = Ledger { open: vec![s.clone(), Stake { id: 2, ..s }], ..Default::default() };
        assert_eq!(l.own(1, game::DARTS, Payer::House, 0), 30);
        assert_eq!(l.own(1, game::DARTS, Payer::House, 0), 0);
        assert_eq!(l.open.len(), 1);
    }
}
