//! An online server's own terminals, their network side (docs/design/online-server.md
//! §26.59, the bank's stage B1, and §26.61, its transfers, B2; the player's screen is
//! `nvf_play::terminal::remote`).
//!
//! - **Which**: the references `[bank] terminals` names (Editor IDs or FormIDs) and the
//!   ones an admin put down (`bank place`, kept by the server: `server::bank::Banks::placed`,
//!   and their references by `server::placed`). Each logged-in player is told the list
//!   ([`Term::Remote`]) and again when it changes.
//! - **Pages**: the server keeps each player's open screen ([`Screen`]: which page, its
//!   number) and makes every page: the bank's name, the account's balance, the caps the
//!   character holds, the rows, in the player's language (`server::lang`). A player's game
//!   sends only the row chosen or the amount typed, with the page's number: a choice on a
//!   page the server no longer shows is not taken (the page is sent again).
//! - **Checks**, on every command: the terminal is one of the server's and stands in the
//!   world, the player is logged in with its character and stand-in, within
//!   [`fnv_game::remote_talk::REACH`] of it in the same space, not in combat (`[bank]
//!   no-combat`), and not faster than [`GAP`] since its last command. A refusal is the
//!   page again with why at the bottom.
//! - **A deposit, a withdrawal or a transfer** is one operation of the server's
//!   (`server::bank::bank_op`): its page is the answer, sent only once the database keeps
//!   it. A transfer (B2) goes from the account to another (a player on the server, one of
//!   the account's last recipients; the chat's `/pay <name> <caps>` names any kept
//!   character), asked on a page that shows its fee and total first; its recipient on the
//!   server gets a notice once it is kept. `[bank] daily-transfer-limit` caps what an
//!   account sends in 24 hours; a large transfer (`alert-over`) or more than
//!   [`bank::ALERTS_PER_HOUR`] in an hour is a warning in the log.
//!
//! - **Bankers** (§26.105): an actor is a banker when its reference's or base's Editor ID
//!   starts with `NVFBanker` (`NVFBanker<Bank>` banks at `NVFBankVault<Bank>`, plain
//!   `NVFBanker` at its cell's bank), when `[bank] bankers` names it, or when an admin
//!   made it one (`bank banker`, kept: `server::bank::Banks::placed_bankers`). A talk a
//!   player starts with one is not run (`nvf_play::online::progress`): the server opens
//!   its screen on the player's game ([`Term::Show`]); the chat's `/bank` does the same
//!   beside a banker whose talk runs in the player's own game (a master's merchant keeps
//!   its conversation). Its pages are the terminal's, with the bank's name, the banker's
//!   greeting (`bank.greetings.<bank>` else `bank.greeting`, our own words) and a row
//!   that opens the player's vault at that bank ([`Term::OpenContainer`]: the bank's
//!   vault container nearest the banker, within reach of the banker). Checked as a
//!   terminal is, and the banker stands there alive and not in combat.
//!
//! - **A faction's treasury and vault** (§26.135; the owner, 2026-12-14: "the faction's
//!   treasury only through the bank, and a faction's vault"): the main page of one of a
//!   player faction (`server::factions`) has Faction treasury, a banker's also Faction
//!   vault. The treasury's page reads the faction, its sum, the last ins and outs, and
//!   moves caps between the player and it ([`Move::FactionIn`], [`Move::FactionOut`]:
//!   `Factions::bank_move`, no fee); taking out is for the ranks `[faction]
//!   treasury-withdraw` names. The vault opens as the player's own does, the faction's
//!   account in its place (`stash::Stashes::faction_vaults`).
//!
//! - **A player's property** (§26.290; the owner, 2026-12-28: a house is sold only at a
//!   bank, and caps are put there on an account its upkeep is taken from): on a server with
//!   houses (`server::housing`) the main page has Property, whose page lists the player's
//!   houses, the houses for sale and what waits in its lost and found. A house's page
//!   reads how its upkeep stands and its account, puts caps the player carries on it
//!   ([`Move::HomeIn`]), names its guests, shows again what its owner hid there, and sells
//!   it, asked once more on a page that says what is given back.
//!
//! Log: `terminals: ...`, the transfers' `bank: ...`.

