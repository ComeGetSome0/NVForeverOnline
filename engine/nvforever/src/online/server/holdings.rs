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
//!   sends its inventory's checksum (`net::Progress::InvCheck`); not while its items move
//!   ([`QUIET`], §26.232): an item dropped is off its player at once and off the stand-in
//!   only once it lies still, and a checksum between the two parts for no fault. For the
//!   same reason a whole inventory that comes after the player's items changed again is
//!   not taken ([`Tracker::outdated`]); the next checksum asks anew.
//! - **A death** (§26.281): the server moves the player's things to its body, and what the
//!   client had still to tell of them is dropped ([`Tracker::things_gone`]), as is what the
//!   server had still to hear (`Kept::died`): told later, it was taken from the starting
//!   kit of the next life, on one side only.
//! - **What a checksum counts**: the items both sides' load order knows ([`sum`]). A row
//!   whose form is no item (kept under an earlier load order) stays on the character but
//!   cannot be given to the player's game, so it would part every checksum (§26.232).
//! - **Spent cases** (§26.232): the player's game rolls the case a shot leaves
//!   (`nvf_play::online::casings`) and asks the server for it as a gain from the
//!   ammunition ([`Tracker::cases`]), given for rounds the player spent and no others.
//! - **Boxes** (§26.261): an item whose own script takes it away for what is in it (a box of
//!   rounds, `fnv_game::online::unpack`) is told as spent by the script's word
//!   ([`Tracker::unpacked`]), not by a fall: it may come and go between two looks. The server
//!   gives the stand-in what the script gives.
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
//! - **A doctor's care** (§26.246): a rise in the client's health is never taken, so a care a
//!   doctor gave in the player's game goes as an intent of its own ([`Tracker::care`],
//!   `intent::CARE`), after the caps paid for it, and the server gives it to the stand-in.

use fnv_sim::{FormId, Inventory};
use nvf_net::net::{self, intent};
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
/// How long the player's items lie still before their checksum goes (seconds) [design:
/// the server has a move by then].
pub const QUIET: f32 = 2.0;
/// The longest a checksum waits for that (seconds) [design].
pub const QUIET_MOST: f32 = 60.0;
/// The most whole inventories in a row left untaken as outdated [design].
const OUTDATED_MOST: u8 = 2;

/// What a client holds of one item.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub count: i32,
    pub equipped: bool,
    /// The condition of the one in use, if it has one.
    pub condition: Option<f32>,
    /// The mod flags of the one in use (a weapon's, `intent::MODS`, §26.37).
    pub mods: u8,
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
            h.mods = e.mods;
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

/// An inventory's checksum (`net::inventory_sum`), of the forms that are items of this
/// load order (`known`) alone (module notes).
pub fn sum(inv: Option<&Inventory>, known: impl Fn(u32) -> bool) -> u32 {
    sum_of(&counts(inv), known)
}

