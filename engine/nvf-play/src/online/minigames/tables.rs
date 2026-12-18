//! Minigame tables in online play (the fork): what each player's table shows goes to the others
//! (`nvf_net::net`'s table views, sent by nvforever `online.rs` from [`Tables::out`]), and
//! a table another player owns takes this player's actions ([`Tables::send`]).
//!
//! - **Watching.** A player near another who is at a table sees, in a panel at the top
//!   right, that player's game: the blackjack seats' bets and hands and the dealer's cards,
//!   the roulette bets and the pocket, the slot machine's bet and line, the darts scores,
//!   the fillet round ([`summary`]). It shows while playing and at a table of one's own,
//!   but not the players at the same table (their game is on its felt).
//! - **Sitting together.** In online play a blackjack table is shared
//!   (`fnv_game::blackjack::shared`) and dealt by the server (online-server.md §26.177):
//!   a player who opens blackjack takes a seat at the table of the players near it at
//!   the same casino, or at a new one (`crate::blackjack`). A darts board takes a second player instead of the opponent;
//!   a fillet table is played one at a time, watched by the others. A roulette wheel is
//!   shared the same way: the others bet at the owner's wheel and its spin is theirs
//!   (`crate::roulette`).
//! - **The world goes on.** In online play a table does not hold the world: the clock, the
//!   residents and the fights go on behind it ([`world_runs`]).
//!
//! Every blob here is little-endian, its game's own layout ([`BlackjackView`] and the
//! others); one that does not parse is ignored.

use crate::online::PlayerId;
use bevy::prelude::*;
use fnv_game::blackjack::shared::SeatLog;
use fnv_game::blackjack::{Action, Card, Outcome, Phase};
use std::collections::HashMap;

/// The games, as the table views name them (never 0: that is "left").
pub mod game {
    pub const BLACKJACK: u8 = 1;
    pub const ROULETTE: u8 = 2;
    pub const SLOTS: u8 = 3;
    pub const DARTS: u8 = 4;
    pub const FILLET: u8 = 5;
    pub const POKER: u8 = 6;
    /// The interaction wheel's messages between two players (`crate::online::social::wire`;
    /// actions only, their table the player they are for).
    pub const SOCIAL: u8 = 7;
    /// A caravan game against another player (`crate::caravan::PvpWire`): only open, no
    /// view (the world runs on behind it).
    pub const CARAVAN: u8 = 8;
    /// A pool table (`crate::pool::PoolView`).
    pub const POOL: u8 = 9;
    /// A ping (`crate::world_marks`): actions only, their table `world_marks::EVERYONE`.
    pub const PING: u8 = 10;
    /// A player's quip, for the others to hear (`crate::party_quips`; actions only, to
    /// everyone, table 0).
    pub const VOICE: u8 = 11;
    // 12 was a player's choice in a conversation, for the others' subtitles (gone 2026-12-02).
    /// The actor a player is in a conversation with, 0 for none (`crate::online::dialogue::talk`;
    /// actions only, table 0).
    pub const TALK: u8 = 40;
    /// Music and radio on one timeline (`crate::online::audio`): the host's clock, its
    /// stations' lines, the stations a game hears, a player's Pip-Boy station.
    pub const AUDIO: u8 = 13;
    /// Each player's Charisma and Ferocious Loyalty, for the others' companion perks
    /// (`crate::online::companions`).
    pub const PERKS: u8 = 14;
    /// An arm wrestling match, as the game deciding it has it
    /// (`crate::online::minigames::armwrestle::ArmView`; actions `ArmAction`).
    pub const ARMWRESTLE: u8 = 15;
    /// A drinking contest at a bottle, as the game deciding it has it
    /// (`crate::online::minigames::drink::DrinkView`; actions `DrinkAction`).
    pub const DRINK: u8 = 16;

    /// The game's name, as the lobby and the notes say it.
    pub fn word(g: u8) -> &'static str {
        match g {
            BLACKJACK => "blackjack",
            ROULETTE => "roulette",
            SLOTS => "the slots",
            DARTS => "darts",
            FILLET => "five finger fillet",
            POKER => "poker",
            CARAVAN => "caravan",
            POOL => "pool",
            ARMWRESTLE => "arm wrestling",
            DRINK => "the drinking contest",
            _ => "a table",
        }
    }
}

/// Other players this close (game units, same cell) are at the same table or watching it.
pub const WATCH_RANGE: f32 = 600.0;
/// A view not heard again for this long is dropped (seconds; they come every 0.25 s).
pub const VIEW_STALE: f32 = 3.0;

/// The online side of the tables, kept by nvforever `online.rs`.
#[derive(Resource, Default, Debug)]
pub struct Tables {
    /// An online session is on.
    pub on: bool,
    /// This player's public id in it.
    pub me: Option<PlayerId>,
    /// This game hosts the session.
    pub host: bool,
    pub names: HashMap<PlayerId, String>,
    /// The players near this one (same place, within [`WATCH_RANGE`]).
    pub near: Vec<PlayerId>,
    /// What this player's table shows now (table, game, blob).
    pub out: Option<(u32, u8, Vec<u8>)>,
    /// Actions for other players' tables, to send.
    pub actions_out: Vec<(u32, u8, Vec<u8>)>,
    /// The others' views: table, game, blob, when heard (real seconds).
    pub seen: HashMap<PlayerId, (u32, u8, Vec<u8>, f32)>,
    /// Actions from the others for this player's tables: from, table, game, blob.
    pub actions_in: Vec<(PlayerId, u32, u8, Vec<u8>)>,
    /// An online server's: the slots it rolled for its players (`online::wagers` pays only
    /// what they paid).
    pub rolls: Vec<SlotsPlay>,
    /// An online server's: what its roulette spins pay each player at the wheel
    /// (`online::wagers` pays only that, §26.60).
    pub roulette_pays: Vec<RoulettePay>,
}

impl Tables {
    /// An action for a table another player owns.
    pub fn send(&mut self, table: u32, game: u8, blob: Vec<u8>) {
        if self.on {
            self.actions_out.push((table, game, blob));
        }
    }

    /// The view of `player`'s table, if fresh.
    pub fn view(&self, player: PlayerId) -> Option<(u32, u8, &[u8])> {
        self.seen.get(&player).map(|(t, g, b, _)| (*t, *g, b.as_slice()))
    }

    /// The game `player` is at, if any.
    pub fn at_table(&self, player: PlayerId) -> Option<u8> {
        self.view(player).map(|v| v.1)
    }

    /// A near player whose view is of `table` at `game`, and the view (the first found).
    /// Every nearby player at `table` playing `game`, with its view (a table with three or
    /// four players has the owner and its joined players all there).
    pub fn near_at_all(&self, table: u32, game: u8) -> impl Iterator<Item = (PlayerId, &[u8])> + '_ {
        self.near.iter().filter_map(move |p| self.view(*p).filter(|v| v.0 == table && v.1 == game).map(|v| (*p, v.2)))
    }

    pub fn near_at(&self, table: u32, game: u8) -> Option<(PlayerId, &[u8])> {
        self.near.iter().find_map(|p| self.view(*p).filter(|v| v.0 == table && v.1 == game).map(|v| (*p, v.2)))
    }

    /// Take the actions sent for this game's tables.
    pub fn take_actions(&mut self, game: u8) -> Vec<(PlayerId, u32, Vec<u8>)> {
        let mut out = Vec::new();
        self.actions_in.retain(|(from, table, g, blob)| {
            if *g == game {
                out.push((*from, *table, blob.clone()));
                false
            } else {
                true
            }
        });
        out
    }

    pub fn name(&self, player: PlayerId) -> String {
        self.names.get(&player).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| if player == 0 { "the server".into() } else { format!("Player {player}") })
    }
}

/// Whether the world goes on now: playing, or (in online play) behind a minigame table.
pub fn world_runs(state: &crate::PlayState, keep: &KeepWorld) -> bool {
    *state == crate::PlayState::Playing || (matches!(*state, crate::PlayState::Menu | crate::PlayState::Dialogue) && keep.0)
}

/// In online play with a minigame table open: the world is not held (set each frame by
/// [`keep_world`]).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepWorld(pub bool);

/// The run condition of the world's systems: [`world_runs`].
pub fn world_goes_on(state: Res<State<crate::PlayState>>, keep: Option<Res<KeepWorld>>) -> bool {
    world_runs(state.get(), &keep.map_or(KeepWorld(false), |k| *k))
}

