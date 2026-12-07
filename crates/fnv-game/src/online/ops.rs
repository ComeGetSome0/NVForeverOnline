//! The rules of an online server's operations on items (docs/design/online-server.md
//! §26.44): what a command asks is first made whole, then checked against what each side
//! holds as one, and only then applied, both sides together.
//!
//! - [`normalize`]: a command's lines (form, count) as one total per form. A line of no
//!   form or of a count at or below 0 is refused, the whole command with it; two lines of
//!   one form are one total, so a list that names an item twice asks for both at once.
//! - [`Plan`]: every holder's items out and in. [`Plan::check`] refuses a plan in which a
//!   holder gives more of a form than it holds (its whole outflow of the form against its
//!   count, never line by line), names a holder that is not there, or a form that is no
//!   item; a plan that passes can be applied without a step that fails half way.
//! - [`Journal`]: the newest results by a command's key, so a command heard again is
//!   answered with its first result and never applied twice.
//!
//! No game data: forms are numbers; whether one is an item is the caller's to say.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Why a command is not made ([`normalize`], [`Plan::check`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal<H> {
    /// It names nothing to move.
    Nothing,
    /// A line of no form, or of a count at or below 0.
    BadLine { form: u32, count: i64 },
    /// A form that is no item.
    Unknown { form: u32 },
    /// A holder that is not there (a container not in the world, a player not known).
    NoHolder(H),
    /// A holder gives more of a form than it holds.
    Short { holder: H, form: u32, wanted: i64, held: i64 },
}

impl<H: std::fmt::Debug> std::fmt::Display for Refusal<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Nothing => write!(f, "nothing to move"),
            Refusal::BadLine { form, count } => write!(f, "a line of {count} of {form:#010X}"),
            Refusal::Unknown { form } => write!(f, "{form:#010X} is no item"),
            Refusal::NoHolder(h) => write!(f, "{h:?} is not here"),
            Refusal::Short { holder, form, wanted, held } => write!(f, "{holder:?} gives {wanted} of {form:#010X}, holds {held}"),
        }
    }
}

/// `lines` as one total per form (module notes): `Err` for an empty list or a bad line.
pub fn normalize<H>(lines: &[(u32, i32)]) -> Result<BTreeMap<u32, i64>, Refusal<H>> {
    if lines.is_empty() {
        return Err(Refusal::Nothing);
    }
    let mut out: BTreeMap<u32, i64> = BTreeMap::new();
    for &(form, count) in lines {
        if form == 0 || count <= 0 {
            return Err(Refusal::BadLine { form, count: i64::from(count) });
        }
        *out.entry(form).or_default() += i64::from(count);
    }
    Ok(out)
}

/// Every holder's items out and in, as one change (module notes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan<H: Ord> {
    out: BTreeMap<(H, u32), i64>,
    into: BTreeMap<(H, u32), i64>,
}

impl<H: Ord> Default for Plan<H> {
    fn default() -> Self {
        Plan { out: BTreeMap::new(), into: BTreeMap::new() }
    }
}

impl<H: Ord + Clone> Plan<H> {
    pub fn new() -> Self {
        Self::default()
    }

    /// `n` of `form` out of `from` (nothing for `n` at or below 0).
    pub fn take(&mut self, from: H, form: u32, n: i64) -> &mut Self {
        if n > 0 {
            *self.out.entry((from, form)).or_default() += n;
        }
        self
    }

    /// `n` of `form` into `to` (nothing for `n` at or below 0).
    pub fn give(&mut self, to: H, form: u32, n: i64) -> &mut Self {
        if n > 0 {
            *self.into.entry((to, form)).or_default() += n;
        }
        self
    }

