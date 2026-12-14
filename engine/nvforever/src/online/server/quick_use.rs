//! The server's own check of quick slots and healing items (docs/design/online-server.md
//! §26.138). A player's game refuses what these rules refuse before it uses anything
//! (`nvf_play::online::quick_use`); the server judges each use it is told
//! (`intent::USE`) again, on its own count, whatever that game did.
//!
//! - **Action Points**: a use the player's game said came from a quick slot
//!   (`intent::QUICK`, told ahead of the use; kept [`CREDIT_KEEP`]) costs the server's
//!   `quick-use-ap`. The server keeps what each player's quick uses spent, coming back at
//!   the game's `fActionPointsRestoreRate` × the stand-in's full AP a second (as the
//!   player's game regenerates them, `nvf_play::vats_mode`). A use the count cannot pay
//!   ([`AP_SLACK`] given for the regeneration's timing) is refused. Only the quick uses'
//!   spending is counted here: VATS and sprinting spend the player's AP in its game alone,
//!   so the server is the more lenient of the two [design: a check against a game that
//!   leaves the quick slot's AP out, not a copy of the player's AP].
//! - **Healing items**: after one (a Medicine item that restores health or a limb, from a
//!   quick slot or the Pip-Boy) the next waits `heal-cooldown-seconds`, less
//!   [`COOLDOWN_SLACK`] for the uses' travel (each is told a second after it, give or take
//!   the network).
//! - A refused use is not taken on the stand-in: its game is told the server's count of
//!   the item and its health (`characters`), and a line in the player's language
//!   (`quick.no-ap`, `quick.cooldown`).
//!
//! Log: `quick use: ...`.

use nvf_net::sessions::SessionId;
use nvf_play::online::quick_use::Rules;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long a quick slot's word waits for the use it goes with.
pub const CREDIT_KEEP: Duration = Duration::from_secs(10);
/// The AP a use may lack and still be taken (the regeneration's timing on two machines).
pub const AP_SLACK: f32 = 3.0;
/// The seconds the healing items' wait is shorter on the server (the uses' travel).
pub const COOLDOWN_SLACK: f32 = 1.5;

/// Why a use was refused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal {
    /// Too few Action Points: the cost, and what the count had.
    NoAp { cost: f32, had: f32 },
    /// A healing item too soon: seconds left.
    Cooldown { left: f32 },
}

/// The server's count for every player.
#[derive(Default)]
pub struct QuickUses {
    /// Quick slot uses told, not yet matched with their use: (player, form) → (count, when).
    credit: BTreeMap<(SessionId, u32), (i32, Instant)>,
    /// The AP each player's quick uses spent, as of when.
    spent: BTreeMap<SessionId, (f32, Instant)>,
    /// When each player's healing items' wait runs out.
    heal_until: BTreeMap<SessionId, Instant>,
    /// Refusals to tell their players (`characters` sends them).
    pub told: Vec<(SessionId, Refusal)>,
}

impl QuickUses {
    /// A quick slot's word (`intent::QUICK`): `n` uses of `form` came from a quick slot.
    pub fn credit(&mut self, id: SessionId, form: u32, n: i32, now: Instant) {
        let c = self.credit.entry((id, form)).or_insert((0, now));
        if now.duration_since(c.1) > CREDIT_KEEP {
            c.0 = 0;
        }
        c.0 = (c.0 + n.max(0)).min(1000);
        c.1 = now;
    }

