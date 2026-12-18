//! Gambling and trades between players, kept by an online server (private fork,
//! docs/design/online-server.md §26.6). A player's items are the server's
//! (`server::holdings`): a win its game alone knows of would be taken back at the next sync.
//!
//! - **A client** sends what each game moves (`nvf_play::wager`) as it moves it
//!   (`nvf_net::repl::Wager`).
//! - **The server** takes a **stake** off the player's stand-in when it is there, and keeps
//!   it in the [`Ledger`]; gives a **win** only against a stake, and only so much:
//!   - *a casino* pays its chip: at the slots, the roulette wheel and blackjack exactly
//!     what the server's own roll or round paid (`nvf_play::slots`, `nvf_play::roulette`,
//!     §26.60; `server::blackjack`, §26.174). The player's net winnings there are kept with its character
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
//! The slots' reels, the roulette wheel and the blackjack cards are the server's; poker,
//! darts, pool, fillet and caravan are still played by the players' games, within the
//! limits above.
//! Log: `wagers: ...`.

use bevy::prelude::*;
use nvf_net::repl;
use nvf_play::online::minigames::tables::game;
use nvf_play::wager::{Payer, TRADE};
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;

/// The most caps an account may win of the house in an hour [design].
pub(crate) const HOUSE_HOUR: i64 = 5000;

/// A stake put up.
#[derive(Clone, Debug)]
pub(crate) struct Stake {
    /// Its player's session; none once that player is gone (its stakes stay for those it
    /// played).
    pub(crate) id: Option<SessionId>,
    pub(crate) game: u8,
    pub(crate) payer: Payer,
    pub(crate) place: u32,
    pub(crate) item: u32,
    pub(crate) amount: i64,
    /// The players it was put up against, by session (the wire names them by their
    /// number, turned into sessions as the stake is taken).
    pub(crate) with: Vec<SessionId>,
    pub(crate) at: f32,
    /// Its row in the database (module notes): its id, its character, how many of `item`
    /// were taken off it and the amount they made then (against an NPC, their worth).
    pub(crate) key: String,
    pub(crate) character: String,
    pub(crate) count: i64,
    pub(crate) first: i64,
}

impl Stake {
    pub(crate) fn is(&self, id: SessionId, g: u8, payer: Payer, place: u32) -> bool {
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
    pub(crate) open: Vec<Stake>,
    /// Wins of other players' stakes that wait for them.
    pub(crate) waiting: Vec<(SessionId, repl::Wager, f32)>,
    /// What each account won of the house, and since when.
    house: BTreeMap<String, (f32, i64)>,
    /// The server's rolls not yet paid, at the slots, the roulette wheels (§26.60) and
    /// the blackjack tables (§26.174):
    /// player, game, bet, what it pays.
    pub(crate) rolls: Vec<(SessionId, u8, i64, i64)>,
}

impl Ledger {
    /// A new stake's id: unique over the server's runs.
    pub(crate) fn new_key(&mut self) -> String {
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
    pub(crate) fn diff(&self) -> (Vec<nvf_store::StakeRow>, Vec<String>) {
        let now = self.rows();
        let put = now.values().filter(|r| self.kept.get(&r.id) != Some(r)).cloned().collect();
        let gone = self.kept.keys().filter(|k| !now.contains_key(*k)).cloned().collect();
        (put, gone)
    }

    /// The book's change went to the database (an operation made).
    pub(crate) fn saved(&mut self) {
        self.kept = self.rows();
    }

    /// What player `id` has up at `g` there.
    pub(crate) fn up(&self, id: SessionId, g: u8, payer: Payer, place: u32) -> i64 {
        self.open.iter().filter(|s| s.is(id, g, payer, place)).map(|s| s.amount).sum()
    }

    /// Take player `id`'s stakes of `g` there out of the book: how much they were.
    pub(crate) fn own(&mut self, id: SessionId, g: u8, payer: Payer, place: u32) -> i64 {
        let sum = self.up(id, g, payer, place);
        self.open.retain(|s| !s.is(id, g, payer, place));
        sum
    }

    /// Take `n` of `item` out of player `id`'s own stakes of `g` and those put up against it;
    /// `false` (and nothing taken) when they come to less.
    pub(crate) fn pot(&mut self, id: SessionId, g: u8, item: u32, n: i64) -> bool {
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
    pub(crate) fn in_pot(&self, id: SessionId, g: u8, item: u32) -> i64 {
        self.open.iter().filter(|s| s.pays(id, g, item)).map(|s| s.amount).sum()
    }

    /// Caps `who` may still win of the house now.
    pub(crate) fn house_left(&mut self, who: &str, now: f32) -> i64 {
        let e = self.house.entry(who.to_string()).or_insert((now, 0));
        if now - e.0 >= 3600.0 {
            *e = (now, 0);
        }
        HOUSE_HOUR - e.1
    }

    /// `who` won `n` of the house.
    pub(crate) fn house_paid(&mut self, who: &str, n: i64) {
        if let Some(e) = self.house.get_mut(who) {
            e.1 += n.max(0);
        }
    }
}

/// A game in words.
pub(crate) fn word(g: u8) -> &'static str {
    if g == TRADE {
        "a trade"
    } else {
        game::word(g)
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