/// The table open now, if any (game and table).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenTable(pub Option<(u8, u32)>);

// ---- the blobs ----------------------------------------------------------------------

#[derive(Default)]
pub struct W(pub Vec<u8>);

impl W {
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.u8(v.len().min(255) as u8);
        self.0.extend_from_slice(&v[..v.len().min(255)]);
        self
    }
    pub fn str(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }
}

pub struct R<'a>(pub &'a [u8]);

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    pub fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }
    pub fn f32(&mut self) -> Option<f32> {
        self.take(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).filter(|v| v.is_finite())
    }
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u8()? as usize;
        self.take(n)
    }
    pub fn str(&mut self) -> Option<String> {
        self.bytes().map(|b| String::from_utf8_lossy(b).into_owned())
    }
    pub fn done(&self) -> bool {
        self.0.is_empty()
    }
}

fn cards(w: &mut W, c: &[Card]) {
    let b: Vec<u8> = c.iter().map(|c| c.0).collect();
    w.bytes(&b);
}

fn read_cards(r: &mut R) -> Option<Vec<Card>> {
    r.bytes()?.iter().map(|&b| (b < 52).then_some(Card(b))).collect()
}

pub fn action_code(a: Action) -> u8 {
    match a {
        Action::Hit => 0,
        Action::Stay => 1,
        Action::Double => 2,
        Action::Split => 3,
        Action::Switch => 4,
        Action::Surrender => 5,
    }
}

pub fn action_of(c: u8) -> Option<Action> {
    Some(match c {
        0 => Action::Hit,
        1 => Action::Stay,
        2 => Action::Double,
        3 => Action::Split,
        4 => Action::Switch,
        5 => Action::Surrender,
        _ => return None,
    })
}

fn outcome_code(o: Option<Outcome>) -> u8 {
    match o {
        None => 0,
        Some(Outcome::Blackjack) => 1,
        Some(Outcome::Win) => 2,
        Some(Outcome::Push) => 3,
        Some(Outcome::Lose) => 4,
        Some(Outcome::Bust) => 5,
        Some(Outcome::Surrendered) => 6,
    }
}

fn outcome_of(c: u8) -> Option<Option<Outcome>> {
    Some(match c {
        0 => None,
        1 => Some(Outcome::Blackjack),
        2 => Some(Outcome::Win),
        3 => Some(Outcome::Push),
        4 => Some(Outcome::Lose),
        5 => Some(Outcome::Bust),
        6 => Some(Outcome::Surrendered),
        _ => return None,
    })
}

fn phase_code(p: Phase) -> u8 {
    match p {
        Phase::Betting => 0,
        Phase::Playing => 1,
        Phase::Over => 2,
    }
}

fn phase_of(c: u8) -> Option<Phase> {
    Some(match c {
        0 => Phase::Betting,
        1 => Phase::Playing,
        2 => Phase::Over,
        _ => return None,
    })
}

/// One hand as the table shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandView {
    pub cards: Vec<Card>,
    pub bet: u32,
    pub outcome: Option<Outcome>,
}

/// A seat at a blackjack table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatView {
    pub player: PlayerId,
    pub bet: u32,
    pub ready: bool,
    pub waiting: bool,
    /// Picked this round's move and waits for the other seats' (item 156).
    pub chose: bool,
    pub log: SeatLog,
    pub hands: Vec<HandView>,
}

/// A blackjack table: its owner's (shared, `fnv_game::blackjack::shared`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlackjackView {
    pub owner: PlayerId,
    pub round: u32,
    pub phase: Phase,
    pub dealer: Vec<Card>,
    pub hole_shown: bool,
    pub min_bet: u32,
    pub max_bet: u32,
    pub seats: Vec<SeatView>,
}

impl BlackjackView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u32(self.owner).u32(self.round).u8(phase_code(self.phase)).u8(u8::from(self.hole_shown)).u32(self.min_bet).u32(self.max_bet);
        cards(&mut w, &self.dealer);
        w.u8(self.seats.len() as u8);
        for s in &self.seats {
            w.u32(s.player).u32(s.bet).u8(u8::from(s.ready) | u8::from(s.waiting) << 1 | u8::from(s.chose) << 2);
            w.u32(s.log.round).u32(s.log.bet);
            cards(&mut w, &s.log.cards);
            w.u8(s.log.actions.len() as u8);
            for (a, n) in &s.log.actions {
                w.u8(action_code(*a)).u8(*n);
            }
            w.u8(s.hands.len() as u8);
            for h in &s.hands {
                cards(&mut w, &h.cards);
                w.u32(h.bet).u8(outcome_code(h.outcome));
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<BlackjackView> {
        let mut r = R(b);
        let owner = r.u32()?;
        let round = r.u32()?;
        let phase = phase_of(r.u8()?)?;
        let hole_shown = r.u8()? != 0;
        let (min_bet, max_bet) = (r.u32()?, r.u32()?);
        let dealer = read_cards(&mut r)?;
        let n = r.u8()? as usize;
        if n > fnv_game::blackjack::shared::MAX_SEATS {
            return None;
        }
        let mut seats = Vec::with_capacity(n);
        for _ in 0..n {
            let player = r.u32()?;
            let bet = r.u32()?;
            let flags = r.u8()?;
            let log_round = r.u32()?;
            let log_bet = r.u32()?;
            let log_cards = read_cards(&mut r)?;
            let na = r.u8()? as usize;
            let mut actions = Vec::with_capacity(na);
            for _ in 0..na {
                actions.push((action_of(r.u8()?)?, r.u8()?));
            }
            let nh = r.u8()? as usize;
            let mut hands = Vec::with_capacity(nh);
            for _ in 0..nh {
                hands.push(HandView { cards: read_cards(&mut r)?, bet: r.u32()?, outcome: outcome_of(r.u8()?)? });
            }
            seats.push(SeatView { player, bet, ready: flags & 1 != 0, waiting: flags & 2 != 0, chose: flags & 4 != 0, log: SeatLog { round: log_round, bet: log_bet, cards: log_cards, actions }, hands });
        }
        r.done().then_some(BlackjackView { owner, round, phase, dealer, hole_shown, min_bet, max_bet, seats })
    }

    pub fn of(owner: PlayerId, t: &fnv_game::blackjack::shared::Shared) -> BlackjackView {
        BlackjackView {
            owner,
            round: t.round,
            phase: t.phase,
            dealer: t.dealer.clone(),
            hole_shown: t.hole_shown,
            min_bet: t.rules.min_bet,
            max_bet: t.rules.max_bet,
            seats: t
                .seats
                .iter()
                .map(|s| SeatView {
                    player: s.player,
                    bet: s.bet,
                    ready: s.ready,
                    waiting: s.waiting(),
                    chose: s.chose(),
                    log: s.log.clone(),
                    hands: s.table.as_ref().filter(|_| s.log.round > 0).map(|t| t.hands.iter().map(|h| HandView { cards: h.cards.clone(), bet: h.bet, outcome: h.outcome }).collect()).unwrap_or_default(),
                })
                .collect(),
        }
    }
}

/// A player's choice at a blackjack table, for the server that deals it (online-server.md
/// §26.177). `Sit` carries the bet limits its game's script opened the table with: a new
/// table takes them (the server holds them within the casino's own limit), a table
/// already there keeps its own. The `chips` of `Bet` and `Act` are the player's game's
/// word, which the server does not take: it counts the chips on its own character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlackjackAction {
    Sit { min_bet: u32, max_bet: u32 },
    Leave,
    Bet { bet: u32, chips: u32 },
    Act { action: Action, chips: u32 },
}

/// The first byte of the server's own blackjack message: a table as it stands
/// ([`blackjack_table`]); no player's choice has it.
const BLACKJACK_TABLE: u8 = 4;

impl BlackjackAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match *self {
            BlackjackAction::Sit { min_bet, max_bet } => w.u8(0).u32(min_bet).u32(max_bet),
            BlackjackAction::Leave => w.u8(1),
            BlackjackAction::Bet { bet, chips } => w.u8(2).u32(bet).u32(chips),
            BlackjackAction::Act { action, chips } => w.u8(3).u8(action_code(action)).u32(chips),
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<BlackjackAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => BlackjackAction::Sit { min_bet: r.u32()?, max_bet: r.u32()? },
            1 => BlackjackAction::Leave,
            2 => BlackjackAction::Bet { bet: r.u32()?, chips: r.u32()? },
            3 => BlackjackAction::Act { action: action_of(r.u8()?)?, chips: r.u32()? },
            _ => return None,
        };
        r.done().then_some(a)
    }
}