use super::lang;
use super::server::bank::{self, Ask, Done, Kind, Refused};
use super::server::housing::{Home, Property};
use super::server::ops::{Key, Live};
use bevy::prelude::*;
use fnv_game::online::bank::{offered, Rules};
use fnv_sim::FormId;
use nvf_net::repl::{self, TermPage};
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;
use std::time::Instant;

/// Statement lines on its page.
pub(crate) const STATEMENT: usize = 10;
/// Ins and outs of a faction's treasury on its page, over the rows.
const FACTION_LINES: usize = 5;
/// The names a page of a house's guests, or of the players to invite, lists; the rest on
/// its next pages [design: a terminal's screen of rows].
pub(crate) const NAMES: usize = 10;

/// Where caps go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Move {
    Deposit,
    Withdraw,
    /// To this account.
    Transfer(u32),
    /// Into the player's faction's treasury (§26.135).
    FactionIn,
    /// Out of it.
    FactionOut,
    /// Onto the account of the player's house of this number (§26.290).
    HomeIn(u16),
}

/// Which of the bank's pages a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum At {
    Main,
    /// The amounts to choose.
    Pick(Move),
    Statement,
    /// An amount to type.
    Amount(Move),
    /// The recipients to choose (a transfer).
    Recipients,
    /// A transfer of this many caps to this account, shown before it is made.
    Confirm(u32, i64),
    /// The player's faction's treasury (§26.135).
    Faction,
    /// The player's property (§26.290).
    Property,
    /// The houses for sale.
    ForSale,
    /// One of the player's houses, by its number.
    Home(u16),
    /// Its sale, asked once more.
    Sell(u16),
    /// Its guests, this page of them.
    Guests(u16, u16),
    /// The players it may invite, this page of them.
    Invite(u16, u16),
}

impl At {
    /// The page before this one.
    pub(crate) fn before(self) -> At {
        match self {
            At::Amount(m) => At::Pick(m),
            At::Pick(Move::Transfer(_)) => At::Recipients,
            At::Pick(Move::FactionIn | Move::FactionOut) => At::Faction,
            At::Pick(Move::HomeIn(i)) | At::Sell(i) | At::Guests(i, _) => At::Home(i),
            At::Confirm(to, _) => At::Pick(Move::Transfer(to)),
            At::ForSale | At::Home(_) => At::Property,
            At::Invite(i, _) => At::Guests(i, 0),
            At::Main | At::Pick(Move::Deposit | Move::Withdraw) | At::Statement | At::Recipients | At::Faction | At::Property => At::Main,
        }
    }

    /// The player's house this page is of.
    pub(crate) fn home(self) -> Option<u16> {
        match self {
            At::Home(i) | At::Sell(i) | At::Guests(i, _) | At::Invite(i, _) | At::Pick(Move::HomeIn(i)) | At::Amount(Move::HomeIn(i)) => Some(i),
            _ => None,
        }
    }
}

/// A row of a house's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HomeRow {
    PutIn,
    Guests,
    Restore,
    Sell,
    Back,
}

/// A house's page's rows, and whether each can be chosen: `held` the caps the player
/// carries.
pub(crate) fn home_rows(h: &Home, held: i64) -> Vec<(HomeRow, bool)> {
    let mut rows = Vec::new();
    if h.upkeep > 0 {
        rows.push((HomeRow::PutIn, held > 0 && h.account < h.most));
    }
    rows.push((HomeRow::Guests, true));
    if h.hidden > 0 {
        rows.push((HomeRow::Restore, true));
    }
    rows.extend([(HomeRow::Sell, true), (HomeRow::Back, true)]);
    rows
}

/// The names page `p` lists of `all` ([`NAMES`] a page), and whether there are others.
pub(crate) fn names_page<T>(all: &[T], p: u16) -> (&[T], bool) {
    let first = (usize::from(p) * NAMES).min(all.len());
    (&all[first..(first + NAMES).min(all.len())], all.len() > NAMES)
}