    /// Each total of `totals` out of `from` and into `to`.
    pub fn moving(&mut self, from: H, to: H, totals: &BTreeMap<u32, i64>) -> &mut Self {
        for (&form, &n) in totals {
            self.take(from.clone(), form, n);
            self.give(to.clone(), form, n);
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.out.is_empty() && self.into.is_empty()
    }

    /// What goes out: holder, form, count.
    pub fn takes(&self) -> impl Iterator<Item = (&H, u32, i64)> {
        self.out.iter().map(|((h, f), n)| (h, *f, *n))
    }

    /// What comes in: holder, form, count.
    pub fn gives(&self) -> impl Iterator<Item = (&H, u32, i64)> {
        self.into.iter().map(|((h, f), n)| (h, *f, *n))
    }

    /// Every holder the plan changes.
    pub fn holders(&self) -> BTreeSet<H> {
        self.out.keys().chain(self.into.keys()).map(|(h, _)| h.clone()).collect()
    }

    /// Each holder's change by form, in minus out (a form whose change is 0 left out).
    pub fn net(&self) -> BTreeMap<(H, u32), i64> {
        let mut out: BTreeMap<(H, u32), i64> = self.into.clone();
        for (k, n) in &self.out {
            *out.entry(k.clone()).or_default() -= n;
        }
        out.retain(|_, n| *n != 0);
        out
    }

    /// Whether the plan can be applied whole (module notes): every form is an item
    /// (`known`), every holder is there (`held` answers `None` for one that is not) and
    /// gives at most what it holds of each form. The first refusal found, in holder and
    /// form order.
    pub fn check(&self, known: impl Fn(u32) -> bool, mut held: impl FnMut(&H, u32) -> Option<i64>) -> Result<(), Refusal<H>> {
        if self.is_empty() {
            return Err(Refusal::Nothing);
        }
        for (h, form, _) in self.takes().chain(self.gives()) {
            if !known(form) {
                return Err(Refusal::Unknown { form });
            }
            if held(h, form).is_none() {
                return Err(Refusal::NoHolder(h.clone()));
            }
        }
        for (h, form, wanted) in self.takes() {
            let has = held(h, form).unwrap_or(0);
            if has < wanted {
                return Err(Refusal::Short { holder: h.clone(), form, wanted, held: has });
            }
        }
        Ok(())
    }
}

/// The newest results by command key (module notes): at most `cap`, the oldest forgotten
/// first.
#[derive(Debug, Clone)]
pub struct Journal<K: Ord + Clone, R> {
    map: BTreeMap<K, R>,
    order: VecDeque<K>,
    cap: usize,
}

impl<K: Ord + Clone, R> Journal<K, R> {
    pub fn new(cap: usize) -> Self {
        Journal { map: BTreeMap::new(), order: VecDeque::new(), cap: cap.max(1) }
    }

    /// The result kept for `key`.
    pub fn get(&self, key: &K) -> Option<&R> {
        self.map.get(key)
    }