/// The server's word of a blackjack table it deals (§26.177), sent as an action of the
/// table's casino to the players: the table as it stands, which each seat's game plays
/// its round from.
pub fn blackjack_table(view: &BlackjackView) -> Vec<u8> {
    let mut b = vec![BLACKJACK_TABLE];
    b.extend(view.encode());
    b
}

/// The table of a [`blackjack_table`] message; `None` for a player's choice.
pub fn blackjack_table_of(blob: &[u8]) -> Option<BlackjackView> {
    match blob.split_first() {
        Some((&BLACKJACK_TABLE, view)) => BlackjackView::decode(view),
        _ => None,
    }
}

/// A roulette table: the bets on it (bet point, chips), and the spin.
#[derive(Debug, Clone, PartialEq)]
pub struct RouletteView {
    pub bets: Vec<(String, u32)>,
    pub spinning: bool,
    /// While spinning, the pocket the ball will stop in; else the last one it came to rest in.
    pub pocket: Option<u8>,
    pub chips: u32,
    /// The player whose wheel it is (`crate::roulette::OnlineSeat`): this one, or the owner
    /// it bets at.
    pub owner: PlayerId,
    /// The owner's spins so far (a new one starts the others' wheels).
    pub spin: u32,
    /// The spin's sequence (1–3) and how far in it is, seconds.
    pub clip: u8,
    pub elapsed: f32,
    /// The player pressed Finish Bet: done betting for this spin (item 156).
    pub done: bool,
}

impl RouletteView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u8(u8::from(self.spinning)).u8(self.pocket.unwrap_or(255)).u32(self.chips).u8(self.bets.len().min(60) as u8);
        for (p, n) in self.bets.iter().take(60) {
            w.str(p).u32(*n);
        }
        w.u32(self.owner).u32(self.spin).u8(self.clip).f32(self.elapsed).u8(u8::from(self.done));
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<RouletteView> {
        let mut r = R(b);
        let spinning = r.u8()? != 0;
        let pocket = Some(r.u8()?).filter(|p| *p < 38);
        let chips = r.u32()?;
        let n = r.u8()? as usize;
        let mut bets = Vec::with_capacity(n);
        for _ in 0..n {
            bets.push((r.str()?, r.u32()?));
        }
        let (owner, spin, clip, elapsed, done) = (r.u32()?, r.u32()?, r.u8()?, r.f32()?, r.u8()? != 0);
        r.done().then_some(RouletteView { bets, spinning, pocket, chips, owner, spin, clip, elapsed, done })
    }
}

/// A roulette wheel's actions in online play (§26.60): the server spins every wheel.
///
/// - [`RouletteAction::Spin`] (the wheel's owner, its table the casino): every player at
///   the wheel is done betting; the owner's bets go with it (its view may not have reached
///   the server yet), the others' the server reads from their views.
/// - [`RouletteAction::Roll`] (the server, its table the owner): the pocket and the spin's
///   sequence. The owner turns its wheel to it, the others follow the owner's view as
///   before; each player's pay is the server's ([`RoulettePay`]), whatever a game shows.
///
/// `forced` is the test aid's pocket, which the server honours only behind
/// `NVF_SERVER_TEST_LINES`.
#[derive(Debug, Clone, PartialEq)]
pub enum RouletteAction {
    Spin { casino: u32, spin: u32, bets: Vec<(String, u32)>, forced: Option<u8> },
    Roll { owner: PlayerId, casino: u32, spin: u32, pocket: u8, clip: u8 },
}

/// The most bets a [`RouletteAction::Spin`] carries (as many as a view).
pub const ROULETTE_BETS: usize = 60;

impl RouletteAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match self {
            RouletteAction::Spin { casino, spin, bets, forced } => {
                w.u8(0).u32(*casino).u32(*spin).u8(forced.unwrap_or(255)).u8(bets.len().min(ROULETTE_BETS) as u8);
                for (p, n) in bets.iter().take(ROULETTE_BETS) {
                    w.str(p).u32(*n);
                }
            }
            RouletteAction::Roll { owner, casino, spin, pocket, clip } => {
                w.u8(1).u32(*owner).u32(*casino).u32(*spin).u8(*pocket).u8(*clip);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<RouletteAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => {
                let (casino, spin) = (r.u32()?, r.u32()?);
                let forced = Some(r.u8()?).filter(|p| *p < 38);
                let n = r.u8()? as usize;
                let mut bets = Vec::with_capacity(n);
                for _ in 0..n {
                    bets.push((r.str()?, r.u32()?));
                }
                RouletteAction::Spin { casino, spin, bets, forced }
            }
            1 => RouletteAction::Roll { owner: r.u32()?, casino: r.u32()?, spin: r.u32()?, pocket: r.u8()?, clip: r.u8()? },
            _ => return None,
        };
        r.done().then_some(a)
    }
}

/// What a roulette spin the server made pays one player: its bets' chips and the chips
/// back (stakes and winnings) for the pocket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoulettePay {
    pub player: PlayerId,
    pub bet: u32,
    pub pay: u32,
}

/// One spin at a slot machine as the host decided it (item 170, online): the machine (its
/// reference), the player it is for, that player's spin number at the machine, the bet,
/// the stops the reels come to and what the line pays, times the bet. The host is the
/// authority on `to` and `multiple`; the player pays itself from them (its own chips),
/// so the payout goes to the player who spun (`crate::slots::online`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotsPlay {
    pub machine: u32,
    pub player: PlayerId,
    pub spin: u32,
    pub bet: u32,
    pub to: [u8; 3],
    pub multiple: u32,
}

/// A slot machine's actions between the players (item 170, online): a guest asks the host
/// for a spin ([`SlotsAction::Spin`], its table the machine), the host answers with the
/// roll ([`SlotsAction::Roll`], its table the player it is for). `forced` is the test
/// aid's line (symbols 0..6), which the host honours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotsAction {
    Spin { machine: u32, casino: u32, spin: u32, bet: u32, forced: Option<[u8; 3]> },
    Roll(SlotsPlay),
}

impl SlotsAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match *self {
            SlotsAction::Spin { machine, casino, spin, bet, forced } => {
                w.u8(0).u32(machine).u32(casino).u32(spin).u32(bet);
                match forced {
                    Some(l) => w.u8(1).u8(l[0]).u8(l[1]).u8(l[2]),
                    None => w.u8(0),
                };
            }
            SlotsAction::Roll(p) => {
                w.u8(1).u32(p.machine).u32(p.player).u32(p.spin).u32(p.bet).u8(p.to[0]).u8(p.to[1]).u8(p.to[2]).u32(p.multiple);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<SlotsAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => {
                let (machine, casino, spin, bet) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
                let forced = match r.u8()? {
                    0 => None,
                    1 => Some([r.u8()?, r.u8()?, r.u8()?]),
                    _ => return None,
                };
                SlotsAction::Spin { machine, casino, spin, bet, forced }
            }
            1 => SlotsAction::Roll(SlotsPlay { machine: r.u32()?, player: r.u32()?, spin: r.u32()?, bet: r.u32()?, to: [r.u8()?, r.u8()?, r.u8()?], multiple: r.u32()? }),
            _ => return None,
        };
        r.done().then_some(a)
    }
}

/// A slot machine: the bet, the line (symbols 0..6) and what it last paid; and (item 170)
/// the placed machine (its reference, 0 for none), the stops the reels stand or stop at,
/// the spins made and how long the one turning has turned, so the others turn the reels
/// on that machine in their world (`crate::slots::machines`). The machine's part is a
/// tail a view without it lacks (read as no machine) [design: a game of the same protocol
/// without item 170 still reads the bet and the line].
#[derive(Debug, Clone, PartialEq)]
pub struct SlotsView {
    pub bet: u32,
    pub line: [u8; 3],
    pub spinning: bool,
    pub won: u32,
    pub chips: u32,
    pub machine: Option<u32>,
    pub stops: [u8; 3],
    pub spin: u32,
    pub elapsed: f32,
}