/// The page of names after page `p` of `n` names: the first again after the last.
pub(crate) fn names_after(n: usize, p: u16) -> u16 {
    if (usize::from(p) + 1) * NAMES < n { p + 1 } else { 0 }
}

/// A row of the main page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MainRow {
    Deposit,
    Withdraw,
    Transfer,
    Statement,
    /// A banker's: the player's vault.
    Vault,
    /// One of a faction's: its treasury (§26.135).
    Treasury,
    /// A banker's, for one of a faction: its vault.
    FactionVault,
    /// The player's property, on a server with houses (§26.290).
    Property,
    Exit,
}

/// The main page's rows: a banker's has the vault, one of a faction's the faction's, a
/// server's with houses the property.
pub(crate) fn main_rows(banker: bool, faction: bool, property: bool) -> Vec<MainRow> {
    let mut rows = vec![MainRow::Deposit, MainRow::Withdraw, MainRow::Transfer, MainRow::Statement];
    if banker {
        rows.push(MainRow::Vault);
    }
    if faction {
        rows.push(MainRow::Treasury);
        if banker {
            rows.push(MainRow::FactionVault);
        }
    }
    if property {
        rows.push(MainRow::Property);
    }
    rows.push(MainRow::Exit);
    rows
}

/// A banker (module notes): its bank, the bank's name shown, where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::online) struct Banker {
    pub bank: String,
    pub shown: String,
    /// `esp`, `config` or `placed`.
    pub source: &'static str,
}

/// A player's open screen of a server's terminal.
pub(crate) struct Screen {
    pub(crate) at: At,
    pub(crate) page: u32,
    pub(crate) result: String,
    /// The accounts the recipients' page (or a house's guests', or invited) listed, by row.
    pub(crate) recipients: Vec<u32>,
}

/// The server's terminals (module notes), and a player's game's side of none.
#[derive(Default)]
pub struct Terminals {
    /// The terminals' references, as made from the settings and the placed ones at
    /// [`Terminals::made`] (`Banks::rev`).
    pub(crate) refs: Vec<u32>,
    /// Where each came from: `esp` (a plugin's reference of an `NVFBankTerminal` base),
    /// `placed` (`bank place`) or `config` (`[bank] terminals`).
    pub(crate) sources: BTreeMap<u32, &'static str>,
    pub(crate) made: Option<u64>,
    /// What each session was last told: the terminals, and the NPCs of [`Term::Talkers`].
    pub(crate) told: BTreeMap<SessionId, (Vec<u32>, Vec<u32>)>,
    pub(crate) open: BTreeMap<(SessionId, u32), Screen>,
    pub(crate) last: BTreeMap<SessionId, Instant>,
    next_page: u32,
    /// The chat's `/pay` lines heard (`online::chat`), each player's words after `/pay`.
    pub(in crate::online) pays: Vec<(SessionId, String)>,
    /// The number of the next `/pay` (its operation's key).
    pub(crate) pay_serial: u32,
    /// The bankers (module notes), by reference, made with the terminals' list.
    pub(in crate::online) bankers: BTreeMap<u32, Banker>,
    /// The bank's screens asked of a banker: a talk with it, or the chat's `/bank` (the
    /// banker within reach).
    pub(in crate::online) asks: Vec<(SessionId, Option<u32>)>,
    /// The trips between travel points asked (`server::travel_points`, §26.212): who, from
    /// which point, to which.
    pub(in crate::online) travels: Vec<(SessionId, u32, u32)>,
    /// The uses of capture points' terminals heard, for `captures` (§26.293).
    pub(in crate::online) captures: Vec<(SessionId, u32)>,
}

