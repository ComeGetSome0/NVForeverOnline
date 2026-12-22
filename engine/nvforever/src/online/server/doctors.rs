//! A doctor's care on an online server (private fork, docs/design/online-server.md
//! §26.242): what a player paid, and what it was given for it.
//!
//! A player talks to a master's doctor in its own game, which takes the caps and, some
//! seconds later, heals the player there (`fnv_game::online::services`). The player's health,
//! limbs, rads and effects are the server's, so its game tells the care (`intent::CARE`) and
//! the server gives it to the stand-in (`characters::give_care`, `Game::give_care`). Here is
//! the count that keeps it honest:
//!
//! - **Paid first** ([`Cares::paid`]): the caps the player's intents spent, kept
//!   [`PAID_KEEP`]; a care takes its line's price from them.
//! - **One payment, one line**: a line whose doctor sets more than one stage (heals, then
//!   cures) gives each of them once for its one price ([`Cares::affords`]); the same again
//!   is a new payment.
//!
//! Log: `doctors: <who> seen to: ...`, `doctors: <who>'s care not given: <why>` (audit
//! "refused-care").

use fnv_game::online::services::Care;
use fnv_sim::FormId;
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long caps spent may still pay for a care [design: a doctor's work takes 8 to 10 s
/// and waits for the screen's fade; `fnv_game::online::services::DOCTOR_RUN` is its most].
pub const PAID_KEEP: Duration = Duration::from_secs(60);

/// What the server keeps of its players' cares (module notes).
#[derive(Default)]
pub struct Cares {
    /// Who gives the care that follows, by which line (`intent::CARE_BY`).
    by: BTreeMap<SessionId, (FormId, FormId)>,
    /// Caps each player spent lately, and when.
    paid: BTreeMap<SessionId, Vec<(i32, Instant)>>,
    /// The cares each player was given for the line it last paid, and when it did.
    given: BTreeMap<SessionId, (Vec<Care>, Instant)>,
}

impl Cares {
    /// The doctor and the line (its bits) of the care that follows.
    pub fn by(&mut self, id: SessionId, doctor: u32, line: i32) {
        self.by.insert(id, (FormId(doctor), FormId(line as u32)));
    }

    /// The care told now: `quest` and `stage`, or 0 for the line's own; `None`: nobody was
    /// named before it.
    pub fn care(&mut self, id: SessionId, quest: u32, stage: i32) -> Option<Care> {
        let (doctor, line) = self.by.remove(&id)?;
        Some(Care { doctor, line, stage: (quest != 0).then_some((FormId(quest), stage)) })
    }

    /// The player spent `caps`.
    pub fn paid(&mut self, id: SessionId, caps: i32, now: Instant) {
        let all = self.paid.entry(id).or_default();
        all.retain(|(_, at)| now.duration_since(*at) < PAID_KEEP);
        all.push((caps.max(0), now));
    }

    /// Whether `care` is another one of the line the player paid for already.
    fn of_paid_line(&self, id: SessionId, care: Care, now: Instant) -> bool {
        self.given.get(&id).is_some_and(|(given, at)| {
            now.duration_since(*at) < PAID_KEEP && given.iter().all(|g| (g.doctor, g.line) == (care.doctor, care.line) && g.stage != care.stage)
        })
    }

    /// Whether the player paid `price` for `care` (module notes); `Err` why not.
    pub fn affords(&self, id: SessionId, care: Care, price: i32, now: Instant) -> Result<(), String> {
        if price <= 0 || self.of_paid_line(id, care, now) {
            return Ok(());
        }
        let has: i32 = self.paid.get(&id).into_iter().flatten().filter(|(_, at)| now.duration_since(*at) < PAID_KEEP).fold(0, |n, (c, _)| n.saturating_add(*c));
        if has < price { Err(format!("{price} caps asked by {}, {has} paid lately", care.line)) } else { Ok(()) }
    }

    /// `care` was given: its price is taken from what was paid.
    pub fn took(&mut self, id: SessionId, care: Care, price: i32, now: Instant) {
        if self.of_paid_line(id, care, now) {
            if let Some((given, _)) = self.given.get_mut(&id) {
                given.push(care);
            }
            return;
        }
        let mut left = price.max(0);
        for (c, _) in self.paid.get_mut(&id).into_iter().flatten().filter(|(_, at)| now.duration_since(*at) < PAID_KEEP) {
            let n = left.min(*c);
            *c -= n;
            left -= n;
        }
        self.given.insert(id, (vec![care], now));
    }

    /// Forget a player that left.
    pub fn forget(&mut self, id: SessionId) {
        self.by.remove(&id);
        self.paid.remove(&id);
        self.given.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A care is paid once: its line's other stages come with it, the same again is a new
    /// payment, and caps spent long ago pay for nothing.
    #[test]
    fn a_care_is_paid_once() {
        let id = SessionId::new(1, 1);
        let t = Instant::now();
        let care = |stage| Care { doctor: FormId(1), line: FormId(2), stage: Some((FormId(3), stage)) };
        let mut c = Cares::default();
        assert!(c.affords(id, care(10), 75, t).is_err(), "nothing paid");
        c.paid(id, 50, t);
        assert!(c.affords(id, care(10), 75, t).is_err(), "too little");
        c.paid(id, 25, t);
        assert!(c.affords(id, care(10), 75, t).is_ok());
        c.took(id, care(10), 75, t);
        assert!(c.affords(id, care(10), 75, t).is_err(), "the same again");
        assert!(c.affords(id, care(30), 75, t).is_ok(), "the line's other stage");
        c.took(id, care(30), 75, t);
        assert!(c.affords(id, care(30), 75, t).is_err());
        let other = Care { line: FormId(9), ..care(20) };
        assert!(c.affords(id, other, 100, t).is_err(), "another line");
        assert!(c.affords(id, other, 0, t).is_ok(), "a free one");
        c.paid(id, 100, t);
        assert!(c.affords(id, other, 100, t + PAID_KEEP).is_err(), "paid long ago");
        // Who gives it is named each time.
        assert_eq!(c.care(id, 3, 10), None);
        c.by(id, 1, 2);
        assert_eq!(c.care(id, 3, 10), Some(care(10)));
        c.by(id, 1, 2);
        assert_eq!(c.care(id, 0, 0), Some(Care { stage: None, ..care(0) }));
    }
}