impl SlotsView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u32(self.bet).u8(self.line[0]).u8(self.line[1]).u8(self.line[2]).u8(u8::from(self.spinning)).u32(self.won).u32(self.chips);
        if let Some(m) = self.machine {
            w.u32(m).u8(self.stops[0]).u8(self.stops[1]).u8(self.stops[2]).u32(self.spin).f32(self.elapsed);
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<SlotsView> {
        let mut r = R(b);
        let mut v = SlotsView { bet: r.u32()?, line: [r.u8()?, r.u8()?, r.u8()?], spinning: r.u8()? != 0, won: r.u32()?, chips: r.u32()?, machine: None, stops: [0; 3], spin: 0, elapsed: 0.0 };
        if !r.done() {
            v.machine = Some(r.u32()?);
            v.stops = [r.u8()?, r.u8()?, r.u8()?];
            v.spin = r.u32()?;
            v.elapsed = r.f32()?;
        }
        r.done().then_some(v)
    }
}

/// Who throws for a darts side: a player, or [`DARTS_AI`].
pub const DARTS_AI: PlayerId = PlayerId::MAX;

/// Nobody throws (a players' match between turns): [`DartsView::thrower`].
pub const NOBODY_THROWS: PlayerId = PlayerId::MAX;

/// A darts board: the sides (who, score, this turn's darts as hit codes), whose turn.
#[derive(Debug, Clone, PartialEq)]
pub struct DartsView {
    pub owner: PlayerId,
    pub stake: u32,
    pub sides: Vec<(PlayerId, u32, Vec<fnv_game::darts::Hit>)>,
    pub up: u8,
    pub turn_over: bool,
    pub winner: Option<u8>,
    /// The thrower's aim now (board units), for the watchers' crosshair.
    pub aim: (f32, f32),
    /// The darts on the board this turn (board units).
    pub stuck: Vec<(f32, f32)>,
    /// A player asked to throw against the owner (a match not started).
    pub open_seat: bool,
    /// The thrower at the line: how far its dart is drawn back (0..255), and how many
    /// darts it has let go this turn (watchers pose its arm, `darts_arm.rs`).
    pub draw: u8,
    pub released: u8,
    /// The darts in the air: how long each has flown (hundredths of a second) and where it
    /// lands (board units), so watchers draw it flying from the hand as the thrower sees it.
    pub flights: Vec<(u8, f32, f32)>,
    /// The game's opponent at the board (its reference; 0 for none), so watchers put its
    /// weapon away as the thrower's game does.
    pub foe: u32,
    /// A players' match (items 126, 128): the players by seat (the owner first), whether
    /// they play as two teams (seats 0 and 2 against 1 and 3), and who throws now
    /// ([`NOBODY_THROWS`]: nobody). Empty for a match against the game's opponent or practice.
    pub players: Vec<PlayerId>,
    pub teams: bool,
    pub thrower: PlayerId,
    /// A match being gathered at the board ([`crate::match_lobby`]).
    pub lobby: Option<crate::match_lobby::LobbyView>,
    /// A players' match's stake ([`StakeView`]): from the gathering's end until the match
    /// is over.
    pub bets: Option<StakeView>,
}

fn hit_code(w: &mut W, h: fnv_game::darts::Hit) {
    w.u8(h.number).u8(h.multiplier | u8::from(h.off_board) << 4);
}

fn read_hit(r: &mut R) -> Option<fnv_game::darts::Hit> {
    let number = r.u8()?;
    let m = r.u8()?;
    Some(fnv_game::darts::Hit { number, multiplier: m & 0x0F, off_board: m & 0x10 != 0 })
}

/// A players' match's stake at a table, as its owner's view carries it to the others
/// (`crate::stake`; the owner leads and decides it): every seat's caps and last offer, the
/// owner's own among them, the stake once agreed, and the players who left a staked match
/// (each loses its own; the others share it).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StakeView {
    pub seats: Vec<(PlayerId, u32, Option<u32>)>,
    pub agreed: Option<u32>,
    pub gone: Vec<PlayerId>,
}

/// No offer yet, on the wire.
const NO_OFFER: u32 = u32::MAX;

impl StakeView {
    pub fn write(&self, w: &mut W) {
        w.u8(self.seats.len().min(4) as u8);
        for (p, funds, offer) in self.seats.iter().take(4) {
            w.u32(*p).u32(*funds).u32(offer.unwrap_or(NO_OFFER));
        }
        w.u32(self.agreed.unwrap_or(NO_OFFER));
        w.u8(self.gone.len().min(4) as u8);
        for p in self.gone.iter().take(4) {
            w.u32(*p);
        }
    }

    pub fn read(r: &mut R) -> Option<StakeView> {
        let n = r.u8()? as usize;
        if n > 4 {
            return None;
        }
        let mut seats = Vec::new();
        for _ in 0..n {
            seats.push((r.u32()?, r.u32()?, Some(r.u32()?).filter(|o| *o != NO_OFFER)));
        }
        let agreed = Some(r.u32()?).filter(|o| *o != NO_OFFER);
        let ng = r.u8()? as usize;
        if ng > 4 {
            return None;
        }
        let mut gone = Vec::new();
        for _ in 0..ng {
            gone.push(r.u32()?);
        }
        Some(StakeView { seats, agreed, gone })
    }
}

impl DartsView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u32(self.owner).u32(self.stake).u8(self.up).u8(u8::from(self.turn_over) | u8::from(self.open_seat) << 1).u8(self.winner.unwrap_or(255));
        w.f32(self.aim.0).f32(self.aim.1);
        w.u8(self.sides.len() as u8);
        for (who, score, darts) in &self.sides {
            w.u32(*who).u32(*score).u8(darts.len() as u8);
            for h in darts {
                hit_code(&mut w, *h);
            }
        }
        w.u8(self.stuck.len() as u8);
        for (x, z) in &self.stuck {
            w.f32(*x).f32(*z);
        }
        w.u8(self.draw).u8(self.released);
        w.u8(self.flights.len() as u8);
        for (age, x, z) in &self.flights {
            w.u8(*age).f32(*x).f32(*z);
        }
        w.u32(self.foe);
        // The players' match and the lobby: a trailing part, left out when neither is on.
        if !self.players.is_empty() || self.lobby.is_some() || self.bets.is_some() {
            w.u8(self.players.len().min(4) as u8);
            for p in self.players.iter().take(4) {
                w.u32(*p);
            }
            w.u8(u8::from(self.teams)).u32(self.thrower);
            match &self.lobby {
                Some(l) => {
                    w.u8(1);
                    l.write(&mut w);
                }
                None => {
                    w.u8(0);
                }
            }
            // The stake: a trailing part of its own, left out when there is none.
            if let Some(b) = &self.bets {
                b.write(&mut w);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<DartsView> {
        let mut r = R(b);
        let owner = r.u32()?;
        let stake = r.u32()?;
        let up = r.u8()?;
        let flags = r.u8()?;
        let winner = Some(r.u8()?).filter(|w| *w != 255);
        let aim = (r.f32()?, r.f32()?);
        let n = r.u8()? as usize;
        if n > 4 {
            return None;
        }
        let mut sides = Vec::new();
        for _ in 0..n {
            let who = r.u32()?;
            let score = r.u32()?;
            let nd = r.u8()? as usize;
            let mut darts = Vec::new();
            for _ in 0..nd.min(3) {
                darts.push(read_hit(&mut r)?);
            }
            sides.push((who, score, darts));
        }
        let ns = r.u8()? as usize;
        let mut stuck = Vec::new();
        for _ in 0..ns.min(3) {
            stuck.push((r.f32()?, r.f32()?));
        }
        let (draw, released) = (r.u8()?, r.u8()?);
        let nf = r.u8()? as usize;
        let mut flights = Vec::new();
        for _ in 0..nf.min(6) {
            flights.push((r.u8()?, r.f32()?, r.f32()?));
        }
        let foe = r.u32()?;
        let (mut players, mut teams, mut thrower, mut lobby) = (Vec::new(), false, NOBODY_THROWS, None);
        if !r.done() {
            let np = r.u8()? as usize;
            for _ in 0..np.min(4) {
                players.push(r.u32()?);
            }
            teams = r.u8()? != 0;
            thrower = r.u32()?;
            if r.u8()? != 0 {
                lobby = Some(crate::match_lobby::LobbyView::read(&mut r)?);
            }
        }
        let bets = if r.done() { None } else { Some(StakeView::read(&mut r)?) };
        r.done().then_some(DartsView { owner, stake, sides, up, turn_over: flags & 1 != 0, winner, aim, stuck, open_seat: flags & 2 != 0, draw, released, flights, foe, players, teams, thrower, lobby, bets })
    }
}

/// A player's move at another's darts board.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DartsAction {
    /// Take the board's second side (instead of the opponent).
    Join,
    Leave,
    /// A dart thrown, landing at (x, z) on the board.
    Throw(f32, f32),
    /// The turn handed over.
    Next,
    /// The answer to the board's invitation to a players' match (`match_lobby`).
    Answer(bool),
    /// A players' match's stake: this player's caps and its offer, when it made one
    /// (`crate::stake`; the owner's view answers with every seat's and the agreement).
    Bet { funds: u32, offer: Option<u32> },
}