impl Terminals {
    /// A stream started again (`server::retell`): the terminals' list is told again.
    pub(in crate::online) fn tell_again(&mut self, s: SessionId) {
        self.told.remove(&s);
    }

    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, s: SessionId) {
        self.told.remove(&s);
        self.last.remove(&s);
        self.open.retain(|(o, _), _| *o != s);
        self.pays.retain(|(o, _)| *o != s);
        self.asks.retain(|(o, _)| *o != s);
        self.travels.retain(|(o, _, _)| *o != s);
        self.captures.retain(|(o, _)| *o != s);
    }

    /// The server's terminals now.
    pub(in crate::online) fn refs(&self) -> &[u32] {
        &self.refs
    }

    /// Where terminal `r` came from (module notes).
    pub(in crate::online) fn source(&self, r: u32) -> &'static str {
        self.sources.get(&r).copied().unwrap_or("?")
    }

    pub(crate) fn page_number(&mut self) -> u32 {
        self.next_page = self.next_page.wrapping_add(1).max(1);
        self.next_page
    }
}

/// The words a refused operation shows the player, in `l`.
fn refused_text(l: &str, why: &Refused) -> String {
    use fnv_game::online::bank::Refusal;
    match why {
        Refused::Rule(Refusal::Short { wanted, held }) => lang::text(l, "bank.refused-short", &[("wanted", wanted), ("held", held)]),
        Refused::Rule(Refusal::Over { max, .. }) => lang::text(l, "bank.refused-over", &[("max", max)]),
        Refused::Rule(Refusal::BadAmount(n)) => lang::text(l, "bank.refused-amount", &[("amount", n)]),
        Refused::Rule(Refusal::Eaten { amount, fee }) => lang::text(l, "bank.refused-eaten", &[("amount", amount), ("fee", fee)]),
        Refused::Frozen => lang::text(l, "bank.refused-frozen", &[]),
        Refused::ToSelf => lang::text(l, "bank.refused-self", &[]),
        Refused::NoRecipient => lang::text(l, "bank.refused-recipient", &[]),
        other => lang::text(l, "bank.refused", &[("why", other)]),
    }
}

/// What a page shows of the account and the character.
pub(crate) struct Seen {
    pub(crate) name: String,
    pub(crate) bank: String,
    pub(crate) balance: i64,
    pub(crate) held: i64,
    pub(crate) frozen: bool,
    pub(crate) rules: Rules,
    /// A transfer's recipient: its name and balance.
    pub(crate) to: Option<(String, i64)>,
    /// A banker's greeting, over its main page; its main page has the vault's row.
    pub(crate) greeting: Option<String>,
    /// The recipients' page's names (or a house's guests', or invited), by row.
    pub(crate) choices: Vec<String>,
    /// There are other names than those of [`Seen::choices`] ([`NAMES`]).
    pub(crate) more: bool,
    /// What the account may still send today (`None`: no limit).
    pub(crate) left_today: Option<i64>,
    /// The player's faction (§26.135), if it is of one.
    pub(crate) faction: Option<super::factions::Mine>,
    /// The player's property (§26.290), on a server with houses.
    pub(crate) property: Option<Property>,
}

impl Seen {
    /// The player's house `i`.
    pub(crate) fn home(&self, i: u16) -> Option<&Home> {
        self.property.as_ref()?.home(i)
    }

    /// The most this page lets move.
    pub(crate) fn max(&self, m: Move) -> i64 {
        match m {
            Move::Deposit => self.rules.max_deposit(self.held, self.balance),
            Move::Withdraw => self.rules.max_withdraw(self.held, self.balance),
            Move::Transfer(_) => {
                let most = self.rules.max_transfer(self.balance, self.to.as_ref().map_or(0, |t| t.1));
                self.left_today.map_or(most, |l| most.min(l.max(0)))
            }
            Move::FactionIn => self.held.max(0),
            Move::FactionOut => self.faction.as_ref().filter(|f| f.may_take).map_or(0, |f| f.treasury.max(0)),
            Move::HomeIn(i) => self.home(i).map_or(0, |h| self.held.min(h.most - h.account).max(0)),
        }
    }
}

