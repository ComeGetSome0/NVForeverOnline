//! What this player stakes, wins, sells to and buys from another player, told to an online
//! server (docs/design/online-server.md §26.6). Every inventory there is the server's, so a
//! win it does not hear of is taken back at its next sync. Each game notes its moves here as
//! it makes them in its own inventory; nvforever (`online::wagers`) sends them, and the
//! server makes the same moves on its copy when its rules allow them. Off an online server
//! nothing is kept.

use fnv_sim::FormId;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Who pays a win.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Payer {
    /// A casino, in its chips (the place is the casino).
    Casino = 0,
    /// Nobody in particular, in caps (an opponent the game makes up).
    House = 1,
    /// An NPC, from its own money (the place is the NPC).
    Npc = 2,
    /// The other players named with the stakes.
    Players = 3,
}

/// One move: `change` of `item` to this player (+, a win, a stake back, a thing bought), from
/// it (-, a stake, a thing sold), or 0: the stake is lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wager {
    /// `crate::online::minigames::tables::game`, or [`TRADE`].
    pub game: u8,
    pub payer: Payer,
    pub place: u32,
    pub item: u32,
    pub change: i32,
    /// The players who may win a stake.
    pub with: Vec<u32>,
    /// The fall this makes in the inventory here (less than the stake when the game only
    /// moves the difference at its end).
    pub falls: i32,
}

/// A trade between two players, not a game.
pub const TRADE: u8 = 100;

static ON: AtomicBool = AtomicBool::new(false);
static OUT: Mutex<Vec<Wager>> = Mutex::new(Vec::new());

/// Whether this game is an online server's player's (set by nvforever each frame).
pub fn set_online(on: bool) {
    if ON.swap(on, Ordering::Relaxed) && !on {
        let _ = take();
    }
}

/// What was noted since last asked, in order.
pub fn take() -> Vec<Wager> {
    OUT.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
}

fn note(w: Wager) {
    if ON.load(Ordering::Relaxed) {
        if let Ok(mut v) = OUT.lock() {
            v.push(w);
        }
    }
}

fn simple(game: u8, payer: Payer, place: u32, item: FormId, change: i64, with: &[u32]) {
    let change = change.clamp(i64::from(-i32::MAX), i64::from(i32::MAX)) as i32;
    note(Wager { game, payer, place, item: item.0, change, with: with.to_vec(), falls: (-change).max(0) });
}

/// Chips at a casino's table.
pub fn casino(game: u8, casino: FormId, chip: FormId, change: i64) {
    simple(game, Payer::Casino, casino.0, chip, change, &[]);
}

/// Caps against an opponent the game makes up.
pub fn house(game: u8, change: i64) {
    simple(game, Payer::House, 0, crate::menu::model::CAPS, change, &[]);
}

/// Money staked against `npc`, or won of it.
pub fn npc(game: u8, npc: FormId, item: FormId, change: i64) {
    simple(game, Payer::Npc, npc.0, item, change, &[]);
}

/// A thing staked against, or handed to, the players `with` (or won or got of them).
pub fn players(game: u8, item: FormId, change: i64, with: &[u32]) {
    if change != 0 {
        simple(game, Payer::Players, 0, item, change, with);
    }
}

/// Caps that sat at a table all along and whose difference alone moves here as the player
/// leaves with `stack` of its `buy_in`.
pub fn settled(game: u8, buy_in: u32, stack: u32) {
    let caps = crate::menu::model::CAPS;
    let (bought, left) = (i64::from(buy_in), i64::from(stack));
    if bought == left {
        return;
    }
    note(Wager { game, payer: Payer::House, place: 0, item: caps.0, change: -(bought as i32), with: Vec::new(), falls: (bought - left).max(0) as i32 });
    house(game, left);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_are_kept_online_only_and_in_order() {
        house(6, -5);
        assert!(take().is_empty(), "not an online server's player");
        set_online(true);
        casino(1, FormId(7), FormId(8), -20);
        players(8, FormId(15), 40, &[3]);
        players(8, FormId(15), 0, &[3]);
        settled(6, 200, 150);
        settled(6, 200, 200);
        let got = take();
        assert_eq!(got.iter().map(|w| (w.change, w.falls)).collect::<Vec<_>>(), [(-20, 20), (40, 0), (-200, 50), (150, 0)]);
        assert_eq!((got[0].place, got[1].with.as_slice()), (7, &[3u32][..]));
        house(6, -5);
        set_online(false);
        assert!(take().is_empty(), "off again: nothing left");
    }
}