impl DartsAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match *self {
            DartsAction::Join => w.u8(0),
            DartsAction::Leave => w.u8(1),
            DartsAction::Throw(x, z) => w.u8(2).f32(x).f32(z),
            DartsAction::Next => w.u8(3),
            DartsAction::Answer(yes) => w.u8(4).u8(u8::from(yes)),
            DartsAction::Bet { funds, offer } => w.u8(5).u32(funds).u32(offer.unwrap_or(NO_OFFER)),
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<DartsAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => DartsAction::Join,
            1 => DartsAction::Leave,
            2 => DartsAction::Throw(r.f32()?, r.f32()?),
            3 => DartsAction::Next,
            4 => DartsAction::Answer(r.u8()? != 0),
            5 => DartsAction::Bet { funds: r.u32()?, offer: Some(r.u32()?).filter(|o| *o != NO_OFFER) },
            _ => return None,
        };
        r.done().then_some(a)
    }
}

/// No player (a fillet challenge nobody has matched yet).
const NOBODY: PlayerId = PlayerId::MAX;

/// A five finger fillet table as its player plays it.
#[derive(Debug, Clone, PartialEq)]
pub struct FilletView {
    pub stake: u32,
    pub round: u8,
    pub hits: u32,
    pub required: u32,
    pub mistakes: u8,
    pub gap: u8,
    pub key: u8,
    pub clock: Option<f32>,
    /// `fnv_game::fillet::State` as 0 ready, 1 prompt, 2 between, 3 won, 4 lost.
    pub state: u8,
    /// A race (`fnv_game::fillet::race`): open to a match, or under way against `foe`.
    pub duel: Option<DuelView>,
}

/// A fillet race as one racer's table shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DuelView {
    pub bet: u32,
    /// The prompts' seed, the same for both racers.
    pub seed: u64,
    /// The other racer; `None` while the challenge is open.
    pub foe: Option<PlayerId>,
    /// Seconds raced (in the rounds).
    pub seconds: f32,
    /// A race of up to four (item 128): the racers it is for, this one counted, and all
    /// the other racers once it runs ([`NOBODY`] for an empty place).
    pub want: u8,
    pub rivals: [PlayerId; 3],
}

impl DuelView {
    /// The other racers of a race under way.
    pub fn rivals(&self) -> impl Iterator<Item = PlayerId> + '_ {
        self.rivals.iter().copied().filter(|r| *r != NOBODY)
    }

    /// Whether it races `p`.
    pub fn races(&self, p: PlayerId) -> bool {
        self.foe == Some(p) || self.rivals().any(|r| r == p)
    }
}

/// The places of [`DuelView::rivals`], from a list.
pub fn rival_places(list: &[PlayerId]) -> [PlayerId; 3] {
    let mut out = [NOBODY; 3];
    for (o, r) in out.iter_mut().zip(list) {
        *o = *r;
    }
    out
}

/// A player's move at another's fillet table: match its open challenge (the bet and the
/// seed it shows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilletAction {
    Match { bet: u32, seed: u64 },
}

