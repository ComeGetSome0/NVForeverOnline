//! A player's items on an online server, kept by the server (private fork,
//! docs/design/online-server.md §25, server authority, stage 1). The server's copy, on the
//! player's stand-in actor, is the truth (`online::ownership`: the inventory is the
//! server's); the player's game says what it did with its items and the server checks it.
//!
//! - **The client** ([`Tracker`]) looks at its player's items four times a second. A fall
//!   in an item's count is held [`HOLD`] seconds, and what a move the server makes itself
//!   explains is left out ([`Tracker::excuse`]: a put in a container or a body, an item
//!   dropped, sold or used in a recipe, one the server took back); the rest goes to the
//!   server as an intent (`net::Progress::Intents`): used (an aid item, a book) or spent
//!   (ammunition, a thrown grenade or mine). Putting an item on or taking it off, and a
//!   worn item's condition falling, go too. A rise is never told (the server's own moves
//!   give the player its items) but one that follows the player's activation of a
//!   reference whose script gives that item (a plant's harvest, an activator): that is
//!   asked of the server (`net::Progress::Gain`), which checks the reference and gives it
//!   on the stand-in. Every [`CHECK_EVERY`] seconds, with nothing held back, it
//!   sends its inventory's checksum (`net::Progress::InvCheck`).
//! - **The server** (`online::characters`) takes each intent on the stand-in when the
//!   stand-in has the item ([`apply`]; a use by the game's rules, `Game::consume`), and
//!   answers one it cannot take with the server's counts of that item
//!   (`net::Progress::CharDelta`); a checksum that parts from its own twice in a row with
//!   the whole inventory (`net::Progress::CharSync`), which the client takes as it is.
//! - **Health** (stage 2): the stand-in's is the truth. The server takes the armour step
//!   of a hit on a stand-in itself and the player's game takes the damage as it is
//!   (`nvf_play::combat::RelayedHit::taken`). A fall in the client's health that such a
//!   hit does not explain (a fall, drowning, a trap) goes as a hurt
//!   (`net::Progress::Hurt`, at most [`HURT_MAX`]); a client whose health parts from
//!   the stand-in's twice in a row is told the server's (`CharDelta::health`). The server
//!   says when a player dies (`online::life`).

use fnv_sim::{FormId, Inventory};
use nvf_coop::net::{self, intent};
use std::collections::BTreeMap;

/// How long a fall in an item's count waits for a move that explains it (seconds).
pub const HOLD: f32 = 1.0;
/// How long a move's explanation waits for the fall it explains (seconds).
pub const EXCUSE_KEEP: f32 = 5.0;
/// How long a fall stays one a rise may be put down to (seconds).
pub const GAIN_FALLS: f32 = 3.0;
/// How often a client looks at its items (seconds).
pub const LOOK_EVERY: f32 = 0.25;
/// How often a client sends its inventory's checksum (seconds).
pub const CHECK_EVERY: f32 = 5.0;

/// What a client holds of one item.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub count: i32,
    pub equipped: bool,
    /// The condition of the one in use, if it has one.
    pub condition: Option<f32>,
}

/// An inventory as [`Held`] by form.
pub fn snapshot(inv: Option<&Inventory>) -> BTreeMap<u32, Held> {
    let mut out: BTreeMap<u32, Held> = BTreeMap::new();
    for (form, e, n) in inv.into_iter().flat_map(|i| i.groups()) {
        let h = out.entry(form.0).or_default();
        h.count += n;
        if e.equipped {
            h.equipped = true;
            h.condition = e.condition;
        }
    }
    out
}

/// An inventory's counts by form.
pub fn counts(inv: Option<&Inventory>) -> BTreeMap<u32, i32> {
    let mut out = BTreeMap::new();
    for (f, n) in inv.into_iter().flat_map(|i| i.iter()) {
        *out.entry(f.0).or_default() += n;
    }
    out
}

/// An inventory's checksum (`net::inventory_sum`).
pub fn sum(inv: Option<&Inventory>) -> u32 {
    net::inventory_sum(counts(inv))
}

