//! The blackjack tables an online server deals (private fork,
//! docs/design/online-server.md §26.177). Before, the first player to sit at a casino's
//! table owned it: its game held the shoe and dealt every seat, so a forged game could
//! deal itself any hand (within `wagers`' limit of three chips for one staked).
//!
//! - **The tables are the server's** ([`BlackjackTables`]): each is a
//!   `fnv_game::blackjack::shared::Shared` (the shoe, the dealer's cards, every seat),
//!   as a player's game held it before, unchanged. A player who opens blackjack asks for
//!   a seat (`BlackjackAction::Sit`, the table its casino): at the table of a player
//!   near it at that casino with a seat free, else at a new one, with the casino's own
//!   decks, shuffle and payout (CSNO) and the bet limits the player's script opened the
//!   menu with (the server does not run that script; the highest bet is held to the
//!   casino's winnings limit).
//! - **The choices** (`Bet`, `Act`, `Leave`) are taken on the server's table. The chips a
//!   player may bet are those the server counts on its character, not its game's word;
//!   a player banned at the casino is dealt no hand.
//! - **The table is told** to the players as it changes, and once a second
//!   (`tables::blackjack_table`, an action from the server): each seat's game plays its
//!   round from the seat's log, as it did from the owner's.
//! - **The pay** is the server's: as a seat's round ends, what its hands staked and bring
//!   back goes to `wagers`' rolls, and a win at blackjack is given only as that roll has
//!   it. A new round is not dealt while a seat's win of the last is still on its way (up
//!   to [`OWED_WAIT`]); a stake left up from an earlier round (its player left in the
//!   middle of it, or never asked for its pay) is lost as the next is dealt.
//!
//! Not yet [design]: the dealer's hole card goes to the players' games with the deal (a
//! seat's log holds it, the games draw it face down), so a forged game can read it; the
//! bet limits are the first player's word. Log: `blackjack: ...`.

use super::wagers;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::blackjack::shared::{Shared, MAX_SEATS};
use fnv_game::blackjack::{Phase, Rules};
use fnv_sim::FormId;
use nvf_net::sessions::SessionId;
use nvf_play::online::minigames::tables::{self, game, BlackjackAction, BlackjackView, Tables};
use nvf_play::online::PlayerId;
use nvf_play::wager::Payer;
use std::collections::HashMap;

/// A table is told again this often, changed or not (seconds; a player's game gives a
/// table up after `tables::VIEW_STALE` and `nvf_play::blackjack::OWNER_GONE` unheard).
const TELL_EVERY: f32 = 1.0;
/// How long a deal waits for a seat's win of the round before to be paid (seconds).
const OWED_WAIT: f32 = 5.0;

/// One table.
struct Table {
    casino: u32,
    shared: Shared,
    /// What the players were told of it last, and when.
    told: Vec<u8>,
    told_at: f32,
    /// The round whose pay each seat's player was last given a roll for.
    rolled: HashMap<PlayerId, u32>,
}

/// The server's blackjack tables (module notes).
#[derive(Resource, Default)]
pub struct BlackjackTables {
    tables: Vec<Table>,
    /// Tables made so far (each shoe's seed takes it).
    made: u64,
    /// The players with a win not yet paid, since when.
    owed: HashMap<SessionId, f32>,
}

/// Whether two players stand at the same table: the same place, within the tables' range.
fn near(a: Option<(nvf_net::net::Place, [f32; 3])>, b: Option<(nvf_net::net::Place, [f32; 3])>) -> bool {
    match (a, b) {
        (Some((pa, fa)), Some((pb, fb))) => pa == pb && (0..3).map(|k| (fa[k] - fb[k]).powi(2)).sum::<f32>() <= tables::WATCH_RANGE.powi(2),
        _ => false,
    }
}

/// The bet limits of a new table: the player's script's, held to at least one chip and
/// at most the casino's winnings limit (pure).
fn limits(min_bet: u32, max_bet: u32, max_winnings: u32) -> (u32, u32) {
    let min = min_bet.max(1);
    (min, max_bet.clamp(min, max_winnings.max(min)))
}