impl FilletAction {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        match *self {
            FilletAction::Match { bet, seed } => w.u8(0).u32(bet).u32(seed as u32).u32((seed >> 32) as u32),
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<FilletAction> {
        let mut r = R(b);
        let a = match r.u8()? {
            0 => FilletAction::Match { bet: r.u32()?, seed: r.u32()? as u64 | (r.u32()? as u64) << 32 },
            _ => return None,
        };
        r.done().then_some(a)
    }
}

impl FilletView {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u32(self.stake).u8(self.round).u32(self.hits).u32(self.required).u8(self.mistakes).u8(self.gap).u8(self.key).f32(self.clock.unwrap_or(-1.0)).u8(self.state);
        match self.duel {
            None => w.u8(0),
            Some(d) => {
                w.u8(1).u32(d.bet).u32(d.seed as u32).u32((d.seed >> 32) as u32).u32(d.foe.unwrap_or(NOBODY)).f32(d.seconds);
                // A race of more than two: a trailing part.
                if d.want > 2 || d.rivals().count() > 1 {
                    w.u8(d.want).u32(d.rivals[0]).u32(d.rivals[1]).u32(d.rivals[2]);
                }
                &mut w
            }
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<FilletView> {
        let mut r = R(b);
        let v = FilletView {
            stake: r.u32()?,
            round: r.u8()?,
            hits: r.u32()?,
            required: r.u32()?,
            mistakes: r.u8()?,
            gap: r.u8()?,
            key: r.u8()?,
            clock: Some(r.f32()?).filter(|c| *c >= 0.0),
            state: r.u8()?,
            duel: match r.u8()? {
                0 => None,
                _ => Some(DuelView { bet: r.u32()?, seed: r.u32()? as u64 | (r.u32()? as u64) << 32, foe: Some(r.u32()?).filter(|f| *f != NOBODY), seconds: r.f32()?, want: 2, rivals: [NOBODY; 3] }),
            },
        };
        let mut v = v;
        if let (Some(d), false) = (v.duel.as_mut(), r.done()) {
            d.want = r.u8()?;
            d.rivals = [r.u32()?, r.u32()?, r.u32()?];
            if let (NOBODY, Some(f)) = (d.rivals[0], d.foe) {
                d.rivals[0] = f;
            }
        }
        r.done().then_some(v)
    }
}

fn hand_text(cards: &[Card]) -> String {
    let (t, soft) = fnv_game::blackjack::total(cards);
    let list: Vec<String> = cards.iter().map(|c| c.short()).collect();
    format!("{} ({}{t})", list.join(" "), if soft && t <= 21 { "soft " } else { "" })
}

fn outcome_word(o: Outcome) -> &'static str {
    match o {
        Outcome::Blackjack => "blackjack",
        Outcome::Win => "wins",
        Outcome::Push => "push",
        Outcome::Lose => "loses",
        Outcome::Bust => "bust",
        Outcome::Surrendered => "surrendered",
    }
}

/// The lines a watcher sees of `name`'s table [design: the words are NVForever's].
pub fn summary(tables: &Tables, name: &str, game: u8, blob: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    match game {
        game::BLACKJACK => {
            let Some(v) = BlackjackView::decode(blob) else { return out };
            let dealer = if v.dealer.is_empty() {
                "waiting for bets".to_string()
            } else if v.hole_shown || v.phase == Phase::Over {
                hand_text(&v.dealer)
            } else {
                format!("{} ??", v.dealer[0].short())
            };
            out.push(format!("{name}'s blackjack table. Dealer: {dealer}"));
            for s in &v.seats {
                let who = tables.name(s.player);
                if s.hands.is_empty() || s.log.round != v.round {
                    out.push(format!("  {who}: bet {}{}", s.bet, if s.ready { ", ready" } else { "" }));
                    continue;
                }
                for h in &s.hands {
                    let end = h.outcome.map(|o| format!(", {}", outcome_word(o))).unwrap_or_default();
                    out.push(format!("  {who}: {} bet {}{end}{}", hand_text(&h.cards), h.bet, if s.waiting { " (stays)" } else { "" }));
                }
            }
        }
        game::ROULETTE => {
            let Some(v) = RouletteView::decode(blob) else { return out };
            let total: u32 = v.bets.iter().map(|b| b.1).sum();
            let state = if v.spinning { "the wheel spins".to_string() } else { v.pocket.map(|p| format!("last: {}", fnv_game::roulette::pocket_name(p))).unwrap_or_else(|| "placing bets".into()) };
            out.push(format!("{name} at roulette: {total} on the table, {state}"));
            let bets: Vec<String> = v.bets.iter().take(6).map(|(p, n)| format!("{n} on {}", fnv_game::roulette::spot(p).map(|s| s.label()).unwrap_or_else(|| p.clone()))).collect();
            if !bets.is_empty() {
                out.push(format!("  {}{}", bets.join(", "), if v.bets.len() > 6 { ", ..." } else { "" }));
            }
        }
        game::SLOTS => {
            let Some(v) = SlotsView::decode(blob) else { return out };
            let line: Vec<&str> = v.line.iter().map(|s| fnv_game::slots::NAMES.get(*s as usize).copied().unwrap_or("?")).collect();
            let state = if v.spinning { "spinning".to_string() } else if v.won > 0 { format!("won {}", v.won) } else { line.join(" | ") };
            out.push(format!("{name} at the slots: bet {}, {state}", v.bet));
        }
        game::DARTS => {
            let Some(v) = DartsView::decode(blob) else { return out };
            let mut line = format!("{name}'s darts{}:", if v.stake > 0 { format!(" for {} caps", v.stake) } else { String::new() });
            for (i, (who, score, darts)) in v.sides.iter().enumerate() {
                let who = if *who == DARTS_AI { "Opponent".to_string() } else { tables.name(*who) };
                let up = if i as u8 == v.up && v.winner.is_none() { "*" } else { "" };
                let thrown: Vec<String> = darts.iter().map(|h| h.label()).collect();
                line.push_str(&format!(" {up}{who} {score}{}", if thrown.is_empty() { String::new() } else { format!(" [{}]", thrown.join(" ")) }));
            }
            out.push(line);
            if let Some(w) = v.winner {
                let who = v.sides.get(w as usize).map(|s| if s.0 == DARTS_AI { "The opponent".to_string() } else { tables.name(s.0) }).unwrap_or_default();
                out.push(format!("  {who} checked out"));
            } else if v.open_seat {
                out.push("  Open darts at the same board to throw against them".into());
            }
        }
        game::FILLET => {
            let Some(v) = FilletView::decode(blob) else { return out };
            if let Some(d) = v.duel.filter(|d| d.foe.is_none()) {
                out.push(format!("{name} challenges anyone to five finger fillet for {} caps", d.bet));
                out.push("  Open the same knife to match the bet".into());
                return out;
            }
            let state = match v.state {
                0 => "about to start".to_string(),
                2 => format!("round {} done", v.round),
                3 => "won".to_string(),
                4 => "lost".to_string(),
                _ => format!("round {}/3, {}/{} stabs, {} {}", v.round, v.hits, v.required, v.mistakes, if v.mistakes == 1 { "mistake" } else { "mistakes" }),
            };
            if let Some((d, foe)) = v.duel.and_then(|d| d.foe.map(|f| (d, f))) {
                let state = if v.state == 0 { "the countdown".to_string() } else { state };
                let foe = if tables.me == Some(foe) { "you".to_string() } else { tables.name(foe) };
                out.push(format!("{name} races {foe} at five finger fillet for {} caps: {state}, {:.1} s", d.bet, d.seconds));
                return out;
            }
            let clock = v.clock.map(|c| format!(", {c:.0} s left")).unwrap_or_default();
            out.push(format!("{name} at five finger fillet{}: {state}{clock}", if v.stake > 0 { format!(" for {} caps", v.stake) } else { String::new() }));
        }
        game::POOL => return crate::pool::summary(tables, name, blob),
        game::ARMWRESTLE => {
            if let Some(v) = crate::online::minigames::armwrestle::ArmView::decode(blob) {
                let who = |w: crate::online::minigames::armwrestle::Wrestler| match w {
                    crate::online::minigames::armwrestle::Wrestler::Player(p) => tables.name(p),
                    crate::online::minigames::armwrestle::Wrestler::Npc(_) => "the local".to_string(),
                };
                out.push(crate::online::minigames::armwrestle::summary(who, &v));
            }
        }
        game::DRINK => {
            // Not for a drinker in it: its own screen shows the contest, and nothing is
            // drawn over a game (owner, 2026-11-12).
            if let Some(v) = crate::online::minigames::drink::DrinkView::decode(blob).filter(|v| tables.me.is_none_or(|me| v.slot_of(me).is_none())) {
                out.push(crate::online::minigames::drink::summary(|p| tables.name(p), &v));
            }
        }
        game::POKER => match crate::poker::online::PeerView::decode(blob) {
            Some(crate::poker::online::PeerView::Table(v)) => {
                let casino = crate::poker::Casino::from_letter(&v.casino.to_string()).map_or("a card table", |c| c.title());
                let state = if v.street == fnv_game::poker::Street::Over { "between hands".to_string() } else { format!("{}, pot {}", v.street.name(), v.pot()) };
                out.push(format!("{name}'s poker table at {casino}: hand {}, {state}", v.hand));
                let people: Vec<String> = v.seats.iter().filter(|s| s.player != crate::poker::online::NOBODY && !s.out).map(|s| format!("{} {}", if tables.me == Some(s.player) { "you".to_string() } else { tables.name(s.player) }, s.stack)).collect();
                out.push(format!("  At the table: {}", people.join(", ")));
                if v.seats.iter().filter(|s| s.player != crate::poker::online::NOBODY).count() < 4 {
                    out.push("  Open poker near them to take a seat".into());
                }
            }
            Some(crate::poker::online::PeerView::Guest { owner }) => {
                let at = if tables.me == Some(owner) { "your".to_string() } else { format!("{}'s", tables.name(owner)) };
                out.push(format!("{name} plays at {at} poker table"));
            }
            None => {}
        },
        _ => {}
    }
    out
}

#[derive(Component)]
struct WatchPanel;

pub struct OnlineTablesPlugin;

impl Plugin for OnlineTablesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tables>().init_resource::<KeepWorld>().init_resource::<OpenTable>().add_systems(Update, (publish, keep_world, watch_panel).chain().in_set(crate::PlaySet::Ui));
    }
}

/// What this player's table shows, for the others: whichever table is open.
#[allow(clippy::type_complexity)]
pub(crate) fn publish(
    mut tables: ResMut<Tables>,
    mut open: ResMut<OpenTable>,
    time: crate::pause::AidTime,
    (bj, rl, sl): (Option<Res<crate::blackjack::BlackjackScreen>>, Option<Res<crate::roulette::RouletteScreen>>, Option<Res<crate::slots::SlotsScreen>>),
    (darts, fillet, poker): (Option<Res<crate::minigames::DartsScreen>>, Option<Res<crate::minigames::FilletScreen>>, Option<Res<crate::poker::PokerScreen>>),
    (pvp, foe): (Option<Res<crate::caravan::PvpWire>>, Option<Res<crate::darts_foes::DartsOpponent>>),
    (pool, arm, arm_seat, drink): (Option<Res<crate::pool::PoolScreen>>, Option<Res<crate::online::minigames::armwrestle::ArmOut>>, Option<Res<crate::online::minigames::armwrestle::ArmSeat>>, Option<Res<crate::online::minigames::drink::DrinkOut>>),
) {
    let now = time.elapsed_secs();
    let me = tables.me.unwrap_or(0);
    let mut out: Option<(u32, u8, Vec<u8>)> = None;
    let mut at: Option<(u8, u32)> = None;
    if let Some(s) = bj.as_deref().and_then(|b| b.0.as_ref()) {
        at = Some((game::BLACKJACK, s.casino.0));
        out = s.shared.as_ref().and_then(|sh| sh.view.clone()).map(|v| (s.casino.0, game::BLACKJACK, v));
    }
    if let Some(s) = rl.as_deref().and_then(|r| r.0.as_ref()) {
        at = Some((game::ROULETTE, s.casino.0));
        let (spinning, pocket, clip, elapsed) = match s.phase {
            crate::roulette::Phase::Betting => (false, s.last, 0, 0.0),
            crate::roulette::Phase::Spinning { since, clip, pocket } => (true, Some(pocket), clip, now - since),
            crate::roulette::Phase::Paid { pocket, clip, since, .. } => (false, Some(pocket), clip, now - since),
        };
        let (owner, spin) = s.online.as_ref().map_or((me, 0), |c| (c.owner, c.spins));
        let v = RouletteView { bets: s.table.bets.iter().map(|(spot, n)| (spot.point.clone(), *n)).collect(), spinning, pocket, chips: s.chips, owner, spin, clip, elapsed, done: s.confirmed };
        out = Some((s.casino.0, game::ROULETTE, v.encode()));
    }
    if let Some(s) = sl.as_deref().and_then(|r| r.0.as_ref()) {
        at = Some((game::SLOTS, s.casino.0));
        let line = s.line();
        let (spinning, won) = match s.phase {
            crate::slots::Phase::Spinning { .. } => (true, 0),
            crate::slots::Phase::Paid { .. } => (false, fnv_game::slots::multiple(line) * s.bet),
            crate::slots::Phase::Betting => (false, 0),
        };
        let elapsed = match s.phase {
            crate::slots::Phase::Spinning { since, .. } => now - since,
            _ => 0.0,
        };
        let v = SlotsView { bet: s.bet, line, spinning, won, chips: s.chips, machine: s.machine.map(|m| m.0), stops: s.stops.map(|x| x as u8), spin: s.spins, elapsed };
        out = Some((s.casino.0, game::SLOTS, v.encode()));
    }
    if let Some(d) = darts.as_deref().and_then(|d| d.0.as_ref()) {
        at = Some((game::DARTS, d.board));
        let foe = foe.as_deref().and_then(|o| o.0.as_ref()).filter(|o| o.board == d.board && !o.gone).map(|o| o.actor.0);
        out = crate::minigames::darts_view(d, me, now, foe).map(|v| (d.board, game::DARTS, v.encode()));
    }
    if let Some(f) = fillet.as_deref().and_then(|f| f.0.as_ref()) {
        at = Some((game::FILLET, f.knife));
        out = crate::minigames::fillet_view(f).map(|v| (f.knife, game::FILLET, v.encode()));
    }
    if let Some(p) = pool.as_deref().and_then(|p| p.0.as_ref()) {
        at = Some((game::POOL, p.table_ref));
        out = crate::pool::pool_view(p, me, now).map(|v| (p.table_ref, game::POOL, v.encode()));
    }
    if let Some(p) = poker.as_deref().and_then(|p| p.0.as_ref()) {
        at = Some((game::POKER, p.casino.deck() as u32));
        out = p.online_view(&tables).map(|(id, blob)| (id, game::POKER, blob));
    }
    if let Some(mate) = pvp.and_then(|w| w.playing) {
        at = Some((game::CARAVAN, mate));
    }
    // An arm wrestling match this game decides (`crate::online::minigames::armwrestle`), when no other
    // table of this player's is open.
    if let (None, Some((table, blob))) = (out.as_ref(), arm.as_deref().and_then(|a| a.0.clone())) {
        at = at.or(Some((game::ARMWRESTLE, table)));
        out = Some((table, game::ARMWRESTLE, blob));
    }
    // A drinking contest this game decides (`crate::online::minigames::drink`), when no other table of
    // this player's is open.
    if let (None, Some((bottle, blob))) = (out.as_ref(), drink.as_deref().and_then(|d| d.0.clone())) {
        at = at.or(Some((game::DRINK, bottle)));
        out = Some((bottle, game::DRINK, blob));
    }
    // Seated at the arm wrestling table: its match is on this player's screen already.
    if let Some((table, _, _)) = arm_seat.as_deref().and_then(|s| s.at) {
        at = at.or(Some((game::ARMWRESTLE, table)));
    }
    open.set_if_neq(OpenTable(at));
    if tables.out != out {
        tables.out = out;
    }
}