/// The client's watch over its items (module notes).
#[derive(Default)]
pub struct Tracker {
    last: Option<BTreeMap<u32, Held>>,
    /// Falls waiting: form, count, since.
    pending: Vec<(u32, i32, f32)>,
    /// Explanations waiting: form, count, since.
    excused: Vec<(u32, i32, f32)>,
    /// Intents found, not yet sent.
    out: Vec<(u8, u32, i32)>,
    /// Gains from an activation found, not yet sent: reference, form, count.
    gains: Vec<(u32, u32, i32, f32)>,
    /// Falls seen lately (form, when): a rise one of them explains is a use's gain (an
    /// empty bottle), stage 3.
    recent_falls: Vec<(u32, f32)>,
    /// The last intents' number sent.
    pub serial: u32,
    looked_at: Option<f32>,
    checked_at: Option<f32>,
    /// Health (stage 2): as last seen, and the server's damage taken since (a hit whose
    /// armour step the server took), which is not the player's own hurt.
    health_last: Option<f64>,
    health_excused: f64,
    hurts: Vec<f32>,
}

/// The most health one [`net::Progress::Hurt`] takes [design: more than any fall or trap
/// does to a player; one that says more is taken as this much and logged].
pub const HURT_MAX: f32 = 500.0;

/// A hurt smaller than this is not told (a rounding in the actor values) [design].
const HURT_MIN: f64 = 0.5;

/// Take `amount` health off stand-in `r` (the server's truth, stage 2).
pub fn hurt_stand_in(g: &mut fnv_game::Game, r: FormId, amount: f32) {
    if amount > 0.0 && amount.is_finite() {
        *g.extra.entry(r).or_default().av_damage.entry(fnv_game::actor_values::HEALTH).or_default() += f64::from(amount);
    }
}

/// Stand-in `r` whole again (a respawn): no health or limb damage, not dead.
pub fn heal_whole(g: &mut fnv_game::Game, r: FormId) {
    let x = g.extra.entry(r).or_default();
    x.av_damage.remove(&fnv_game::actor_values::HEALTH);
    for c in fnv_game::actor_values::LIMB_CONDITIONS {
        x.av_damage.remove(&c);
    }
    (x.dead, x.unconscious) = (false, false);
}

/// Set `r`'s health to `value` (the server's word on a client), by its damage.
pub fn set_health(g: &mut fnv_game::Game, r: FormId, value: f64) {
    let (now, _) = g.health_now_and_full(r);
    let d = g.extra.entry(r).or_default().av_damage.entry(fnv_game::actor_values::HEALTH).or_default();
    *d = (*d + now - value).max(0.0);
}

impl Tracker {
    /// A move the server makes itself took `n` of `form` from the player (module notes).
    pub fn excuse(&mut self, form: u32, n: i32, now: f32) {
        if n > 0 {
            self.excused.push((form, n, now));
        }
    }

    /// The player's items are `inv` by the server's word (a sync): no fall in them is
    /// the player's.
    pub fn rebase(&mut self, inv: Option<&Inventory>) {
        self.last = Some(snapshot(inv));
        self.pending.clear();
        self.excused.clear();
    }

    /// The server's damage of `n` (a hit it took the armour step of) is coming: the fall
    /// in health it makes is not the player's own hurt.
    pub fn health_excuse(&mut self, n: f32) {
        if n > 0.0 && n.is_finite() {
            self.health_excused = (self.health_excused + f64::from(n)).min(10_000.0);
        }
    }

    /// The player's health is `value` by the server's word (or a god's test): no fall.
    pub fn health_rebase(&mut self, value: f64) {
        self.health_last = Some(value);
        self.health_excused = 0.0;
    }

    /// Compare the player's health with the last look (the client passes its damage,
    /// negated: a fall of the most health is no hurt): a fall the server's damage does not
    /// explain is a hurt to tell; a rise is not told (the server heals).
    pub fn observe_health(&mut self, value: f64) {
        if let Some(last) = self.health_last.replace(value) {
            let fall = last - value;
            if fall > 0.0 {
                let ex = fall.min(self.health_excused);
                self.health_excused -= ex;
                let rest = fall - ex;
                if rest >= HURT_MIN {
                    self.hurts.push(rest.min(f64::from(HURT_MAX)) as f32);
                }
            }
        }
    }

    /// The hurts to send.
    pub fn take_hurts(&mut self) -> Vec<net::Progress> {
        std::mem::take(&mut self.hurts).into_iter().map(|amount| net::Progress::Hurt { cause: net::hurt::WORLD, amount }).collect()
    }

    /// Whether it is time to look again.
    pub fn due(&mut self, now: f32) -> bool {
        if self.looked_at.is_some_and(|t| now - t < LOOK_EVERY) {
            return false;
        }
        self.looked_at = Some(now);
        true
    }