    /// Keep `result` for `key` (a key kept already has its result replaced, its place
    /// kept).
    pub fn record(&mut self, key: K, result: R) {
        if self.map.insert(key.clone(), result).is_none() {
            self.order.push_back(key);
            while self.order.len() > self.cap {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }

    /// The result for `key` changed in place, if one is kept.
    pub fn get_mut(&mut self, key: &K) -> Option<&mut R> {
        self.map.get_mut(key)
    }

    /// Forget every key `keep` says no to.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.map.retain(|k, _| keep(k));
        let map = &self.map;
        self.order.retain(|k| map.contains_key(k));
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum H {
        Player,
        Box,
    }

    const CAPS: u32 = 0x0F;
    const STIMPAK: u32 = 0x0001_5169;

    #[test]
    fn lines_of_one_form_are_one_total() {
        let n = normalize::<H>(&[(STIMPAK, 2), (CAPS, 10), (STIMPAK, 3)]).unwrap();
        assert_eq!(n, BTreeMap::from([(CAPS, 10), (STIMPAK, 5)]));
    }

    #[test]
    fn a_bad_line_refuses_the_whole_list() {
        assert_eq!(normalize::<H>(&[]), Err(Refusal::Nothing));
        assert_eq!(normalize::<H>(&[(STIMPAK, 2), (CAPS, 0)]), Err(Refusal::BadLine { form: CAPS, count: 0 }));
        assert_eq!(normalize::<H>(&[(STIMPAK, -4)]), Err(Refusal::BadLine { form: STIMPAK, count: -4 }));
        assert_eq!(normalize::<H>(&[(0, 1)]), Err(Refusal::BadLine { form: 0, count: 1 }));
        // Sums past i32 do not wrap.
        assert_eq!(normalize::<H>(&[(CAPS, i32::MAX), (CAPS, i32::MAX)]).unwrap()[&CAPS], 2 * i64::from(i32::MAX));
    }

    /// A holder's whole outflow of a form is checked, not each line: two lines of 5 of
    /// an item held 5 times are refused.
    #[test]
    fn the_whole_outflow_is_checked() {
        let held = |h: &H, f: u32| Some(match (h, f) {
            (H::Player, STIMPAK) => 5,
            (H::Box, CAPS) => 100,
            _ => 0,
        });
        let mut p = Plan::new();
        p.moving(H::Player, H::Box, &normalize::<H>(&[(STIMPAK, 5), (STIMPAK, 5)]).unwrap());
        assert_eq!(p.check(|_| true, held), Err(Refusal::Short { holder: H::Player, form: STIMPAK, wanted: 10, held: 5 }));
        let mut ok = Plan::new();
        ok.moving(H::Player, H::Box, &normalize::<H>(&[(STIMPAK, 5)]).unwrap()).take(H::Box, CAPS, 60).give(H::Player, CAPS, 60);
        assert_eq!(ok.check(|_| true, held), Ok(()));
        assert_eq!(ok.net(), BTreeMap::from([((H::Player, CAPS), 60), ((H::Player, STIMPAK), -5), ((H::Box, CAPS), -60), ((H::Box, STIMPAK), 5)]));
        assert_eq!(ok.holders(), BTreeSet::from([H::Player, H::Box]));
    }

    #[test]
    fn unknown_forms_and_missing_holders_are_refused() {
        let mut p = Plan::new();
        p.moving(H::Player, H::Box, &BTreeMap::from([(0x00AB_CDEF, 1)]));
        assert_eq!(p.check(|f| f != 0x00AB_CDEF, |_, _| Some(9)), Err(Refusal::Unknown { form: 0x00AB_CDEF }));
        let mut q = Plan::new();
        q.give(H::Box, CAPS, 1);
        assert_eq!(q.check(|_| true, |h, _| (*h == H::Player).then_some(0)), Err(Refusal::NoHolder(H::Box)));
        assert_eq!(Plan::<H>::new().check(|_| true, |_, _| Some(0)), Err(Refusal::Nothing));
    }

    /// The last item: the first plan passes and, once applied, the second finds it gone.
    #[test]
    fn two_takes_of_the_last_item_one_wins() {
        let mut held = BTreeMap::from([((H::Box, STIMPAK), 1i64)]);
        let take = || {
            let mut p = Plan::new();
            p.take(H::Box, STIMPAK, 1).give(H::Player, STIMPAK, 1);
            p
        };
        let (a, b) = (take(), take());
        fn look(held: &BTreeMap<(H, u32), i64>) -> impl FnMut(&H, u32) -> Option<i64> + '_ {
            move |h, f| Some(held.get(&(*h, f)).copied().unwrap_or(0))
        }
        assert_eq!(a.check(|_| true, look(&held)), Ok(()));
        for ((h, f), n) in a.net() {
            *held.entry((h, f)).or_default() += n;
        }
        assert!(matches!(b.check(|_| true, look(&held)), Err(Refusal::Short { held: 0, .. })));
    }

    #[test]
    fn a_journal_keeps_the_newest_and_answers_a_key_again() {
        let mut j: Journal<u32, &str> = Journal::new(2);
        j.record(1, "done");
        j.record(2, "refused");
        assert_eq!(j.get(&1), Some(&"done"));
        j.record(1, "saved");
        assert_eq!((j.get(&1), j.len()), (Some(&"saved"), 2));
        j.record(3, "done");
        assert_eq!(j.get(&1), None, "the oldest key goes first");
        assert_eq!(j.get(&3), Some(&"done"));
        j.retain(|k| *k != 3);
        assert_eq!((j.get(&3), j.len()), (None, 1));
    }
}