static KEEPS_WORLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether an online minigame table is open now (for the world's code outside Bevy's
/// resources: the residents' thinking, nvforever `residents.rs`).
pub fn keeps_world() -> bool {
    KEEPS_WORLD.load(std::sync::atomic::Ordering::Relaxed)
}

/// In online play a minigame table does not hold the world.
fn keep_world(tables: Res<Tables>, open: Res<OpenTable>, mut keep: ResMut<KeepWorld>) {
    // Nor does anything else a player opens: a conversation, a container, the pause
    // menu (owner, 2026-11-10: "World shouldn't pause when host does something that
    // pauses it ... it's online! There's no pausing!"; queue item 195).
    let _ = &open;
    let on = tables.on;
    KEEPS_WORLD.store(on, std::sync::atomic::Ordering::Relaxed);
    keep.set_if_neq(KeepWorld(on));
}

/// The watchers' panel: the near players' tables. Not over a match's end view, which
/// hides the whole HUD (`crate::hud::HudView::end_view`) [design: ship 14's laptop
/// slots-coop exit, 2026-11-12: "Guest at the slots: bet 10, spinning" stayed over the
/// host's seated end view].
fn watch_panel(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut tables: ResMut<Tables>,
    open: Res<OpenTable>,
    hud: Option<Res<crate::hud::HudView>>,
    mut panel: Query<(&mut Text, &mut Visibility), With<WatchPanel>>,
) {
    let now = time.elapsed_secs();
    tables.seen.retain(|_, v| now - v.3 < VIEW_STALE);
    let mut lines = Vec::new();
    if tables.on {
        for p in tables.near.clone() {
            // A player at this player's own table is on its felt already.
            if let Some((_, g, b)) = tables.view(p).filter(|(t, g, _)| open.0 != Some((*g, *t))) {
                lines.extend(summary(&tables, &tables.name(p), g, b));
            }
        }
    }
    let text = lines.join("\n");
    match panel.single_mut() {
        Ok((mut t, mut vis)) => {
            if t.0 != text {
                t.0 = text.clone();
            }
            let cut = hud.as_deref().is_some_and(|h| h.end_view);
            vis.set_if_neq(if text.is_empty() || cut { Visibility::Hidden } else { Visibility::Inherited });
        }
        Err(_) if !text.is_empty() => {
            commands.spawn((
                WatchPanel,
                Node { position_type: PositionType::Absolute, right: Val::Px(16.0), top: Val::Px(16.0), max_width: Val::Percent(45.0), padding: UiRect::all(Val::Px(8.0)), ..default() },
                BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
                Text::new(text),
                TextFont { font_size: FontSize::Px(15.0), ..default() },
                TextColor(Color::srgb(0.98, 0.78, 0.35)),
                GlobalZIndex(30),
            ));
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_game::blackjack::shared::Shared;
    use fnv_game::blackjack::Rules;
    use rand_chacha::ChaCha8Rng;
    use rand_core::SeedableRng;

    #[test]
    fn a_shared_blackjack_table_round_trips_and_fits() {
        let mut t = Shared::new(Rules { min_bet: 5, max_bet: 200, payout: 1.5, stay_soft17: true }, 6, 0.75, ChaCha8Rng::seed_from_u64(1));
        for p in 0..4 {
            t.sit(p);
            t.bet(p, 25, 500).unwrap();
        }
        t.deal().unwrap();
        // Every seat hits each turn until none can (the picks resolve together, item 156).
        while (0..4).any(|p| t.legal(p).hit) {
            for p in 0..4 {
                if t.legal(p).hit {
                    t.act(p, Action::Hit, 0).unwrap();
                }
            }
        }
        let v = BlackjackView::of(0, &t);
        let b = v.encode();
        assert!(b.len() < nvf_net_table_max(), "{} bytes", b.len());
        assert_eq!(BlackjackView::decode(&b), Some(v.clone()));
        // The server's message of it: one byte more, and no player's choice.
        let told = blackjack_table(&v);
        assert!(told.len() <= nvf_net_table_max(), "{} bytes", told.len());
        assert_eq!(blackjack_table_of(&told), Some(v.clone()));
        assert_eq!(BlackjackAction::decode(&told), None);
        assert_eq!(blackjack_table_of(&BlackjackAction::Leave.encode()), None);
        assert!(BlackjackView::decode(&b[..b.len() - 1]).is_none());
        let tables = Tables::default();
        let lines = summary(&tables, "Host", game::BLACKJACK, &b);
        assert_eq!(lines.len(), 1 + v.seats.iter().map(|s| s.hands.len().max(1)).sum::<usize>(), "{lines:?}");
    }

    /// nvf-net's TABLE_MAX (this crate does not depend on it).
    fn nvf_net_table_max() -> usize {
        1100
    }

    #[test]
    fn actions_and_views_round_trip() {
        for a in [BlackjackAction::Sit { min_bet: 5, max_bet: 200 }, BlackjackAction::Leave, BlackjackAction::Bet { bet: 50, chips: 900 }, BlackjackAction::Act { action: Action::Split, chips: 12 }] {
            assert_eq!(BlackjackAction::decode(&a.encode()), Some(a));
        }
        for a in [DartsAction::Join, DartsAction::Leave, DartsAction::Next, DartsAction::Throw(1.5, -7.25)] {
            assert_eq!(DartsAction::decode(&a.encode()), Some(a));
        }
        assert_eq!(DartsAction::decode(&DartsAction::Throw(f32::NAN, 0.0).encode()), None);
        let r = RouletteView { bets: vec![("A01".into(), 10), ("RED".into(), 25)], spinning: true, pocket: Some(37), chips: 300, owner: 1, spin: 4, clip: 2, elapsed: 3.5, done: true };
        assert_eq!(RouletteView::decode(&r.encode()), Some(r));
        let s = SlotsView { bet: 10, line: [2, 2, 6], spinning: false, won: 300, chips: 50, machine: None, stops: [0; 3], spin: 0, elapsed: 0.0 };
        assert_eq!(SlotsView::decode(&s.encode()), Some(s.clone()));
        let m = SlotsView { machine: Some(0x0016_546A), stops: [3, 9, 13], spin: 4, elapsed: 1.25, spinning: true, ..s };
        assert_eq!(SlotsView::decode(&m.encode()), Some(m.clone()));
        // A view cut short in its tail is refused.
        let b = m.encode();
        assert_eq!(SlotsView::decode(&b[..b.len() - 2]), None);
        let spin = SlotsAction::Spin { machine: 0x0016_546A, casino: 0x0014_4C3F, spin: 3, bet: 5, forced: Some([6, 6, 6]) };
        assert_eq!(SlotsAction::decode(&spin.encode()), Some(spin));
        let plain = SlotsAction::Spin { machine: 0x0016_546A, casino: 0x0014_4C3F, spin: 1, bet: 1, forced: None };
        assert_eq!(SlotsAction::decode(&plain.encode()), Some(plain));
        let roll = SlotsAction::Roll(SlotsPlay { machine: 0x0016_546A, player: 2, spin: 3, bet: 5, to: [3, 9, 13], multiple: 160 });
        assert_eq!(SlotsAction::decode(&roll.encode()), Some(roll.clone()));
        assert_eq!(SlotsAction::decode(&roll.encode()[..5]), None);
        let d = DartsView {
            owner: 1,
            stake: 100,
            sides: vec![(1, 121, vec![fnv_game::darts::score_at(0.0, 7.0)]), (DARTS_AI, 301, Vec::new())],
            up: 0,
            turn_over: false,
            winner: None,
            aim: (0.5, 6.9),
            stuck: vec![(0.0, 7.0)],
            open_seat: true,
            draw: 200,
            released: 2,
            flights: vec![(12, -1.5, 3.25)],
            foe: 0x0015_D787,
            players: Vec::new(),
            teams: false,
            thrower: NOBODY_THROWS,
            lobby: None,
            bets: None,
        };
        assert_eq!(DartsView::decode(&d.encode()), Some(d.clone()));
        // A players' match being staked: the seats' offers, then agreed with one gone.
        let staking = DartsView { players: vec![1, 2, 3], bets: Some(StakeView { seats: vec![(1, 500, Some(60)), (2, 300, None), (3, 90, Some(60))], agreed: None, gone: Vec::new() }), ..d.clone() };
        assert_eq!(DartsView::decode(&staking.encode()), Some(staking.clone()));
        let agreed = DartsView { bets: Some(StakeView { agreed: Some(0), gone: vec![3], ..staking.bets.clone().unwrap() }), lobby: Some(crate::match_lobby::LobbyView { mode: 1, seats: Vec::new() }), ..staking.clone() };
        assert_eq!(DartsView::decode(&agreed.encode()), Some(agreed.clone()));
        for a in [DartsAction::Bet { funds: 300, offer: None }, DartsAction::Bet { funds: 300, offer: Some(0) }] {
            assert_eq!(DartsAction::decode(&a.encode()), Some(a));
        }
        // Four players in two teams, and a lobby.
        let four = DartsView {
            sides: vec![(1, 301, Vec::new()), (2, 280, Vec::new())],
            players: vec![1, 2, 3, 4],
            teams: true,
            thrower: 3,
            lobby: Some(crate::match_lobby::LobbyView { mode: 3, seats: vec![(2, crate::match_lobby::Seat::Here)] }),
            ..d.clone()
        };
        assert_eq!(DartsView::decode(&four.encode()), Some(four.clone()));
        let ffa = DartsView { sides: vec![(1, 301, Vec::new()), (2, 301, Vec::new()), (3, 301, Vec::new()), (4, 301, Vec::new())], players: vec![1, 2, 3, 4], teams: false, thrower: 2, lobby: None, ..d.clone() };
        assert_eq!(DartsView::decode(&ffa.encode()), Some(ffa));
        for yes in [true, false] {
            assert_eq!(DartsAction::decode(&DartsAction::Answer(yes).encode()), Some(DartsAction::Answer(yes)));
        }
        let f = FilletView { stake: 20, round: 2, hits: 5, required: 18, mistakes: 1, gap: 3, key: 2, clock: Some(41.5), state: 1, duel: None };
        assert_eq!(FilletView::decode(&f.encode()), Some(f.clone()));
        // A race: open, then under way; the seed's high half survives.
        let open = FilletView { duel: Some(DuelView { bet: 40, seed: 0x1234_5678_9ABC_DEF0, foe: None, seconds: 0.0, want: 2, rivals: [NOBODY; 3] }), ..f.clone() };
        assert_eq!(FilletView::decode(&open.encode()), Some(open.clone()));
        let mut tables = Tables::default();
        tables.names.insert(2, "Bo".into());
        assert!(summary(&tables, "Ann", game::FILLET, &open.encode())[0].contains("challenges anyone"));
        // A race of four: its racers go along.
        let four = FilletView { duel: Some(DuelView { foe: Some(2), seconds: 3.0, want: 4, rivals: rival_places(&[2, 3, 4]), ..open.duel.unwrap() }), ..f.clone() };
        assert_eq!(FilletView::decode(&four.encode()), Some(four.clone()));
        assert!(four.duel.unwrap().races(4) && !four.duel.unwrap().races(5));
        let racing = FilletView { duel: Some(DuelView { foe: Some(2), seconds: 12.25, ..open.duel.unwrap() }), ..f.clone() };
        assert_eq!(FilletView::decode(&racing.encode()), Some(racing.clone()));
        let line = &summary(&tables, "Ann", game::FILLET, &racing.encode())[0];
        assert!(line.contains("races Bo") && line.contains("12.2"), "{line}");
        let m = FilletAction::Match { bet: 40, seed: 0xFEDC_BA98_7654_3210 };
        assert_eq!(FilletAction::decode(&m.encode()), Some(m));
        let tables = Tables::default();
        assert!(summary(&tables, "Ann", game::DARTS, &d.encode())[0].contains("T20"));
        assert!(summary(&tables, "Ann", game::FILLET, &f.encode())[0].contains("5/18"));
        assert!(summary(&tables, "Ann", game::ROULETTE, &[1, 2]).is_empty(), "a bad blob shows nothing");
    }

    #[test]
    fn the_world_goes_on_behind_a_table_online_only() {
        use crate::PlayState;
        assert!(world_runs(&PlayState::Playing, &KeepWorld(false)));
        assert!(!world_runs(&PlayState::Menu, &KeepWorld(false)));
        assert!(world_runs(&PlayState::Menu, &KeepWorld(true)));
        assert!(!world_runs(&PlayState::Loading, &KeepWorld(true)));
    }

    #[test]
    fn actions_are_taken_by_game() {
        let mut t = Tables { on: true, ..default() };
        t.actions_in.push((1, 7, game::DARTS, vec![3]));
        t.actions_in.push((2, 8, game::BLACKJACK, vec![0]));
        assert_eq!(t.take_actions(game::BLACKJACK), vec![(2, 8, vec![0])]);
        assert_eq!(t.actions_in.len(), 1);
        t.send(1, 2, vec![]);
        assert_eq!(t.actions_out.len(), 1);
    }

    #[test]
    fn a_roulette_spin_and_its_roll_read_back() {
        let spin = RouletteAction::Spin { casino: 0x0014_4C3F, spin: 3, bets: vec![("D12".into(), 25), ("S08".into(), 10)], forced: Some(17) };
        assert_eq!(RouletteAction::decode(&spin.encode()), Some(spin));
        let open = RouletteAction::Spin { casino: 1, spin: 1, bets: Vec::new(), forced: None };
        assert_eq!(RouletteAction::decode(&open.encode()), Some(open));
        let roll = RouletteAction::Roll { owner: 7, casino: 1, spin: 1, pocket: 37, clip: 2 };
        assert_eq!(RouletteAction::decode(&roll.encode()), Some(roll.clone()));
        let mut long = roll.encode();
        long.push(0);
        assert_eq!(RouletteAction::decode(&long), None, "a blob with more after it is not read");
    }
}
