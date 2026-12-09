//! The rules of an online server's bank (docs/design/online-server.md §26.59): one caps
//! balance per character, kept by the server, put in and taken out at bank terminals.
//! What a deposit, a withdrawal or a transfer costs and whether it may be made, as numbers
//! only; the server makes each one an operation on items (`server::ops`), both sides and
//! the account's journal in one transaction.
//!
//! - **Fees** ([`Fee`]): a share of the amount in hundredths of a percent, rounded to the
//!   nearest cap (a half up), and at least [`Fee::min`] when the share is above 0. A fee of
//!   0 % costs nothing [design: the owner's defaults, withdraw 2 % min 1, transfer 2 % min
//!   1, deposit 0].
//! - **Deposit** ([`Rules::deposit`]): the player gives `amount`; the account gets `amount`
//!   less the deposit fee.
//! - **Withdraw** ([`Rules::withdraw`]): the player gets `amount`; the account gives
//!   `amount` and the fee.
//! - **Transfer** ([`Rules::transfer`]): one account gives `amount` and the fee, another
//!   gets `amount`.
//! - **Limits**: an amount above 0; no account above [`Rules::max_balance`] (at most
//!   [`MAX_BALANCE`], which an item count holds); no account below 0.
//!
//! The fee is no item anywhere: it leaves the game (a money sink).
//!
//! No game data: caps are form 0x0F, a number.

/// The caps' form [documented: FalloutNV.esm, MISC `Caps001` 0x0000000F].
pub const CAPS: u32 = 0x0F;

/// The largest balance any server may allow: an item count is an `i32`.
pub const MAX_BALANCE: i64 = i32::MAX as i64;

/// The default ceiling of an account [design: the owner's 1 000 000 000].
pub const DEFAULT_MAX_BALANCE: i64 = 1_000_000_000;

/// A fee: `basis` hundredths of a percent of the amount (200: 2 %), at least `min` caps
/// when `basis` is above 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fee {
    pub basis: u32,
    pub min: i64,
}

impl Fee {
    pub const NONE: Fee = Fee { basis: 0, min: 0 };

    /// `percent` (0 to 100, two decimals kept) with `min`; `None` for a share out of range.
    pub fn percent(percent: f64, min: i64) -> Option<Fee> {
        (percent.is_finite() && (0.0..=100.0).contains(&percent) && min >= 0).then(|| Fee { basis: (percent * 100.0).round() as u32, min })
    }

    /// The fee on `amount` (module notes): 0 for no share or no amount.
    pub fn on(&self, amount: i64) -> i64 {
        if self.basis == 0 || amount <= 0 {
            return 0;
        }
        let share = (i128::from(amount) * i128::from(self.basis) + 5_000) / 10_000;
        (share as i64).max(self.min)
    }

    /// The share as a percent, for the screen and the log.
    pub fn shown(&self) -> String {
        let whole = self.basis / 100;
        match self.basis % 100 {
            0 => format!("{whole}%"),
            part if part % 10 == 0 => format!("{whole}.{}%", part / 10),
            part => format!("{whole}.{part:02}%"),
        }
    }
}

/// A server's bank rules (`[bank]` in server.toml).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub deposit_fee: Fee,
    pub withdraw_fee: Fee,
    pub transfer_fee: Fee,
    /// No account above this, at most [`MAX_BALANCE`].
    pub max_balance: i64,
    /// No bank use while the player is in combat.
    pub no_combat: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { deposit_fee: Fee::NONE, withdraw_fee: Fee { basis: 200, min: 1 }, transfer_fee: Fee { basis: 200, min: 1 }, max_balance: DEFAULT_MAX_BALANCE, no_combat: true }
    }
}

/// What a deposit, a withdrawal or a transfer moves: the side that gives loses `debit`, the
/// side that gets gains `credit`; `fee` leaves the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    pub amount: i64,
    pub fee: i64,
    pub debit: i64,
    pub credit: i64,
}

/// Why a bank operation is not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// An amount at or below 0, or above what any account may hold.
    BadAmount(i64),
    /// The side that gives has `held`, the operation takes `wanted`.
    Short { wanted: i64, held: i64 },
    /// The account that gets would hold `would`, above the ceiling `max`.
    Over { would: i64, max: i64 },
    /// The fee is the whole amount or more: nothing would arrive.
    Eaten { amount: i64, fee: i64 },
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::BadAmount(n) => write!(f, "{n} is no amount"),
            Refusal::Short { wanted, held } => write!(f, "{wanted} wanted, {held} held"),
            Refusal::Over { would, max } => write!(f, "the account would hold {would}, more than {max}"),
            Refusal::Eaten { amount, fee } => write!(f, "the fee of {fee} takes the whole {amount}"),
        }
    }
}

impl Rules {
    /// The ceiling in force: [`Rules::max_balance`] kept to 1 ..= [`MAX_BALANCE`].
    pub fn ceiling(&self) -> i64 {
        self.max_balance.clamp(1, MAX_BALANCE)
    }