/// Page `n` of terminal `reference` as screen `at` shows it, in language `l`
/// (`server::lang`'s `bank.*` texts).
pub(crate) fn page(at: At, n: u32, reference: u32, s: &Seen, result: &str, statement: &[nvf_store::LedgerRow], l: &str) -> TermPage {
    let t = |key: &str, with: &[(&str, &dyn std::fmt::Display)]| lang::text(l, key, with);
    let mut body = vec![t("bank.account-of", &[("name", &s.name)]), t("bank.balance", &[("balance", &s.balance)]), t("bank.held", &[("held", &s.held)])];
    if let (Some(g), At::Main) = (&s.greeting, at) {
        body.insert(0, g.clone());
    }
    if s.frozen {
        body.push(t("bank.frozen", &[]));
    }
    let open = !s.frozen;
    let back = (t("bank.back", &[]), true);
    let fee = |f: fnv_game::online::bank::Fee, key: &str| (f.basis > 0).then(|| t(key, &[("fee", &f.shown()), ("min", &f.min)]));
    let amounts = |max: i64| -> Vec<(String, bool)> {
        let mut rows: Vec<(String, bool)> = offered(max).into_iter().map(|a| (a.to_string(), true)).collect();
        rows.push((t("bank.all", &[("max", &max)]), max > 0));
        rows.push((t("bank.other", &[]), max > 0));
        rows
    };
    let to_name = s.to.as_ref().map_or_else(String::new, |t| t.0.clone());
    // A house's lines: its name, how its upkeep stands, its account (§26.290).
    let home_lines = |h: &Home| -> Vec<String> {
        let mut lines = vec![t("property.house", &[("name", &h.title)]), t(if h.behind { "property.unpaid" } else { "property.paid" }, &[("days", &h.days)])];
        if h.upkeep > 0 {
            lines.push(t("property.upkeep", &[("upkeep", &h.upkeep), ("days", &s.property.as_ref().map_or(0, |p| p.period))]));
            lines.push(t("property.account", &[("caps", &h.account), ("max", &h.most)]));
        }
        lines
    };
    let or = |key: &str| if result.is_empty() { t(key, &[]) } else { result.to_string() };
    let (rows, note, amount, result) = match at {
        At::Main => (
            main_rows(s.greeting.is_some(), s.faction.is_some(), s.property.is_some())
                .into_iter()
                .map(|r| match r {
                    MainRow::Deposit => (t("bank.menu-deposit", &[]), open && s.held > 0),
                    MainRow::Withdraw => (t("bank.menu-withdraw", &[]), open && s.balance > 0),
                    MainRow::Transfer => (t("bank.menu-transfer", &[]), open && s.balance > 0),
                    MainRow::Statement => (t("bank.menu-statement", &[]), true),
                    MainRow::Vault => (t("bank.menu-vault", &[]), true),
                    MainRow::Treasury => (t("bank.menu-faction", &[]), true),
                    MainRow::FactionVault => (t("bank.menu-faction-vault", &[]), true),
                    MainRow::Property => (t("property.menu", &[]), true),
                    MainRow::Exit => (t("bank.menu-exit", &[]), true),
                })
                .collect(),
            Vec::new(),
            None,
            result.to_string(),
        ),
        At::Faction => {
            let f = s.faction.as_ref();
            let may = f.is_some_and(|f| f.may_take);
            if let Some(f) = f {
                body.push(t("bank.faction-of", &[("name", &f.name), ("rank", &super::factions::rank_name(f.rank))]));
                body.push(t("bank.faction-treasury", &[("caps", &f.treasury)]));
                if !may {
                    body.push(t("bank.faction-no-take", &[]));
                }
            }
            // Over the rows, not as the page's note: a note stands in the rows' place.
            if let Some(f) = f {
                body.push(t(if f.ledger.is_empty() { "bank.faction-ledger-none" } else { "bank.faction-ledger-head" }, &[]));
                body.extend(f.ledger.iter().take(FACTION_LINES).cloned());
            }
            let rows = vec![(t("bank.faction-put", &[]), f.is_some() && s.held > 0), (t("bank.faction-take", &[]), may && f.is_some_and(|f| f.treasury > 0)), back];
            (rows, Vec::new(), None, or(if f.is_some() { "bank.faction-ask" } else { "bank.faction-none" }))
        }
        At::Property => {
            let p = s.property.clone().unwrap_or_default();
            if p.homes.is_empty() {
                body.push(t("property.none", &[]));
            }
            let mut rows: Vec<(String, bool)> = p.homes.iter().map(|h| (h.title.clone(), true)).collect();
            rows.push((t("property.for-sale", &[]), true));
            rows.push((t("property.claim", &[("count", &p.waiting)]), p.waiting > 0));
            rows.push(back);
            (rows, Vec::new(), None, or("property.ask"))
        }
        At::ForSale => {
            let p = s.property.clone().unwrap_or_default();
            let mut note = vec![t("property.for-sale-head", &[])];
            for o in &p.for_sale {
                let name = if o.count > 1 { format!("{} x{}", o.title, o.count) } else { o.title.clone() };
                note.push(t("property.for-sale-line", &[("name", &name), ("price", &o.price), ("upkeep", &o.upkeep), ("days", &p.period)]));
            }
            if p.for_sale.is_empty() {
                note = vec![t("property.for-sale-none", &[])];
            }
            note.push(t("property.buy-hint", &[]));
            (Vec::new(), note, None, or("bank.statement-back"))
        }
        At::Home(i) => {
            let rows = s.home(i).map_or_else(Vec::new, |h| {
                body.extend(home_lines(h));
                home_rows(h, s.held)
                    .into_iter()
                    .map(|(r, on)| {
                        let text = match r {
                            HomeRow::PutIn => t("property.menu-put", &[]),
                            HomeRow::Guests => t("property.menu-guests", &[("count", &h.guests.len())]),
                            HomeRow::Restore => t("property.menu-restore", &[("count", &h.hidden)]),
                            HomeRow::Sell => t("property.menu-sell", &[]),
                            HomeRow::Back => t("bank.back", &[]),
                        };
                        (text, on)
                    })
                    .collect()
            });
            (rows, Vec::new(), None, or("property.ask-house"))
        }
        At::Sell(i) => {
            if let Some(h) = s.home(i) {
                body.push(t("property.house", &[("name", &h.title)]));
                body.push(t("property.sell-get", &[("caps", &(h.refund + h.account))]));
                if h.account > 0 {
                    body.push(t("property.sell-account", &[("caps", &h.account)]));
                }
                body.push(t("property.sell-things", &[("days", &s.property.as_ref().map_or(0, |p| p.lost_days))]));
                body.push(t("property.sell-built", &[]));
            }
            (vec![(t("property.sell-yes", &[]), open), back], Vec::new(), None, or("property.sell-ask"))
        }
        At::Guests(..) | At::Invite(..) => {
            let guests = matches!(at, At::Guests(..));
            if let Some(h) = at.home().and_then(|i| s.home(i)) {
                body.push(t("property.house", &[("name", &h.title)]));
            }
            body.push(t("property.guests-hint", &[]));
            let mut rows: Vec<(String, bool)> = s.choices.iter().map(|c| (c.clone(), true)).collect();
            let ask = match (guests, rows.is_empty()) {
                (true, true) => "property.guests-none",
                (true, false) => "property.guests-ask",
                (false, true) => "property.invite-none",
                (false, false) => "property.invite-ask",
            };
            if s.more {
                rows.push((t("property.more", &[]), true));
            }
            if guests {
                rows.push((t("property.menu-invite", &[]), true));
            }
            rows.push(back);
            (rows, Vec::new(), None, or(ask))
        }
        At::Pick(m) => {
            let ask = match m {
                Move::Deposit => {
                    body.extend(fee(s.rules.deposit_fee, "bank.deposit-fee"));
                    "bank.ask-deposit"
                }
                Move::Withdraw => {
                    body.extend(fee(s.rules.withdraw_fee, "bank.withdraw-fee"));
                    "bank.ask-withdraw"
                }
                Move::Transfer(_) => {
                    body.push(t("bank.transfer-to", &[("name", &to_name)]));
                    body.extend(fee(s.rules.transfer_fee, "bank.transfer-fee"));
                    body.extend(s.left_today.map(|left| t("bank.left-today", &[("left", &left.max(0))])));
                    "bank.ask-transfer"
                }
                Move::FactionIn | Move::FactionOut => {
                    if let Some(f) = &s.faction {
                        body.push(t("bank.faction-of", &[("name", &f.name), ("rank", &super::factions::rank_name(f.rank))]));
                        body.push(t("bank.faction-treasury", &[("caps", &f.treasury)]));
                    }
                    if m == Move::FactionIn {
                        "bank.ask-faction-in"
                    } else {
                        "bank.ask-faction-out"
                    }
                }
                Move::HomeIn(i) => {
                    body.extend(s.home(i).map(home_lines).unwrap_or_default());
                    "property.ask-put"
                }
            };
            let mut rows = amounts(s.max(m));
            rows.push(back);
            (rows, Vec::new(), None, or(ask))
        }
        At::Statement => {
            let kind = |k: &str| lang::find(l, &format!("bank.kind.{k}"), &[]).unwrap_or_else(|| k.to_string());
            let mut note: Vec<String> = statement.iter().take(STATEMENT).map(|r| t("bank.statement-line", &[("delta", &format!("{:>+8}", r.delta)), ("kind", &format!("{:<8}", kind(&r.kind))), ("balance", &r.balance_after)])).collect();
            if note.is_empty() {
                note.push(t("bank.statement-none", &[]));
            }
            note.insert(0, t("bank.statement-head", &[("n", &STATEMENT)]));
            (Vec::new(), note, None, or("bank.statement-back"))
        }
        At::Amount(m) => {
            let max = u32::try_from(s.max(m).max(0)).unwrap_or(u32::MAX);
            let key = match m {
                Move::Deposit => "bank.amount-deposit",
                Move::Withdraw => "bank.amount-withdraw",
                Move::Transfer(_) => {
                    body.push(t("bank.transfer-to", &[("name", &to_name)]));
                    "bank.amount-transfer"
                }
                Move::FactionIn => "bank.amount-faction-in",
                Move::FactionOut => "bank.amount-faction-out",
                Move::HomeIn(_) => "property.amount-put",
            };
            let prompt = t(key, &[("max", &max)]);
            (Vec::new(), Vec::new(), Some((1, max, 0)), if result.is_empty() { prompt } else { format!("{result} {prompt}") })
        }
        At::Recipients => {
            let mut rows: Vec<(String, bool)> = s.choices.iter().map(|c| (c.clone(), true)).collect();
            let note = if rows.is_empty() { vec![t("bank.no-recipients", &[])] } else { Vec::new() };
            rows.push(back);
            (rows, note, None, or("bank.ask-recipient"))
        }
        At::Confirm(_, amount) => {
            let quote = s.rules.transfer(amount, s.balance, s.to.as_ref().map_or(0, |t| t.1));
            let (fee, total) = quote.map_or((0, amount), |q| (q.fee, q.debit));
            body.push(t("bank.confirm-send", &[("amount", &amount), ("name", &to_name)]));
            body.push(t("bank.confirm-fee", &[("fee", &fee), ("total", &total)]));
            (vec![(t("bank.confirm", &[]), open), back], Vec::new(), None, or("bank.confirm-ask"))
        }
    };
    TermPage { reference, page: n, header: vec![s.bank.clone()], body, rows, result, note, amount }
}