    /// Judge `value` uses of `form` by player `id` (module notes): how many to take, in
    /// order, and why the rest are refused. `healing`: a healing item; `full_ap`: the
    /// stand-in's full AP (0 or less: not known, no AP check); `rate`: the share of it that
    /// comes back a second.
    #[allow(clippy::too_many_arguments)]
    pub fn judge(&mut self, id: SessionId, form: u32, value: i32, healing: bool, full_ap: f32, rate: f32, rules: Rules, now: Instant) -> (i32, Option<Refusal>) {
        let mut taken = 0;
        let mut why = None;
        for _ in 0..value.max(0) {
            if healing && rules.heal_cooldown > 0.0 {
                if let Some(left) = self.heal_until.get(&id).map(|u| u.saturating_duration_since(now).as_secs_f32()).filter(|l| *l > 0.0) {
                    why = Some(Refusal::Cooldown { left });
                    break;
                }
            }
            let credit = self.credit.get_mut(&(id, form)).filter(|c| c.0 > 0 && now.duration_since(c.1) <= CREDIT_KEEP);
            let quick = credit.is_some();
            if let Some(c) = credit {
                c.0 -= 1;
            }
            if quick && rules.ap > 0.0 && full_ap > 0.0 {
                let (spent, at) = self.spent.get(&id).copied().unwrap_or((0.0, now));
                let back = full_ap * rate.max(0.0) * now.saturating_duration_since(at).as_secs_f32();
                let spent = (spent - back).clamp(0.0, full_ap);
                let had = full_ap - spent;
                if had + AP_SLACK < rules.ap {
                    self.spent.insert(id, (spent, now));
                    why = Some(Refusal::NoAp { cost: rules.ap, had });
                    break;
                }
                self.spent.insert(id, ((spent + rules.ap).min(full_ap), now));
            }
            if healing && rules.heal_cooldown > 0.0 {
                self.heal_until.insert(id, now + Duration::from_secs_f32((rules.heal_cooldown - COOLDOWN_SLACK).max(0.0)));
            }
            taken += 1;
        }
        self.credit.retain(|_, c| c.0 > 0 && now.duration_since(c.1) <= CREDIT_KEEP);
        (taken, why)
    }

    /// A player's session closed.
    pub fn forget(&mut self, id: SessionId) {
        self.credit.retain(|(s, _), _| *s != id);
        self.spent.remove(&id);
        self.heal_until.remove(&id);
        self.told.retain(|(s, _)| *s != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STIM: u32 = 0x0001_5169;
    const RULES: Rules = Rules { ap: 15.0, heal_cooldown: 10.0 };

    fn id() -> SessionId {
        SessionId::new(0, 1)
    }

    #[test]
    fn a_second_healing_item_waits_out_the_cooldown() {
        let mut q = QuickUses::default();
        let t = Instant::now();
        assert_eq!(q.judge(id(), STIM, 1, true, 80.0, 0.06, RULES, t), (1, None));
        let (n, why) = q.judge(id(), STIM, 1, true, 80.0, 0.06, RULES, t + Duration::from_secs(3));
        assert_eq!(n, 0);
        assert!(matches!(why, Some(Refusal::Cooldown { left }) if (5.0..6.0).contains(&left)));
        // The slack: 9 s after is enough on the server.
        assert_eq!(q.judge(id(), STIM, 1, true, 80.0, 0.06, RULES, t + Duration::from_secs(9)), (1, None));
        // Two at once: one taken.
        let (n, _) = q.judge(id(), STIM, 2, true, 80.0, 0.06, RULES, t + Duration::from_secs(30));
        assert_eq!(n, 1);
    }

    #[test]
    fn quick_uses_spend_ap_that_comes_back() {
        let mut q = QuickUses::default();
        let t = Instant::now();
        const JET: u32 = 0x0001_5168;
        // 45 AP: three uses of 15, the fourth refused.
        for k in 0..3 {
            q.credit(id(), JET, 1, t);
            assert_eq!(q.judge(id(), JET, 1, false, 45.0, 0.0, RULES, t), (1, None), "use {k}");
        }
        q.credit(id(), JET, 1, t);
        assert!(matches!(q.judge(id(), JET, 1, false, 45.0, 0.0, RULES, t), (0, Some(Refusal::NoAp { .. }))));
        // A use not from a quick slot costs none.
        assert_eq!(q.judge(id(), JET, 1, false, 45.0, 0.0, RULES, t), (1, None));
        // Back at 6 % a second: 15 of 45 back in about 5.6 s.
        q.credit(id(), JET, 1, t);
        assert_eq!(q.judge(id(), JET, 1, false, 45.0, 0.06, RULES, t + Duration::from_secs(6)), (1, None));
    }

    #[test]
    fn an_old_word_is_not_taken() {
        let mut q = QuickUses::default();
        let t = Instant::now();
        q.credit(id(), STIM, 1, t);
        q.judge(id(), STIM, 1, false, 15.0, 0.0, RULES, t);
        q.credit(id(), STIM, 1, t);
        // 11 s later the word is gone: the use is not a quick one, nothing to pay.
        assert_eq!(q.judge(id(), STIM, 1, false, 15.0, 0.0, RULES, t + Duration::from_secs(11)), (1, None));
    }
}