    fn amount(&self, amount: i64) -> Result<(), Refusal> {
        if amount <= 0 || amount > MAX_BALANCE {
            return Err(Refusal::BadAmount(amount));
        }
        Ok(())
    }

    fn into_account(&self, balance: i64, credit: i64) -> Result<(), Refusal> {
        let would = balance.saturating_add(credit);
        if would > self.ceiling() {
            return Err(Refusal::Over { would, max: self.ceiling() });
        }
        Ok(())
    }

    /// A deposit of `amount` by a player holding `held` caps into an account of `balance`.
    pub fn deposit(&self, amount: i64, held: i64, balance: i64) -> Result<Quote, Refusal> {
        self.amount(amount)?;
        let fee = self.deposit_fee.on(amount);
        if fee >= amount {
            return Err(Refusal::Eaten { amount, fee });
        }
        if held < amount {
            return Err(Refusal::Short { wanted: amount, held });
        }
        let credit = amount - fee;
        self.into_account(balance, credit)?;
        Ok(Quote { amount, fee, debit: amount, credit })
    }

    /// A withdrawal of `amount` (what the player gets) from an account of `balance` by a
    /// player holding `held` caps (an item count holds no more than [`MAX_BALANCE`]).
    pub fn withdraw(&self, amount: i64, held: i64, balance: i64) -> Result<Quote, Refusal> {
        self.amount(amount)?;
        let fee = self.withdraw_fee.on(amount);
        let debit = amount + fee;
        if balance < debit {
            return Err(Refusal::Short { wanted: debit, held: balance });
        }
        let would = held.saturating_add(amount);
        if would > MAX_BALANCE {
            return Err(Refusal::Over { would, max: MAX_BALANCE });
        }
        Ok(Quote { amount, fee, debit, credit: amount })
    }

    /// A transfer of `amount` from an account of `from` to one of `to`.
    pub fn transfer(&self, amount: i64, from: i64, to: i64) -> Result<Quote, Refusal> {
        self.amount(amount)?;
        let fee = self.transfer_fee.on(amount);
        let debit = amount + fee;
        if from < debit {
            return Err(Refusal::Short { wanted: debit, held: from });
        }
        self.into_account(to, amount)?;
        Ok(Quote { amount, fee, debit, credit: amount })
    }

    /// The most a player holding `held` may put into an account of `balance` (0: none).
    pub fn max_deposit(&self, held: i64, balance: i64) -> i64 {
        let room = self.ceiling() - balance;
        // The credit is the amount less its fee: the largest amount whose credit fits.
        let mut best = held.min(room.saturating_add(self.deposit_fee.on(held))).max(0);
        while best > 0 && self.deposit(best, held, balance).is_err() {
            best = self.step_down(best, |a| self.deposit(a, held, balance).is_ok());
        }
        best
    }

    /// The most a player holding `held` may take out of an account of `balance`: the
    /// largest amount whose amount and fee the balance holds (0: none).
    pub fn max_withdraw(&self, held: i64, balance: i64) -> i64 {
        let mut best = balance.min(MAX_BALANCE - held.clamp(0, MAX_BALANCE)).max(0);
        while best > 0 && self.withdraw(best, held, balance).is_err() {
            best = self.step_down(best, |a| self.withdraw(a, held, balance).is_ok());
        }
        best
    }

    /// The most an account of `from` may send to one of `to`: the largest amount whose
    /// amount and fee `from` holds and that `to` has room for (0: none).
    pub fn max_transfer(&self, from: i64, to: i64) -> i64 {
        let mut best = from.min(self.ceiling() - to).max(0);
        while best > 0 && self.transfer(best, from, to).is_err() {
            best = self.step_down(best, |a| self.transfer(a, from, to).is_ok());
        }
        best
    }