    /// Compare `inv` with the last look: falls wait, the rest are intents now; a rise that
    /// `gain_from` puts down to an activation or a use (given the falls seen lately: the
    /// reference, or the item used) is a gain asked of the server, any other rise is the
    /// server's own move and not told.
    pub fn observe(&mut self, inv: Option<&Inventory>, now: f32, gain_from: impl Fn(u32, &[(u32, f32)]) -> Option<u32>) {
        let new = snapshot(inv);
        let Some(old) = self.last.replace(new.clone()) else { return };
        let forms: std::collections::BTreeSet<u32> = old.keys().chain(new.keys()).copied().collect();
        self.recent_falls.retain(|(_, at)| now - at <= GAIN_FALLS);
        for &f in &forms {
            if new.get(&f).map_or(0, |h| h.count) < old.get(&f).map_or(0, |h| h.count) {
                self.recent_falls.push((f, now));
            }
        }
        for f in forms {
            let (a, b) = (old.get(&f).copied().unwrap_or_default(), new.get(&f).copied().unwrap_or_default());
            if b.count < a.count {
                self.pending.push((f, a.count - b.count, now));
            } else if let Some(r) = (b.count > a.count).then(|| gain_from(f, &self.recent_falls)).flatten() {
                self.gains.push((r, f, b.count - a.count, now));
            }
            match (a.equipped, b.equipped) {
                (false, true) => self.out.push((intent::EQUIP, f, 0)),
                (true, false) if b.count > 0 => self.out.push((intent::UNEQUIP, f, 0)),
                (true, true) => {
                    if let (Some(x), Some(y)) = (a.condition, b.condition) {
                        if y < x - 0.0005 {
                            self.out.push((intent::WEAR, f, (y.clamp(0.0, 1.0) * net::CONDITION_SCALE).round() as i32));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The intents ready to send (`is_use`: an item used, not spent), numbered; none
    /// with nothing to tell.
    pub fn take(&mut self, now: f32, is_use: impl Fn(u32) -> bool) -> Vec<net::Progress> {
        // Explanations first, whenever they came.
        for (f, d, _) in self.pending.iter_mut() {
            for (_, e, _) in self.excused.iter_mut().filter(|(g, e, _)| *g == *f && *e > 0) {
                let k = (*d).min(*e);
                *d -= k;
                *e -= k;
                if *d == 0 {
                    break;
                }
            }
        }
        self.pending.retain(|(_, d, _)| *d > 0);
        self.excused.retain(|(_, e, at)| *e > 0 && now - at < EXCUSE_KEEP);
        let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|(_, _, at)| now - at >= HOLD);
        self.pending = wait;
        for (f, d, _) in ready {
            self.out.push((if is_use(f) { intent::USE } else { intent::SPENT }, f, d));
        }
        let mut msgs = Vec::new();
        for chunk in std::mem::take(&mut self.out).chunks(net::INTENTS_MAX) {
            self.serial += 1;
            msgs.push(net::Progress::Intents { serial: self.serial, list: chunk.to_vec() });
        }
        // A gain waits for the use it may follow to be told first (the server checks it).
        let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.gains).into_iter().partition(|g| now - g.3 >= HOLD + 0.25);
        self.gains = wait;
        for (reference, form, count, _) in ready {
            self.serial += 1;
            msgs.push(net::Progress::Gain { serial: self.serial, reference, form, count });
        }
        msgs
    }

    /// The checksum to send now, if it is time and nothing is held back.
    pub fn check(&mut self, inv: Option<&Inventory>, now: f32) -> Option<net::Progress> {
        if self.checked_at.is_some_and(|t| now - t < CHECK_EVERY) || !self.pending.is_empty() || !self.out.is_empty() || !self.gains.is_empty() {
            return None;
        }
        self.checked_at = Some(now);
        Some(net::Progress::InvCheck { serial: self.serial, sum: sum(inv) })
    }
}

/// Set `inv`'s count of each item in `target` to the server's (module notes): a sync
/// (`whole`: items not in `target` go too) or some items. Returns (form, change).
pub fn take_counts(world: &mut fnv_sim::World<'_>, actor: FormId, target: &BTreeMap<u32, i32>, whole: bool) -> Vec<(u32, i32)> {
    let have = counts(world.peek(actor).and_then(|s| s.inventory.as_ref()));
    let forms: std::collections::BTreeSet<u32> = target.keys().copied().chain(have.keys().copied().filter(|_| whole)).collect();
    let mut changed = Vec::new();
    for f in forms {
        let want = target.get(&f).copied().unwrap_or(0).max(0);
        let d = want - have.get(&f).copied().unwrap_or(0);
        let done = if d > 0 {
            world.add_item(actor, FormId(f), d).map(|_| d).unwrap_or(0)
        } else if d < 0 {
            -world.remove_item(actor, FormId(f), -d).unwrap_or(0)
        } else {
            0
        };
        if done != 0 {
            changed.push((f, done));
        }
    }
    changed
}

/// An intent taken on the stand-in's inventory `inv` (module notes), but a use, which
/// the game's rules take (`Game::consume`): `Ok` taken, `Err` why not.
pub fn apply(inv: &mut Inventory, kind: u8, form: u32, value: i32) -> Result<(), String> {
    let f = FormId(form);
    match kind {
        intent::USE | intent::SPENT => {
            if value <= 0 {
                return Err(format!("{value} of {form:#010X}"));
            }
            let has = inv.count(f);
            if has < value {
                return Err(format!("{value} of {form:#010X} used or spent, {has} held"));
            }
            inv.remove(f, value);
            Ok(())
        }
        intent::EQUIP => {
            if inv.count(f) == 0 {
                return Err(format!("{form:#010X} put on, none held"));
            }
            inv.set_equipped(f);
            Ok(())
        }
        intent::UNEQUIP => {
            inv.clear_equipped(f);
            Ok(())
        }
        intent::WEAR => {
            let c = (value as f32 / net::CONDITION_SCALE).clamp(0.0, 1.0);
            match inv.condition_in_use(f) {
                // Only a fall is taken: a repair is the server's (not yet made).
                Some(was) if c < was => {
                    inv.map_equipped(f, |e| fnv_sim::inventory::Extra { condition: Some(c), ..e });
                    Ok(())
                }
                Some(_) => Ok(()),
                None if inv.count(f) == 0 => Err(format!("{form:#010X} worn down, none held")),
                None => Ok(()),
            }
        }
        _ => Err(format!("intent kind {kind}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_sim::inventory::Extra;

    const STIM: u32 = 0x15169;
    const AMMO: u32 = 0x4241;
    const GUN: u32 = 0xE3D;

    fn inv(stims: i32, ammo: i32, gun: Option<f32>) -> Inventory {
        let mut i = Inventory::new();
        i.add(FormId(STIM), stims);
        i.add(FormId(AMMO), ammo);
        if let Some(c) = gun {
            i.add_extra(FormId(GUN), 1, Extra { condition: Some(c), equipped: true, ..Default::default() });
        }
        i
    }

    fn list(msgs: &[net::Progress]) -> Vec<(u8, u32, i32)> {
        msgs.iter().flat_map(|m| match m {
            net::Progress::Intents { list, .. } => list.clone(),
            _ => Vec::new(),
        }).collect()
    }

    /// A fall waits; what a move explains is not told; the rest is a use or a spend.
    #[test]
    fn a_fall_is_told_unless_a_move_explains_it() {
        let mut t = Tracker::default();
        t.rebase(Some(&inv(5, 100, Some(1.0))));
        t.observe(Some(&inv(3, 88, Some(0.98))), 0.0, |_, _| None);
        // The worn gun's fall is told at once; the counts wait.
        assert_eq!(list(&t.take(0.1, |f| f == STIM)), vec![(intent::WEAR, GUN, 9_800)]);
        // One stimpak went in a container.
        t.excuse(STIM, 1, 0.5);
        assert!(list(&t.take(0.6, |f| f == STIM)).is_empty(), "held");
        assert!(t.check(Some(&inv(3, 88, Some(0.98))), 0.6).is_none(), "nothing checked while falls wait");
        let told = list(&t.take(1.1, |f| f == STIM));
        assert_eq!(told, vec![(intent::SPENT, AMMO, 12), (intent::USE, STIM, 1)]);
        assert_eq!(t.serial, 2);
        assert!(matches!(t.check(Some(&inv(3, 88, Some(0.98))), 1.2), Some(net::Progress::InvCheck { serial: 2, .. })));
    }

    /// A rise is never told (the server gives); a sync is no fall; equipping is told.
    #[test]
    fn a_rise_and_a_sync_are_not_the_players() {
        let mut t = Tracker::default();
        t.rebase(Some(&inv(1, 10, None)));
        t.observe(Some(&inv(9, 10, None)), 0.0, |_, _| None);
        assert!(list(&t.take(2.0, |_| true)).is_empty());
        t.observe(Some(&inv(9, 10, Some(1.0))), 2.0, |_, _| None);
        t.rebase(Some(&inv(1, 10, Some(1.0))));
        assert_eq!(list(&t.take(4.0, |_| true)), vec![(intent::EQUIP, GUN, 0)]);
        t.observe(Some(&inv(1, 10, Some(1.0))), 4.0, |_, _| None);
        assert!(list(&t.take(6.0, |_| true)).is_empty(), "the sync's fall from 9 to 1 is the server's");
    }

    /// A rise put down to an activation is a gain asked of the server, with its number.
    #[test]
    fn a_harvest_is_asked_of_the_server() {
        let mut t = Tracker::default();
        t.rebase(Some(&inv(1, 10, None)));
        t.observe(Some(&inv(3, 10, None)), 0.0, |f, _| (f == STIM).then_some(0x0010_2A3B));
        assert!(t.check(Some(&inv(3, 10, None)), 0.0).is_none(), "no checksum before the gain is sent");
        assert!(t.take(0.5, |_| true).is_empty(), "a gain waits for a use before it");
        let msgs = t.take(1.5, |_| true);
        assert!(matches!(msgs.as_slice(), [net::Progress::Gain { serial: 1, reference: 0x0010_2A3B, form: STIM, count: 2 }]));
        // A use's gain: the rise follows a fall of what was used.
        t.observe(Some(&inv(2, 11, None)), 2.0, |f, falls| (f == AMMO).then(|| falls.iter().find(|(g, _)| *g == STIM).map(|(g, _)| *g)).flatten());
        let msgs = t.take(3.5, |_| true);
        assert!(msgs.iter().any(|m| matches!(m, net::Progress::Gain { reference: STIM, form: AMMO, count: 1, .. })), "{msgs:?}");
    }

    /// A fall in health the server's own damage explains is not told; the rest is.
    #[test]
    fn a_hurt_is_told_unless_the_server_did_it() {
        let mut t = Tracker::default();
        t.observe_health(100.0);
        t.health_excuse(30.0);
        t.observe_health(70.0);
        assert!(t.take_hurts().is_empty(), "the server's hit");
        t.observe_health(55.0);
        assert!(matches!(t.take_hurts().as_slice(), [net::Progress::Hurt { amount, .. }] if *amount == 15.0), "a fall of its own world");
        t.observe_health(90.0);
        assert!(t.take_hurts().is_empty(), "a rise is not told");
        t.health_rebase(40.0);
        t.observe_health(40.0);
        assert!(t.take_hurts().is_empty(), "the server's word is no fall");
        t.observe_health(40.0 - f64::from(HURT_MAX) - 100.0);
        assert!(matches!(t.take_hurts().as_slice(), [net::Progress::Hurt { amount, .. }] if *amount == HURT_MAX));
    }

    /// The server takes an intent only for what the stand-in holds.
    #[test]
    fn the_server_takes_only_what_is_held() {
        let mut i = inv(2, 10, Some(0.5));
        assert!(apply(&mut i, intent::SPENT, AMMO, 4).is_ok());
        assert_eq!(i.count(FormId(AMMO)), 6);
        assert!(apply(&mut i, intent::SPENT, AMMO, 7).is_err(), "more than held");
        assert_eq!(i.count(FormId(AMMO)), 6, "nothing taken of a refused one");
        assert!(apply(&mut i, intent::EQUIP, 0xABCD, 0).is_err(), "not held");
        assert!(apply(&mut i, intent::WEAR, GUN, 2_000).is_ok());
        assert_eq!(i.condition_in_use(FormId(GUN)), Some(0.2));
        assert!(apply(&mut i, intent::WEAR, GUN, 9_000).is_ok(), "a rise is left");
        assert_eq!(i.condition_in_use(FormId(GUN)), Some(0.2));
        assert!(apply(&mut i, intent::UNEQUIP, GUN, 0).is_ok());
        assert!(!i.is_equipped(FormId(GUN)));
        assert!(apply(&mut i, intent::USE, STIM, 0).is_err());
    }
}