/// A transfer asked by a player (a terminal's confirmed page or the chat's `/pay`).
pub(crate) struct Send<'a> {
    pub(crate) id: SessionId,
    pub(crate) who: &'a str,
    pub(crate) account: u32,
    pub(crate) to: u32,
    pub(crate) amount: i64,
    pub(crate) key: Key,
    pub(crate) frozen: bool,
}

/// Why a transfer is not made before its operation: the daily limit (what is left).
pub(crate) enum Before {
    Refused(Refused),
    Limit(i64),
}

impl Before {
    pub(crate) fn text(&self, l: &str) -> String {
        match self {
            Before::Refused(r) => refused_text(l, r),
            Before::Limit(left) => lang::text(l, "bank.refused-limit", &[("left", &(*left).max(0))]),
        }
    }
}

/// Make a transfer (module notes): the checks only the bank knows (its recipient, the daily
/// limit), the operation, then its notes and alerts. `reply` makes the sender's answer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn transfer(
    s: Send<'_>,
    settings: &bank::Settings,
    chars: &mut crate::online::ServerCharacters,
    persist: &mut crate::online::PersistenceQueue,
    world: &mut fnv_sim::World<'_>,
    actors: BTreeMap<SessionId, Option<FormId>>,
    to_session: Option<(SessionId, String)>,
    reply: impl FnOnce(&Done) -> Option<Vec<u8>>,
) -> Result<Done, Before> {
    let banks = &mut chars.characters.banks;
    if s.to == s.account {
        return Err(Before::Refused(Refused::ToSelf));
    }
    if !banks.known(s.to) || banks.frozen(s.to) {
        return Err(Before::Refused(Refused::NoRecipient));
    }
    if settings.daily_limit > 0 {
        let (sent, _) = banks.sent_within(s.account, 86_400);
        if sent + s.amount > settings.daily_limit {
            return Err(Before::Limit(settings.daily_limit - sent));
        }
    }
    let (from_name, to_name) = (banks.name_of(s.account), banks.name_of(s.to));
    let ask = Ask { kind: Kind::Transfer(s.to), amount: s.amount, account: s.account, player: Some(s.id), who: s.who.to_string(), other: format!("#{} {to_name}", s.to), key: Some(s.key), frozen: s.frozen, from_name: format!("#{} {from_name}", s.account) };
    let also = |d: &Done| -> Vec<(SessionId, Vec<u8>)> {
        let Some((to, l)) = to_session else { return Vec::new() };
        let balance = d.lines.iter().find(|x| x.kind == bank::RECEIVED).map_or(0, |x| x.balance_after);
        vec![(to, repl::pack_notice(&lang::text(&l, "bank.received", &[("name", &from_name), ("amount", &d.quote.credit), ("balance", &balance)])))]
    };
    let mut live = Live { world, kept: &mut chars.characters, actors };
    let done = bank::bank_op_also(&mut persist.ops, &mut live, &settings.rules, ask, reply, also).map_err(Before::Refused)?;
    let banks = &mut chars.characters.banks;
    banks.noted(&done.lines);
    info!("bank: {} sent {} caps to {to_name} (fee {}): balance {}", s.who, done.quote.amount, done.quote.fee, done.balance);
    if settings.alert_over > 0 && s.amount >= settings.alert_over {
        warn!("bank: ALERT: {} sent {} caps to {to_name}, at or over alert-over {}", s.who, s.amount, settings.alert_over);
    }
    let (_, n) = banks.sent_within(s.account, 3600);
    if n > bank::ALERTS_PER_HOUR {
        warn!("bank: ALERT: {} made {n} transfers in the last hour (more than {})", s.who, bank::ALERTS_PER_HOUR);
    }
    Ok(done)
}

/// The banker's greeting in language `l` (module notes): the bank's own line
/// (`[bank.greetings] <bank> = "..."` in a language's file), else the default
/// (`bank.greeting`); `{player}` and `{bank}` filled in.
pub(crate) fn greeting(l: &str, bank: &str, shown: &str, player: &str) -> String {
    let with: [(&str, &dyn std::fmt::Display); 2] = [("player", &player), ("bank", &shown)];
    lang::find(l, &format!("bank.greetings.{bank}"), &with).or_else(|| lang::find(l, &format!("bank.greetings.{}", bank.to_ascii_lowercase()), &with)).unwrap_or_else(|| lang::text(l, "bank.greeting", &with))
}
