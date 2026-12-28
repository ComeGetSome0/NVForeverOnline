//! Containers the scripts put into the world and keep stocked (`nvf.world.stock`,
//! docs/design/online-server.md §26.295): the quest editor's, each filled by a loot preset of
//! the loot file (§26.33) and filled anew some time after it was opened.
//!
//! - **Which**: references made at run time under a package's tag whose base is a container.
//!   The world respawn's container clock (§26.28) knows placed references alone, so these
//!   have a clock of their own, in real minutes.
//! - **The clock** starts once what is in it is not what the last fill put there (something
//!   was taken out, or laid in), or the roll gave nothing. When it is over, the container is
//!   emptied and given a new roll, whoever is beside it, as the server's other containers.
//! - **Kept**: the container and what is in it are the database's (`placed`), and so is the
//!   clock, by real time, in the host's own store ([`STORE`]): a restart neither fills one
//!   anew nor loses its turn.
//! - A preset the loot file has not is told of once, and tried again: it may come with the
//!   file's next reading.

use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_store::ItemRow;
use std::collections::BTreeMap;

/// The host's store of the clocks: the reference to the real time (Unix seconds) its clock
/// began at, 0 for one that is as it was filled.
const STORE: &str = "_stocks";
/// How often they are looked at, seconds [design].
const EVERY: f32 = 2.0;
/// The most filled in one look: a roll runs on the game [design].
const AT_ONCE: usize = 20;

struct Stock {
    package: String,
    preset: String,
    /// Real minutes; 0: it is filled once.
    minutes: u32,
    /// What was in it after the last fill; `None`: it is due now, whatever is in it.
    full: Option<Vec<ItemRow>>,
    /// Its clock runs since then (Unix seconds).
    since: Option<f64>,
    /// Its preset's lack was told of.
    told: bool,
}

impl Stock {
    /// What a look at it finds: `now` in it. Whether to fill it, and whether its clock has
    /// just begun.
    fn look(&mut self, now: &[ItemRow], real: f64) -> (bool, bool) {
        let Some(full) = &self.full else { return (true, false) };
        let began = self.since.is_none() && (now.is_empty() || now != full);
        if began {
            self.since = Some(real);
        }
        (self.minutes > 0 && self.since.is_some_and(|s| real - s >= f64::from(self.minutes) * 60.0), began)
    }
}

#[derive(Default)]
pub(super) struct Stocks {
    of: BTreeMap<FormId, Stock>,
    looked: f32,
}

fn key(r: FormId) -> String {
    format!("{:08X}", r.0)
}

/// What is in `r`, as rows; none: nothing was ever put in or taken out of it.
fn inside(sim: &nvf_play::sim::SimState, r: FormId) -> Vec<ItemRow> {
    sim.world.peek(r).and_then(|s| s.inventory.as_ref()).map(super::stash::rows_of).unwrap_or_default()
}

/// Keep the containers among `refs` stocked from `preset` every `minutes` from now on;
/// `fresh`: they are filled now. How many there are.
#[allow(clippy::too_many_arguments)]
pub(super) fn set(stocks: &mut Stocks, host: &nvf_lua::Host, sim: &nvf_play::sim::SimState, package: &str, refs: &[u32], preset: &str, minutes: u32, fresh: bool, real: f64) -> usize {
    let mut n = 0;
    let mut kept: Option<BTreeMap<String, String>> = None;
    for r in refs.iter().map(|r| FormId(*r)) {
        if sim.world.peek(r).is_none_or(|s| s.deleted() || sim.forms.sig(s.base).as_ref() != Some(b"CONT")) {
            continue;
        }
        n += 1;
        if let Some(s) = stocks.of.get_mut(&r) {
            (s.package, s.preset, s.minutes, s.told) = (package.into(), preset.into(), minutes, false);
            if fresh {
                s.full = None;
            }
            continue;
        }
        // After a restart: as the store has it; one it does not know counts from now.
        let kept = kept.get_or_insert_with(|| host.store_values(STORE).into_iter().collect());
        let since = match kept.get(&key(r)).and_then(|v| v.parse::<f64>().ok()) {
            Some(at) => Some(at).filter(|at| *at > 0.0),
            None => Some(real),
        };
        let full = (!fresh).then(|| inside(sim, r));
        stocks.of.insert(r, Stock { package: package.into(), preset: preset.into(), minutes, full, since, told: false });
    }
    n
}

impl Stocks {
    /// Every few seconds: the clocks of those opened begin, those whose time is over are
    /// filled anew (module notes).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step(&mut self, host: &mut nvf_lua::Host, online_state: &mut crate::online::OnlineState, chars: &mut crate::online::ServerCharacters, persist: &mut crate::online::PersistenceQueue, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, real: f64, now: f32) {
        // Not before the contents the database keeps are in them.
        if self.of.is_empty() || now - self.looked < EVERY || !online_state.stash.kept_put() {
            return;
        }
        self.looked = now;
        self.of.retain(|r, _| {
            let there = sim.world.peek(*r).is_some_and(|s| !s.deleted());
            if !there {
                host.store_drop(STORE, &key(*r));
            }
            there
        });
        let mut due = Vec::new();
        for (r, s) in &mut self.of {
            let (fill, began) = s.look(&inside(sim, *r), real);
            if began {
                host.store_put(STORE, &key(*r), &format!("{real:.0}"));
            }
            if !fill || due.len() >= AT_ONCE {
                continue;
            }
            match super::loot::preset(&s.preset) {
                Some(p) => due.push((*r, p, s.package.clone())),
                None if !s.told => {
                    s.told = true;
                    warn!("lua[{}]: container {r}: no loot preset {:?} (server.toml's loot file): not filled", s.package, s.preset);
                }
                None => {}
            }
        }
        let mut rng = super::loot::Rng::new();
        for (r, p, package) in due {
            super::world_loot::fill(online_state, chars, persist, sim, rt, &[(r, p)], &mut rng, &format!("lua[{package}]"));
            host.store_put(STORE, &key(r), "0");
            let full = inside(sim, r);
            if let Some(s) = self.of.get_mut(&r) {
                (s.full, s.since) = (Some(full), None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §26.295: filled at once when new; its time runs from the first thing taken, not from
    /// the fill; one whose roll gave nothing has its next turn too; 0 minutes: once.
    #[test]
    fn a_container_is_filled_anew_some_time_after_it_was_opened() {
        let row = |n: i32| ItemRow { form: 0xF, count: n, ..Default::default() };
        let mut s = Stock { package: "quests".into(), preset: "food".into(), minutes: 10, full: None, since: None, told: false };
        assert_eq!(s.look(&[], 100.0), (true, false));
        s.full = Some(vec![row(5)]);
        assert_eq!(s.look(&[row(5)], 5000.0), (false, false));
        assert_eq!(s.look(&[row(2)], 6000.0), (false, true));
        // Put back or not, the clock goes on, and is not begun again.
        assert_eq!(s.look(&[row(5)], 6300.0), (false, false));
        assert_eq!(s.look(&[row(1)], 6599.0), (false, false));
        assert_eq!(s.look(&[row(1)], 6600.0), (true, false));
        (s.full, s.since) = (Some(vec![]), None);
        assert_eq!(s.look(&[], 7000.0), (false, true));
        s.minutes = 0;
        assert_eq!(s.look(&[], 1e9), (false, false));
    }
}