/// What a seat's round, once over, staked and brings back (pure): `None` while it plays.
fn round_pay(seat: &fnv_game::blackjack::shared::SharedSeat, round: u32) -> Option<(i64, i64)> {
    let t = seat.table.as_ref().filter(|t| seat.log.round == round && round > 0 && t.phase != Phase::Playing && !seat.waiting())?;
    Some((i64::from(t.staked()), t.hands.iter().map(|h| i64::from(h.paid)).sum()))
}

/// The server, each frame (module notes); before `wagers::wagers_server`, which pays.
#[allow(clippy::too_many_arguments)]
pub fn blackjack_server(
    time: Res<Time>,
    online_state: Res<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    sessions: Res<crate::online::Sessions>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    tables: Option<ResMut<Tables>>,
    mut bj: ResMut<BlackjackTables>,
) {
    let Some(mut t) = tables else { return };
    let heard = t.take_actions(game::BLACKJACK);
    if online_state.link.is_none() {
        *bj = BlackjackTables::default();
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref(), script.as_deref().and_then(|s| s.rt.as_ref())) else { return };
    let now = time.elapsed_secs();
    let chars = &mut *chars;
    let bj = &mut *bj;
    // Where a player stands; none once it is gone, or while its connection is lost (its
    // body may stand on for minutes, `offline_body`: the table does not wait for it).
    let at = |p: PlayerId| sessions.by_public(p).and_then(|s| online_state.peers.of(s)).filter(|p| !p.lost).and_then(|p| p.samples.back()).map(|(_, s)| (s.place, s.feet));
    let name = |p: PlayerId| sessions.by_public(p).and_then(|s| sessions.name(s)).unwrap_or("?").to_string();
    let bans = !rt.game.tweaks.no_casino_bans;
    for (slot, casino, blob) in heard {
        // A server hears a table action from its sender's slot (`Peers`), not its public
        // id: the seats, and what the players are told of them, go by the public id of the
        // session live in that slot (batch 22: a player whose slot was not its public id
        // was never seated, or would have played another player's seat).
        let Some(id) = u8::try_from(slot).ok().and_then(|s| sessions.session(s)) else { continue };
        let (Some(a), Some(from)) = (BlackjackAction::decode(&blob), sessions.public(id)) else { continue };
        match a {
            BlackjackAction::Sit { min_bet, max_bet } => {
                if let Some(x) = bj.tables.iter_mut().find(|x| x.casino == casino && x.shared.seat(from).is_some()) {
                    // Asked again (its game did not hear the table): told again at once.
                    x.told.clear();
                    continue;
                }
                leave(bj, chars, rt, from, id);
                let Some(def) = rt.game.data.casinos.get(&FormId(casino)) else {
                    warn!("blackjack: {} asked a seat at {casino:#010X}, not a casino here", name(from));
                    continue;
                };
                let here = at(from);
                let i = match bj.tables.iter().position(|x| x.casino == casino && x.shared.seats.len() < MAX_SEATS && x.shared.seats.iter().any(|s| near(at(s.player), here))) {
                    Some(i) => i,
                    None => {
                        let (min_bet, max_bet) = limits(min_bet, max_bet, def.max_winnings);
                        let rules = Rules { min_bet, max_bet, payout: def.payout, stay_soft17: def.stay_soft17 };
                        bj.made += 1;
                        let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
                        let seed = clock ^ bj.made.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(casino);
                        info!("blackjack: a table at {} ({casino:#010X}): bets {min_bet} to {max_bet}, {} decks, blackjack pays {}", def.name, def.decks, def.payout);
                        bj.tables.push(Table { casino, shared: nvf_play::blackjack::server_table(rules, def.decks, def.shuffle_share, seed), told: Vec::new(), told_at: 0.0, rolled: HashMap::new() });
                        bj.tables.len() - 1
                    }
                };
                let x = &mut bj.tables[i];
                x.shared.sit(from);
                x.rolled.remove(&from);
                info!("blackjack: {} sits at {}'s table ({} seats)", name(from), def.name, x.shared.seats.len());
            }
            BlackjackAction::Leave => leave(bj, chars, rt, from, id),
            BlackjackAction::Bet { bet, .. } => {
                let Some(x) = bj.tables.iter_mut().find(|x| x.casino == casino && x.shared.seat(from).is_some()) else { continue };
                let max = rt.game.data.casinos.get(&FormId(casino)).map_or(0, |d| d.max_winnings);
                let won = chars.characters.casino_net(id, FormId(casino));
                if bans && fnv_game::casino::winnings_level(won, max) >= 4 {
                    info!("blackjack: {}'s bet of {bet} not taken: banned there ({won} won)", name(from));
                    continue;
                }
                // The chips the server counts on the character, whatever its game says.
                let chips = fnv_game::casino::chip(&rt.game, FormId(casino)).and_then(|c| crate::online::characters::held(&online_state, chars, &sim.world, id, c.0)).unwrap_or(0).max(0) as u32;
                if let Err(why) = x.shared.bet(from, bet, chips) {
                    info!("blackjack: {}'s bet of {bet} not taken ({why:?}; {chips} chips)", name(from));
                }
            }
            BlackjackAction::Act { action, .. } => {
                let Some(x) = bj.tables.iter_mut().find(|x| x.casino == casino && x.shared.seat(from).is_some()) else { continue };
                // 0: the chips the table has for the seat since its bet (the server's count).
                if let Err(why) = x.shared.act(from, action, 0) {
                    info!("blackjack: {}'s {} not taken ({why:?})", name(from), action.name());
                }
            }
        }
    }
    // The seats of players gone, or whose connection is lost: as a player who gets up
    // (in the middle of a round its hands are stayed on and its stake is lost), so the
    // others at the table are not held up (batch 22: a dropped player's seat kept the
    // round open for as long as its body stood, 180 s by default).
    let gone: Vec<PlayerId> = bj.tables.iter().flat_map(|x| x.shared.seats.iter().filter(|s| !s.leaving).map(|s| s.player)).filter(|p| at(*p).is_none()).collect();
    for p in gone {
        match sessions.by_public(p) {
            Some(id) => leave(bj, chars, rt, p, id),
            None => bj.tables.iter_mut().for_each(|x| x.shared.leave(p)),
        }
    }
    let l = &mut chars.ledger;
    bj.owed.retain(|id, since| now - *since < OWED_WAIT && l.rolls.iter().any(|r| r.0 == *id && r.1 == game::BLACKJACK && r.3 > 0));
    for x in &mut bj.tables {
        // A seat's round over: what `wagers` pays for it.
        for seat in &x.shared.seats {
            let Some((staked, pay)) = round_pay(seat, x.shared.round).filter(|_| x.rolled.get(&seat.player) != Some(&x.shared.round)) else { continue };
            x.rolled.insert(seat.player, x.shared.round);
            let Some(id) = sessions.by_public(seat.player) else { continue };
            chars.ledger.rolls.retain(|r| !(r.0 == id && r.1 == game::BLACKJACK));
            chars.ledger.rolls.push((id, game::BLACKJACK, staked, pay));
            if pay > 0 {
                bj.owed.insert(id, now);
            }
            info!("blackjack: {}'s round {} at {:#010X} is over: {staked} staked, {pay} back", name(seat.player), x.shared.round, x.casino);
        }
        // Every seat ready, and no win of the last round still on its way: dealt. What a
        // seat still has up from before is lost with it.
        let seats: Vec<SessionId> = x.shared.seats.iter().filter_map(|s| sessions.by_public(s.player)).collect();
        if x.shared.ready() && !seats.iter().any(|id| bj.owed.contains_key(id)) {
            let max = rt.game.data.casinos.get(&FormId(x.casino)).map(|d| d.max_winnings);
            for &id in &seats {
                chars.ledger.rolls.retain(|r| !(r.0 == id && r.1 == game::BLACKJACK));
                let lost = wagers::lost(chars, id, game::BLACKJACK, Payer::Casino, x.casino, max);
                if lost > 0 {
                    info!("blackjack: {} had {lost} still staked at {:#010X} from a round before: lost", sessions.name(id).unwrap_or("?"), x.casino);
                }
            }
            if x.shared.deal().is_ok() {
                info!("blackjack: round {} dealt to {} seats at {:#010X}", x.shared.round, x.shared.seats.len(), x.casino);
            }
        }
    }
    bj.tables.retain(|x| !x.shared.seats.is_empty());
    for x in &mut bj.tables {
        let blob = tables::blackjack_table(&BlackjackView::of(nvf_play::online::SERVER, &x.shared));
        if blob != x.told || now - x.told_at >= TELL_EVERY {
            t.send(x.casino, game::BLACKJACK, blob.clone());
            x.told = blob;
            x.told_at = now;
        }
    }
}