    /// The largest amount below `from` that `ok` takes, found by halving (the fee only
    /// grows with the amount, so what passes is everything below a line).
    fn step_down(&self, from: i64, ok: impl Fn(i64) -> bool) -> i64 {
        let (mut lo, mut hi) = (0i64, from);
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if ok(mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

/// The fixed amounts a terminal offers [design: the owner's 10 / 100 / 500 / 1000], those
/// at most `max`.
pub fn offered(max: i64) -> Vec<i64> {
    [10, 100, 500, 1000].into_iter().filter(|&a| a <= max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fee_is_its_share_rounded_and_at_least_its_minimum() {
        let two = Fee { basis: 200, min: 1 };
        assert_eq!([two.on(100), two.on(10), two.on(1), two.on(125), two.on(175), two.on(1000)], [2, 1, 1, 3, 4, 20]);
        assert_eq!(Fee::NONE.on(1_000_000), 0, "no share, no fee, whatever the minimum");
        assert_eq!(two.on(0), 0);
        assert_eq!(Fee::percent(2.0, 1), Some(two));
        assert_eq!(Fee::percent(2.5, 0).map(|f| f.basis), Some(250));
        assert_eq!(Fee::percent(101.0, 0), None);
        assert_eq!(Fee::percent(f64::NAN, 0), None);
        assert_eq!([two.shown(), Fee { basis: 250, min: 0 }.shown(), Fee { basis: 5, min: 0 }.shown()], ["2%", "2.5%", "0.05%"]);
        // A share of the largest amount does not overflow.
        assert_eq!(Fee { basis: 10_000, min: 0 }.on(MAX_BALANCE), MAX_BALANCE);
    }

    #[test]
    fn a_deposit_takes_the_amount_and_credits_it_less_its_fee() {
        let r = Rules::default();
        assert_eq!(r.deposit(100, 340, 1250), Ok(Quote { amount: 100, fee: 0, debit: 100, credit: 100 }));
        assert_eq!(r.deposit(400, 340, 0), Err(Refusal::Short { wanted: 400, held: 340 }));
        assert_eq!(r.deposit(0, 340, 0), Err(Refusal::BadAmount(0)));
        assert_eq!(r.deposit(-5, 340, 0), Err(Refusal::BadAmount(-5)));
        let fee = Rules { deposit_fee: Fee { basis: 100, min: 1 }, ..r };
        assert_eq!(fee.deposit(100, 100, 0), Ok(Quote { amount: 100, fee: 1, debit: 100, credit: 99 }));
        assert_eq!(fee.deposit(1, 1, 0), Err(Refusal::Eaten { amount: 1, fee: 1 }), "nothing would arrive");
    }

    #[test]
    fn a_withdrawal_takes_the_amount_and_its_fee() {
        let r = Rules::default();
        assert_eq!(r.withdraw(100, 0, 1250), Ok(Quote { amount: 100, fee: 2, debit: 102, credit: 100 }));
        assert_eq!(r.withdraw(100, 0, 101), Err(Refusal::Short { wanted: 102, held: 101 }), "the fee must be there too");
        assert_eq!(r.max_withdraw(0, 1250), 1225, "1225 + 25 = 1250");
        assert_eq!(r.max_withdraw(0, 1), 0, "one cap pays no fee and a cap");
        assert_eq!(r.max_withdraw(0, 2), 1);
        assert_eq!(r.max_withdraw(0, 0), 0);
        for b in [3, 50, 51, 52, 1000, 99_999] {
            let m = r.max_withdraw(0, b);
            assert!(r.withdraw(m, 0, b).is_ok() && r.withdraw(m + 1, 0, b).is_err(), "{b}: {m} is the most");
        }
    }

    #[test]
    fn no_account_or_pocket_runs_over() {
        let r = Rules { max_balance: 1000, ..Rules::default() };
        assert_eq!(r.deposit(100, 100, 950), Err(Refusal::Over { would: 1050, max: 1000 }));
        assert_eq!(r.max_deposit(500, 950), 50);
        assert_eq!(r.max_deposit(20, 950), 20);
        assert_eq!(r.max_deposit(0, 0), 0);
        // A pocket near what a count holds takes no more.
        assert_eq!(Rules::default().withdraw(10, MAX_BALANCE - 5, 100), Err(Refusal::Over { would: MAX_BALANCE + 5, max: MAX_BALANCE }));
        assert_eq!(Rules::default().max_withdraw(MAX_BALANCE - 5, 100), 5);
        // A ceiling above what a count holds is kept to it.
        let huge = Rules { max_balance: i64::MAX, ..Rules::default() };
        assert_eq!(huge.ceiling(), MAX_BALANCE);
        assert!(huge.deposit(10, 10, MAX_BALANCE - 5).is_err());
        assert_eq!(huge.deposit(i64::MAX, i64::MAX, 0), Err(Refusal::BadAmount(i64::MAX)));
    }

    #[test]
    fn a_transfer_takes_amount_and_fee_and_credits_the_amount() {
        let r = Rules::default();
        assert_eq!(r.transfer(500, 1000, 0), Ok(Quote { amount: 500, fee: 10, debit: 510, credit: 500 }));
        assert_eq!(r.transfer(500, 505, 0), Err(Refusal::Short { wanted: 510, held: 505 }));
        let low = Rules { max_balance: 600, ..r };
        assert_eq!(low.transfer(500, 1000, 200), Err(Refusal::Over { would: 700, max: 600 }));
        // The most it may send: its amount and 2% fee within 1000; the room of the other.
        assert_eq!(r.max_transfer(1000, 0), 980);
        assert!(r.transfer(980, 1000, 0).is_ok() && r.transfer(981, 1000, 0).is_err());
        assert_eq!((low.max_transfer(1000, 200), low.max_transfer(1000, 600), r.max_transfer(0, 0), r.max_transfer(1, 0)), (400, 0, 0, 0));
    }

    #[test]
    fn the_offered_amounts_are_those_within_reach() {
        assert_eq!(offered(340), vec![10, 100]);
        assert_eq!(offered(5000), vec![10, 100, 500, 1000]);
        assert!(offered(5).is_empty());
    }
}