/// [`sum`] of counts by form.
pub fn sum_of(counts: &BTreeMap<u32, i32>, known: impl Fn(u32) -> bool) -> u32 {
    net::inventory_sum(counts.iter().map(|(f, n)| (*f, *n)).filter(|(f, _)| known(*f)))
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
    /// Doctors' cares not yet sent, and since when: they wait for their caps to be told.
    cares: Vec<(fnv_game::online::services::Care, f32)>,
    /// The player's items that took themselves away (form, when), not yet told.
    unpacked: Vec<(u32, f32)>,
    /// Falls seen lately (form, when): a rise one of them explains is a use's gain (an
    /// empty bottle), stage 3.
    recent_falls: Vec<(u32, f32)>,
    /// The last intents' number sent.
    pub serial: u32,
    looked_at: Option<f32>,
    checked_at: Option<f32>,
    /// When the player's items last moved ([`QUIET`]), their counts as last checked or
    /// taken from the server, and the whole inventories left untaken since.
    moved_at: Option<f32>,
    /// Since when a checksum due waits for that ([`QUIET_MOST`]).
    held_since: Option<f32>,
    checked: Option<BTreeMap<u32, i32>>,
    outdated: u8,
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

/// Take `amount` health off stand-in `r` (the server's truth, stage 2). Not off a player
/// in godmode (`Game::online_gods`): its own game takes none of the hit, and the server's
/// health, sent to it, wore it down and killed it all the same (seen live, §26.88: an
/// NPC's shots took a godmode player from 200 to 30 and then its life).
pub fn hurt_stand_in(g: &mut fnv_game::Game, r: FormId, amount: f32) {
    if g.online_gods.contains(&r) {
        return;
    }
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
    /// The player used `form` from a quick slot (§26.141): told at once, ahead of the use
    /// itself (which waits [`HOLD`]), so the server counts that use's Action Points.
    pub fn quick(&mut self, form: u32) {
        self.out.push((intent::QUICK, form, 1));
    }

    /// The player's game made a repair (§26.199): told at once, what it was made with
    /// first; the part or kit used up and the caps paid are the server's to take, not a
    /// spend of the player's.
    pub fn repair(&mut self, t: nvf_play::online::repairs::Told, now: f32) {
        use nvf_play::online::repairs::With;
        let scaled = |c: f32| (c.clamp(0.0, 1.0) * net::CONDITION_SCALE).round() as i32;
        match t.with {
            With::Part { item, condition } => {
                self.excuse(item, 1, now);
                self.out.push((intent::REPAIR_PART, item, scaled(condition)));
            }
            With::Kit { item } => {
                self.excuse(item, 1, now);
                self.out.push((intent::REPAIR_KIT, item, 0));
            }
            With::Vendor { vendor, cost } => {
                self.excuse(fnv_game::repair::CAPS.0, cost.min(i32::MAX as u32) as i32, now);
                self.out.push((intent::REPAIR_VENDOR, vendor, 0));
            }
        }
        self.out.push((intent::REPAIR, t.item, scaled(t.from)));
    }

    /// A doctor's care given in the player's game (§26.246), to tell the server.
    pub fn care(&mut self, c: fnv_game::online::services::Care, now: f32) {
        self.cares.push((c, now));
    }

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
        self.checked = Some(counts(inv));
        self.outdated = 0;
        self.pending.clear();
        self.excused.clear();
        self.gains.clear();
        self.unpacked.clear();
    }

    /// The player's counts of `forms` alone are the server's word (some counts told). What
    /// the player did with its other items is still to be told: before (§26.232) a count
    /// of one item dropped every fall waiting, and rounds fired in the last second were
    /// never told.
    pub fn rebase_some(&mut self, inv: Option<&Inventory>, forms: impl IntoIterator<Item = u32>) {
        let new = snapshot(inv);
        for f in forms {
            if let Some(last) = self.last.as_mut() {
                match new.get(&f) {
                    Some(h) => last.insert(f, *h),
                    None => last.remove(&f),
                };
            }
            self.pending.retain(|p| p.0 != f);
            self.excused.retain(|e| e.0 != f);
            self.gains.retain(|g| g.1 != f);
            self.unpacked.retain(|u| u.0 != f);
        }
    }

    /// The player died and the server moved its things to its body, at `now`: it holds
    /// `inv`, of which `stays` says what a death leaves with it. What the player did with
    /// the others in its last moments is not told any more: the server's copies went to
    /// the body as they were, and a spend told later was taken from the starting kit there
    /// and not here (§26.281). The counts last checked stay, so a whole inventory sent
    /// before the death is outdated.
    pub fn things_gone(&mut self, inv: Option<&Inventory>, now: f32, stays: impl Fn(u32) -> bool) {
        let new = snapshot(inv);
        if let Some(last) = self.last.as_mut() {
            last.retain(|f, _| stays(*f));
            last.extend(new.into_iter().filter(|(f, _)| !stays(*f)));
        }
        self.pending.retain(|p| stays(p.0));
        self.excused.retain(|e| stays(e.0));
        self.out.retain(|o| stays(o.1));
        self.gains.retain(|g| stays(g.1));
        self.cares.clear();
        self.unpacked.retain(|u| stays(u.0));
        self.recent_falls.clear();
        self.moved_at = Some(now);
    }

    /// The player's items are on their way between the player's game and the server
    /// ([`QUIET`]).
    pub fn moving(&mut self, now: f32) {
        self.moved_at = Some(now);
    }

    /// Whether a whole inventory of the server's, come now, is older than what the player
    /// did since its last checksum (module notes): not to be taken.
    pub fn outdated(&mut self, inv: Option<&Inventory>) -> bool {
        let old = self.outdated < OUTDATED_MOST && self.checked.as_ref().is_some_and(|c| *c != counts(inv));
        self.outdated = if old { self.outdated + 1 } else { 0 };
        old
    }

    /// Whether the player's items were looked at before (else what was noted is from before
    /// this server).
    pub fn watching(&self) -> bool {
        self.last.is_some()
    }

    /// The player's shots left it cases (the ammunition, its case, how many): asked of the
    /// server, after the rounds are told.
    pub fn cases(&mut self, given: Vec<(u32, u32, i32)>, now: f32) {
        self.gains.extend(given.into_iter().map(|(ammo, case, n)| (ammo, case, n, now)));
    }

    /// One of `form` took itself away for what is in it (module notes): to be told as spent,
    /// after the move that brought it; the fall it may make is not told again.
    pub fn unpacked(&mut self, form: u32, now: f32) {
        if let Some(h) = self.last.as_mut().and_then(|l| l.get_mut(&form)) {
            h.count = (h.count - 1).max(0);
        }
        self.unpacked.push((form, now));
        self.moved_at = Some(now);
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
            if b.count != a.count {
                self.moved_at = Some(now);
            }
            if b.count < a.count {
                self.pending.push((f, a.count - b.count, now));
            } else if let Some(r) = (b.count > a.count).then(|| gain_from(f, &self.recent_falls)).flatten() {
                self.gains.push((r, f, b.count - a.count, now));
            }
            match (a.equipped, b.equipped) {
                (false, true) => {
                    self.out.push((intent::EQUIP, f, unit_told(b.condition)));
                    // A modded unit put on: its mods, for the server to pick that unit.
                    if b.mods != 0 {
                        self.out.push((intent::MODS, f, i32::from(b.mods)));
                    }
                }
                (true, false) if b.count > 0 => self.out.push((intent::UNEQUIP, f, 0)),
                (true, true) => {
                    // A mod put on the weapon in hand or taken off it (§26.37).
                    if a.mods != b.mods {
                        self.out.push((intent::MODS, f, i32::from(b.mods)));
                    }
                    // Another unit of the same item put on in the worn one's place
                    // (§26.201): the worn unit's condition changed and a spare one is at
                    // the condition it had. Neither a fall nor a repair: the unit is told.
                    let whole = |c: Option<f32>| c.unwrap_or(1.0);
                    let swapped = whole(a.condition) != whole(b.condition) && inv.is_some_and(|i| i.groups().any(|(g, e, n)| g.0 == f && n > 0 && !e.equipped && e.condition_or_whole() == whole(a.condition)));
                    if swapped {
                        self.out.push((intent::EQUIP, f, unit_told(b.condition)));
                    } else if let (Some(x), Some(y)) = (a.condition, b.condition) {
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
        let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unpacked).into_iter().partition(|(_, at)| now - at >= HOLD);
        self.unpacked = wait;
        let mut opened: BTreeMap<u32, i32> = BTreeMap::new();
        for (f, _) in ready {
            *opened.entry(f).or_default() += 1;
        }
        self.out.extend(opened.into_iter().map(|(f, n)| (intent::SPENT, f, n)));
        // A doctor's care, once the caps that paid it are told (as a gain waits for its use).
        let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cares).into_iter().partition(|(_, at)| now - at >= HOLD + 0.25);
        self.cares = wait;
        for (c, _) in ready {
            self.out.push((intent::CARE_BY, c.doctor.0, c.line.0 as i32));
            let (quest, stage) = c.stage.map_or((0, 0), |(q, s)| (q.0, s));
            self.out.push((intent::CARE, quest, stage));
        }
        let mut msgs = Vec::new();
        for chunk in std::mem::take(&mut self.out).chunks(net::INTENTS_MAX) {
            self.serial += 1;
            msgs.push(net::Progress::Intents { serial: self.serial, list: chunk.to_vec() });
        }
        // A gain waits for the use it may follow to be told first (the server checks it).
        let (ready, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.gains).into_iter().partition(|g| now - g.3 >= HOLD + 0.25);
        self.gains = wait;
        let mut asked: BTreeMap<(u32, u32), i32> = BTreeMap::new();
        for (reference, form, count, _) in ready {
            *asked.entry((reference, form)).or_default() += count;
        }
        for ((reference, form), count) in asked {
            self.serial += 1;
            msgs.push(net::Progress::Gain { serial: self.serial, reference, form, count });
        }
        msgs
    }

    /// The checksum to send now, if it is time and nothing is held back or on its way;
    /// `known` as for [`sum`].
    pub fn check(&mut self, inv: Option<&Inventory>, now: f32, known: impl Fn(u32) -> bool) -> Option<net::Progress> {
        if self.checked_at.is_some_and(|t| now - t < CHECK_EVERY) || !self.pending.is_empty() || !self.out.is_empty() || !self.gains.is_empty() || !self.cares.is_empty() || !self.unpacked.is_empty() {
            return None;
        }
        if self.moved_at.is_some_and(|t| now - t < QUIET) && now - *self.held_since.get_or_insert(now) < QUIET_MOST {
            return None;
        }
        self.held_since = None;
        self.checked_at = Some(now);
        self.checked = Some(counts(inv));
        Some(net::Progress::InvCheck { serial: self.serial, sum: sum(inv, known) })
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
            match value {
                // The unit is not told (a bot, an item without a condition): any.
                0 => {
                    inv.set_equipped(f);
                }
                v => wear_unit(inv, f, ((v - 1) as f32 / net::CONDITION_SCALE).clamp(0.0, 1.0)),
            }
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

/// An [`intent::EQUIP`]'s value for a unit at `condition` (`None`: whole, or an item
/// without one): the condition times [`net::CONDITION_SCALE`] and one, so that 0 stays
/// "not told".
pub fn unit_told(condition: Option<f32>) -> i32 {
    (condition.unwrap_or(1.0).clamp(0.0, 1.0) * net::CONDITION_SCALE).round() as i32 + 1
}

/// The stand-in wears the unit of `item` nearest `condition` (§26.201): a player's game
/// that holds two units of an item says which one it put on, so that a fall, a repair
/// kit and a sale are the right unit's. The worn unit stays when it is the nearest; a
/// unit that cannot be worn (a broken one) leaves what is worn as it is.
pub fn wear_unit(inv: &mut Inventory, item: FormId, condition: f32) {
    use fnv_sim::inventory::Pick;
    let Some(e) = nearest_unit(inv, item, condition, None) else { return };
    if e.equipped {
        return;
    }
    let pick = Pick::row(Some(e.condition_or_whole()), e.mods);
    let worn = inv.is_equipped(item);
    if !inv.can_equip_at(item, pick, worn) {
        return;
    }
    if worn {
        inv.clear_equipped(item);
    }
    inv.set_equipped_at(item, pick);
}

/// The unit of `item` in `inv` whose condition is nearest `condition` (a whole one counts
/// as 1.0), a worn one first among equals; `spare`: not a worn one, and not the last unit
/// like `but` (the unit being repaired).
pub fn nearest_unit(inv: &Inventory, item: FormId, condition: f32, spare: Option<Option<fnv_sim::inventory::Extra>>) -> Option<fnv_sim::inventory::Extra> {
    let units = inv.groups().filter(|(f, e, n)| {
        *f == item
            && match spare {
                None => *n > 0,
                Some(but) => !e.equipped && *n > i32::from(but == Some(*e)),
            }
    });
    units.map(|(_, e, _)| e).min_by(|a, b| {
        let d = |e: &fnv_sim::inventory::Extra| (e.condition_or_whole() - condition).abs();
        d(a).total_cmp(&d(b)).then(b.equipped.cmp(&a.equipped))
    })
}

/// A repair with a like item's parts on the stand-in's inventory (§26.199): the unit of
/// `target` nearest the condition `from` the player's game told is raised to what
/// `merged` makes of it and of the unit of `source` nearest `source_at` (target's
/// condition, source's), and that source unit is used up. The conditions before and
/// after, or why not (nothing changed).
pub fn repair_with_part(inv: &mut Inventory, target: FormId, from: f32, source: FormId, source_at: f32, merged: impl Fn(f32, f32) -> f32) -> Result<(f32, f32), String> {
    use fnv_sim::inventory::Pick;
    let t = nearest_unit(inv, target, from, None).ok_or_else(|| format!("{:#010X} repaired, none held", target.0))?;
    let was = t.condition_or_whole();
    if was >= 1.0 {
        return Err(format!("{:#010X} is whole here", target.0));
    }
    let s = nearest_unit(inv, source, source_at, Some((source == target).then_some(t))).ok_or_else(|| format!("{:#010X} repaired with {:#010X}, no spare one held", target.0, source.0))?;
    let to = merged(was, s.condition_or_whole()).clamp(was, 1.0);
    // The part first: it is no worn unit, so the unit repaired stays as it was found.
    let taken: i32 = inv.take_at(source, 1, Pick::row(s.condition, s.mods)).iter().map(|g| g.1).sum();
    if taken != 1 {
        return Err(format!("{:#010X}'s part {:#010X} is gone", target.0, source.0));
    }
    if !inv.set_condition_one(target, t, to) {
        inv.add(source, 1);
        return Err(format!("{:#010X}'s unit is gone", target.0));
    }
    Ok((was, to))
}

/// A unit of `target` nearest the condition `from` raised to `to(its condition)` on the
/// stand-in's inventory (a kit's or a vendor's repair, §26.199): the unit's condition
/// before and after, or why not. `to` answering `None` refuses it.
pub fn repair_unit(inv: &mut Inventory, target: FormId, from: f32, to: impl FnOnce(f32) -> Option<f32>) -> Result<(f32, f32), String> {
    let t = nearest_unit(inv, target, from, None).ok_or_else(|| format!("{:#010X} repaired, none held", target.0))?;
    let was = t.condition_or_whole();
    let to = to(was).filter(|to| *to > was).ok_or_else(|| format!("{:#010X} at {:.0}% cannot be repaired so", target.0, was * 100.0))?.min(1.0);
    if !inv.set_condition_one(target, t, to) {
        return Err(format!("{:#010X}'s unit is gone", target.0));
    }
    Ok((was, to))
}

/// A weapon's mods as a player's game told them (`intent::MODS`, §26.37), on the
/// stand-in's inventory `inv`: `slots` the weapon's item mod of each slot (WMI1-WMI3),
/// `flags` the mods told on the unit in use. A unit already modded so is put in hand; else
/// each mod put on is paid with its item, spent lately as its intents told (`paid`, which
/// takes it) or else held (taken off here), and each taken off comes back. The item mods
/// moved here (form, change), or why it is refused (nothing changed).
pub fn apply_mods(inv: &mut Inventory, weapon: FormId, slots: [Option<FormId>; 3], flags: i32, mut paid: impl FnMut(u32) -> bool) -> Result<Vec<(u32, i32)>, String> {
    use fnv_sim::inventory::Pick;
    let flags = u8::try_from(flags).ok().filter(|f| *f <= 7).ok_or_else(|| format!("mod flags {flags}"))?;
    if inv.count(weapon) == 0 {
        return Err(format!("{:#010X}'s mods told, none held", weapon.0));
    }
    let unit = inv.groups().filter(|(f, _, _)| *f == weapon).map(|(_, e, _)| e).max_by_key(|e| e.equipped).expect("held");
    if unit.mods == flags {
        return Ok(Vec::new());
    }
    // Another unit modded so: that one is in hand now.
    let pick = Pick { condition: None, mods: Some(flags) };
    if inv.groups().any(|(f, e, _)| f == weapon && !e.equipped && e.mods == flags) && inv.can_equip_at(weapon, pick, true) {
        inv.clear_equipped(weapon);
        inv.set_equipped_at(weapon, pick);
        return Ok(Vec::new());
    }
    let (on, off) = (flags & !unit.mods, unit.mods & !flags);
    let item = |k: usize| slots[k].ok_or_else(|| format!("{:#010X} has no mod in slot {}", weapon.0, k + 1));
    let mut moved = Vec::new();
    for k in (0..3).filter(|k| on & (1 << k) != 0) {
        let m = item(k)?;
        // One spent lately (put on while the weapon was not in hand, its spend told first)
        // pays before one held, which would be taken twice (§26.41).
        if paid(m.0) {
            continue;
        }
        if inv.count(m) > 0 {
            moved.push((m.0, -1));
        } else {
            return Err(format!("mod {:#010X} put on {:#010X}: none held or spent", m.0, weapon.0));
        }
    }
    for k in (0..3).filter(|k| off & (1 << k) != 0) {
        moved.push((item(k)?.0, 1));
    }
    if !inv.set_mods_one(weapon, unit, flags) {
        return Err(format!("{:#010X}'s unit is gone", weapon.0));
    }
    for &(m, d) in &moved {
        if d > 0 {
            inv.add(FormId(m), d);
        } else {
            inv.remove(FormId(m), -d);
        }
    }
    Ok(moved)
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
        assert!(t.check(Some(&inv(3, 88, Some(0.98))), 0.6, |_| true).is_none(), "nothing checked while falls wait");
        let told = list(&t.take(1.1, |f| f == STIM));
        assert_eq!(told, vec![(intent::SPENT, AMMO, 12), (intent::USE, STIM, 1)]);
        assert_eq!(t.serial, 2);
        assert!(t.check(Some(&inv(3, 88, Some(0.98))), 1.2, |_| true).is_none(), "nor while the items moved lately");
        assert!(matches!(t.check(Some(&inv(3, 88, Some(0.98))), 2.1, |_| true), Some(net::Progress::InvCheck { serial: 2, .. })));
    }

    /// A mod put on the gun in hand is told at once and paid on the stand-in with its item
    /// (or one spent lately); one taken off comes back; a modded unit is picked (§26.37).
    #[test]
    fn a_weapons_mods_are_told_and_paid() {
        const SCOPE: u32 = 0x5001;
        let gun = |mods: u8| {
            let mut i = inv(0, 0, None);
            i.add_extra(FormId(GUN), 1, Extra { equipped: true, mods, ..Default::default() });
            i
        };
        let mut t = Tracker::default();
        t.rebase(Some(&gun(0)));
        t.observe(Some(&gun(2)), 0.0, |_, _| None);
        assert_eq!(list(&t.take(0.1, |_| false)), vec![(intent::MODS, GUN, 2)]);
        let slots = [None, Some(FormId(SCOPE)), None];
        let mut stand_in = gun(0);
        stand_in.add(FormId(SCOPE), 1);
        assert_eq!(apply_mods(&mut stand_in, FormId(GUN), slots, 2, |_| false), Ok(vec![(SCOPE, -1)]));
        assert_eq!((stand_in.equipped_mods(FormId(GUN)), stand_in.count(FormId(SCOPE))), (2, 0));
        // Again with no scope held or spent: refused, nothing changed.
        let mut bare = gun(0);
        assert!(apply_mods(&mut bare, FormId(GUN), slots, 2, |_| false).is_err());
        assert_eq!(bare.equipped_mods(FormId(GUN)), 0);
        // Spent lately (modded out of hand): paid so.
        assert_eq!(apply_mods(&mut bare, FormId(GUN), slots, 2, |f| f == SCOPE), Ok(Vec::new()));
        assert_eq!(bare.equipped_mods(FormId(GUN)), 2);
        // Spent lately and more held (§26.41): the spent one pays, the held stays.
        let mut both = gun(0);
        both.add(FormId(SCOPE), 3);
        assert_eq!(apply_mods(&mut both, FormId(GUN), slots, 2, |f| f == SCOPE), Ok(Vec::new()));
        assert_eq!((both.equipped_mods(FormId(GUN)), both.count(FormId(SCOPE))), (2, 3));
        // Taken off: the scope comes back.
        assert_eq!(apply_mods(&mut stand_in, FormId(GUN), slots, 0, |_| false), Ok(vec![(SCOPE, 1)]));
        assert_eq!(stand_in.count(FormId(SCOPE)), 1);
        // A slot the weapon has no mod for, or flags out of range.
        assert!(apply_mods(&mut gun(0), FormId(GUN), slots, 1, |_| true).is_err());
        assert!(apply_mods(&mut gun(0), FormId(GUN), slots, 9, |_| true).is_err());
        // A modded unit carried and another in hand: the modded one is picked, free.
        let mut two = gun(0);
        two.add_extra(FormId(GUN), 1, Extra { mods: 2, ..Default::default() });
        assert_eq!(apply_mods(&mut two, FormId(GUN), slots, 2, |_| false), Ok(Vec::new()));
        assert_eq!(two.equipped_mods(FormId(GUN)), 2);
    }

    /// A doctor's care is told after the caps that paid it, who gave it first (§26.246).
    #[test]
    fn a_doctors_care_follows_its_caps() {
        use fnv_game::online::services::Care;
        const CAPS: u32 = 0xF;
        let with = |n: i32| {
            let mut i = inv(0, 0, None);
            i.add(FormId(CAPS), n);
            i
        };
        let mut t = Tracker::default();
        t.rebase(Some(&with(500)));
        t.care(Care { doctor: FormId(0x101), line: FormId(0xFF00_0202), stage: Some((FormId(0x303), 30)) }, 0.0);
        t.observe(Some(&with(400)), 0.0, |_, _| None);
        assert!(t.take(0.5, |_| false).is_empty());
        assert!(t.check(Some(&with(400)), 0.5, |_| true).is_none(), "nothing checked while a care waits");
        assert_eq!(list(&t.take(1.1, |_| false)), vec![(intent::SPENT, CAPS, 100)]);
        assert_eq!(list(&t.take(1.3, |_| false)), vec![(intent::CARE_BY, 0x101, 0xFF00_0202_u32 as i32), (intent::CARE, 0x303, 30)]);
        // One the line gave itself.
        t.care(Care { doctor: FormId(0x101), line: FormId(0x202), stage: None }, 2.0);
        assert_eq!(list(&t.take(3.3, |_| false)), vec![(intent::CARE_BY, 0x101, 0x202), (intent::CARE, 0, 0)]);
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
        // With the unit put on (§26.201): a whole one.
        assert_eq!(list(&t.take(4.0, |_| true)), vec![(intent::EQUIP, GUN, unit_told(Some(1.0)))]);
        t.observe(Some(&inv(1, 10, Some(1.0))), 4.0, |_, _| None);
        assert!(list(&t.take(6.0, |_| true)).is_empty(), "the sync's fall from 9 to 1 is the server's");
    }

    /// A rise put down to an activation is a gain asked of the server, with its number.
    #[test]
    fn a_harvest_is_asked_of_the_server() {
        let mut t = Tracker::default();
        t.rebase(Some(&inv(1, 10, None)));
        t.observe(Some(&inv(3, 10, None)), 0.0, |f, _| (f == STIM).then_some(0x0010_2A3B));
        assert!(t.check(Some(&inv(3, 10, None)), 0.0, |_| true).is_none(), "no checksum before the gain is sent");
        assert!(t.take(0.5, |_| true).is_empty(), "a gain waits for a use before it");
        let msgs = t.take(1.5, |_| true);
        assert!(matches!(msgs.as_slice(), [net::Progress::Gain { serial: 1, reference: 0x0010_2A3B, form: STIM, count: 2 }]));
        // A use's gain: the rise follows a fall of what was used.
        t.observe(Some(&inv(2, 11, None)), 2.0, |f, falls| (f == AMMO).then(|| falls.iter().find(|(g, _)| *g == STIM).map(|(g, _)| *g)).flatten());
        let msgs = t.take(3.5, |_| true);
        assert!(msgs.iter().any(|m| matches!(m, net::Progress::Gain { reference: STIM, form: AMMO, count: 1, .. })), "{msgs:?}");
    }

    /// The server's count of one item leaves what the player did with the others to be told
    /// (§26.232): the rounds fired just before a reward or a refusal came.
    #[test]
    fn a_count_told_keeps_the_other_falls() {
        let mut t = Tracker::default();
        t.rebase(Some(&inv(5, 100, None)));
        t.observe(Some(&inv(4, 88, None)), 0.0, |_, _| None);
        t.rebase_some(Some(&inv(9, 88, None)), [STIM]);
        t.observe(Some(&inv(9, 88, None)), 0.25, |_, _| None);
        assert_eq!(list(&t.take(1.1, |f| f == STIM)), vec![(intent::SPENT, AMMO, 12)]);
    }

    /// A death takes what the player did in its last second with the things now in its body:
    /// not told, and not taken from the starting kit; what stays with it is (§26.281).
    #[test]
    fn a_death_leaves_nothing_to_tell_of_the_things_lost() {
        const QUEST: u32 = 0x7777;
        const CASE: u32 = 0x0014_0AA7;
        let with = |ammo: i32, cases: i32, quest: i32| {
            let mut i = inv(0, ammo, None);
            i.add(FormId(CASE), cases);
            i.add(FormId(QUEST), quest);
            i
        };
        let stays = |f: u32| f == QUEST;
        let mut t = Tracker::default();
        t.rebase(Some(&with(12, 0, 2)));
        // The last rounds fired (none left), a case of them, and a quest item used.
        t.observe(Some(&with(0, 1, 1)), 0.0, |_, _| None);
        t.cases(vec![(AMMO, CASE, 1)], 0.0);
        t.things_gone(Some(&with(0, 0, 1)), 0.2, stays);
        assert!(t.outdated(Some(&with(0, 0, 1))), "a list from before the death is old");
        // The kit, with rounds of the same kind: the server's gift, whatever was used.
        t.rebase_some(Some(&with(50, 0, 1)), [AMMO]);
        t.moving(1.2);
        t.observe(Some(&with(50, 0, 1)), 1.25, |_, _| Some(0x0010_2A3B));
        let msgs = t.take(3.0, |_| false);
        assert_eq!(list(&msgs), vec![(intent::SPENT, QUEST, 1)]);
        assert!(!msgs.iter().any(|m| matches!(m, net::Progress::Gain { .. })), "{msgs:?}");
        // The next life's rounds are told as ever.
        t.observe(Some(&with(47, 0, 1)), 4.0, |_, _| None);
        assert_eq!(list(&t.take(5.1, |_| false)), vec![(intent::SPENT, AMMO, 3)]);
    }

    /// The cases the player's shots left are asked for once the rounds are told (§26.232),
    /// those ready at once in one message; the case itself is no other gain.
    #[test]
    fn spent_cases_are_asked_after_their_rounds() {
        const CASE: u32 = 0x0014_0AA7;
        let with = |ammo: i32, cases: i32| {
            let mut i = inv(0, ammo, None);
            i.add(FormId(CASE), cases);
            i
        };
        let mut t = Tracker::default();
        t.rebase(Some(&with(30, 1)));
        t.observe(Some(&with(27, 2)), 0.0, |_, _| None);
        t.cases(vec![(AMMO, CASE, 1)], 0.0);
        t.observe(Some(&with(25, 4)), 0.2, |_, _| None);
        t.cases(vec![(AMMO, CASE, 2)], 0.2);
        assert_eq!(list(&t.take(1.2, |_| false)), vec![(intent::SPENT, AMMO, 3), (intent::SPENT, AMMO, 2)]);
        let msgs = t.take(1.5, |_| false);
        assert!(matches!(msgs.as_slice(), [net::Progress::Gain { reference: AMMO, form: CASE, count: 3, .. }]), "{msgs:?}");
    }

    /// A box that opened is told as spent once (§26.261), whether a look saw it in the
    /// player's items or it came and went between two; nothing is checked meanwhile.
    #[test]
    fn an_opened_box_is_told_once() {
        const BOX: u32 = 0x0016_6653;
        let with = |ammo: i32, boxes: i32| {
            let mut i = inv(0, ammo, None);
            i.add(FormId(BOX), boxes);
            i
        };
        let mut t = Tracker::default();
        t.rebase(Some(&with(0, 1)));
        t.unpacked(BOX, 0.0);
        t.observe(Some(&with(100, 0)), 0.0, |_, _| None);
        // Two more, never seen by a look.
        t.unpacked(BOX, 0.1);
        t.unpacked(BOX, 0.1);
        t.observe(Some(&with(300, 0)), 0.25, |_, _| None);
        assert!(list(&t.take(0.5, |_| false)).is_empty(), "held for the move that brought it");
        assert!(t.check(Some(&with(300, 0)), 0.5, |_| true).is_none());
        assert_eq!(list(&t.take(1.2, |_| false)), vec![(intent::SPENT, BOX, 3)]);
        assert!(list(&t.take(3.0, |_| false)).is_empty());
    }

    /// A row that is no item parts no checksum; a whole inventory older than the player's
    /// last move is not taken, but not for ever (§26.232).
    #[test]
    fn a_stray_row_and_an_outdated_sync_part_nothing() {
        const STRAY: u32 = 0x1800_0AE2;
        let mut kept = inv(1, 10, None);
        kept.add(FormId(STRAY), 1);
        let known = |f: u32| f != STRAY;
        assert_eq!(sum(Some(&kept), known), sum(Some(&inv(1, 10, None)), known));
        assert_ne!(sum(Some(&kept), known), sum(Some(&inv(2, 10, None)), known));
        let mut t = Tracker::default();
        assert!(!t.outdated(Some(&inv(1, 10, None))), "the first is taken");
        t.rebase(Some(&inv(1, 10, None)));
        assert!(!t.outdated(Some(&inv(1, 10, None))));
        assert!(t.outdated(Some(&inv(0, 10, None))), "one dropped since");
        assert!(t.outdated(Some(&inv(0, 10, None))));
        assert!(!t.outdated(Some(&inv(0, 10, None))), "the third in a row is taken");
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
    fn a_repair_takes_a_spare_part_and_raises_the_unit_told() {
        const GUN: FormId = FormId(0x4242);
        let at = |c: f32| Extra { condition: Some(c), ..Default::default() };
        let mut i = Inventory::new();
        i.add_extra(GUN, 1, Extra { equipped: true, ..at(0.4) });
        i.add_extra(GUN, 1, at(0.2));
        // The worn unit at 40% with the spare at 20%.
        let (was, to) = repair_with_part(&mut i, GUN, 0.4, GUN, 0.2, |t, _| t + 0.1).unwrap();
        assert!((was - 0.4).abs() < 1e-6 && (to - 0.5).abs() < 1e-6);
        assert_eq!(i.count(GUN), 1);
        assert_eq!(i.condition_in_use(GUN), Some(0.5), "the worn unit stays worn");
        // No spare left: nothing changes.
        assert!(repair_with_part(&mut i, GUN, 0.5, GUN, 0.5, |t, _| t + 0.1).is_err());
        assert_eq!(i.count(GUN), 1);
        // A vendor's or a kit's: only upwards.
        assert!(repair_unit(&mut i, GUN, 0.5, |c| Some(c - 0.1)).is_err());
        assert_eq!(repair_unit(&mut i, GUN, 0.5, |_| Some(0.9)).map(|r| r.1), Ok(0.9));
    }

    /// The stand-in wears the unit the player's game put on, not any unit of the item.
    #[test]
    fn the_unit_put_on_is_the_one_told() {
        const GUN: FormId = FormId(0x4242);
        let at = |c: f32| Extra { condition: Some(c), ..Default::default() };
        let mut i = Inventory::new();
        i.add(GUN, 2);
        i.add_extra(GUN, 1, at(0.8));
        // Not told: a whole one, as before.
        assert!(apply(&mut i, intent::EQUIP, GUN.0, 0).is_ok());
        assert_eq!(i.condition_in_use(GUN), Some(1.0));
        assert!(apply(&mut i, intent::UNEQUIP, GUN.0, 0).is_ok());
        // Told: the worn one at 80%.
        assert!(apply(&mut i, intent::EQUIP, GUN.0, unit_told(Some(0.8))).is_ok());
        assert_eq!(i.condition_in_use(GUN), Some(0.8));
        // A whole one in its place (a rise): no unit changes its condition.
        assert!(apply(&mut i, intent::EQUIP, GUN.0, unit_told(None)).is_ok());
        assert_eq!(i.condition_in_use(GUN), Some(1.0));
        assert_eq!(i.count_at(GUN, fnv_sim::inventory::Pick::at(Some(0.8))), 1);
        // The worn one in its place again: the whole ones stay whole.
        assert!(apply(&mut i, intent::EQUIP, GUN.0, unit_told(Some(0.8))).is_ok());
        assert_eq!(i.condition_in_use(GUN), Some(0.8));
        assert_eq!(i.count_at(GUN, fnv_sim::inventory::Pick::at(Some(1.0))), 2);
        // Its own wear after that is a fall of that unit.
        assert!(apply(&mut i, intent::WEAR, GUN.0, 7_900).is_ok());
        assert_eq!(i.condition_in_use(GUN), Some(0.79));
        assert_eq!((i.count(GUN), i.count_at(GUN, fnv_sim::inventory::Pick::at(Some(1.0)))), (3, 2));
    }

    /// A player's game that swaps the worn unit for another of the same item tells the
    /// unit, not a fall; its wear and a repair's rise are not a swap.
    #[test]
    fn a_swap_of_the_worn_unit_tells_the_unit() {
        const G: FormId = FormId(GUN);
        let at = |c: f32, equipped: bool| Extra { condition: Some(c), equipped, ..Default::default() };
        let held = |worn: f32, spare: f32| {
            let mut i = Inventory::new();
            i.add_extra(G, 1, at(worn, true));
            i.add_extra(G, 1, at(spare, false));
            i
        };
        let mut t = Tracker::default();
        t.observe(Some(&held(1.0, 0.4)), 0.0, |_, _| None);
        // The worse one put on: not a fall to 40%.
        t.observe(Some(&held(0.4, 1.0)), 1.0, |_, _| None);
        assert_eq!(list(&t.take(1.0, |_| false)), vec![(intent::EQUIP, GUN, unit_told(Some(0.4)))]);
        // Its wear: a fall.
        t.observe(Some(&held(0.39, 1.0)), 2.0, |_, _| None);
        assert_eq!(list(&t.take(2.0, |_| false)), vec![(intent::WEAR, GUN, 3_900)]);
        // A rise with no spare at the old condition (a kit's repair): nothing here.
        t.observe(Some(&held(0.5, 1.0)), 3.0, |_, _| None);
        assert!(list(&t.take(3.0, |_| false)).is_empty());
    }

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