/// Player `from` gets up from every table: at once between rounds; in the middle of one
/// its hands are stayed on and what it staked is lost with its seat (module notes).
fn leave(bj: &mut BlackjackTables, chars: &mut crate::online::ServerCharacters, rt: &nvf_play::script::Runtime, from: PlayerId, id: SessionId) {
    for x in bj.tables.iter_mut().filter(|x| x.shared.seat(from).is_some()) {
        let playing = x.shared.phase == Phase::Playing && round_pay(x.shared.seat(from).expect("seated"), x.shared.round).is_none();
        x.shared.leave(from);
        x.rolled.remove(&from);
        if playing {
            let max = rt.game.data.casinos.get(&FormId(x.casino)).map(|d| d.max_winnings);
            let lost = wagers::lost(chars, id, game::BLACKJACK, Payer::Casino, x.casino, max);
            info!("blackjack: {} left the table at {:#010X} in the middle of a round: {lost} staked is lost", chars.characters.character_of(id).unwrap_or("?"), x.casino);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_game::blackjack::Action;

    #[test]
    fn a_new_tables_limits_are_held_to_the_casinos() {
        assert_eq!(limits(1, 200, 10_000), (1, 200));
        assert_eq!(limits(0, 0, 10_000), (1, 1), "at least a chip");
        assert_eq!(limits(5, 4_000_000_000, 10_000), (5, 10_000), "a forged highest bet");
        assert_eq!(limits(50, 20, 10), (50, 50), "never under the lowest");
    }

    #[test]
    fn a_seats_pay_is_known_when_its_round_is_over() {
        let mut t = nvf_play::blackjack::server_table(Rules { min_bet: 1, max_bet: 200, payout: 1.5, stay_soft17: true }, 6, 0.75, 3);
        t.sit(7);
        assert_eq!(round_pay(t.seat(7).unwrap(), t.round), None, "not dealt");
        t.bet(7, 20, 100).unwrap();
        t.deal().unwrap();
        // Stay on every hand until the round is over (a natural ends it at the deal).
        for _ in 0..8 {
            if t.phase != Phase::Playing {
                break;
            }
            assert_eq!(round_pay(t.seat(7).unwrap(), t.round), None, "still playing");
            t.act(7, Action::Stay, 0).unwrap();
        }
        assert_eq!(t.phase, Phase::Over);
        let seat = t.seat(7).unwrap();
        let (staked, pay) = round_pay(seat, t.round).expect("over");
        assert_eq!(staked, 20);
        assert_eq!(pay, seat.table.as_ref().unwrap().hands.iter().map(|h| i64::from(h.paid)).sum::<i64>());
        assert!([0, 20, 40, 50].contains(&pay), "lost, pushed, won or a blackjack: {pay}");
        assert_eq!(round_pay(seat, t.round + 1), None, "not the next round's");
    }
}
