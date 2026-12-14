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
//! Log: `terminals: ...`, the transfers' `bank: ...`.

use super::lang;
use super::server::bank::{self, Ask, Done, Kind, Refused};
use super::server::ops::{Holder, Holdings, Key, Live};
use super::OnlineState;
use bevy::prelude::*;
use fnv_game::online::bank::{offered, Rules, CAPS};
use fnv_sim::FormId;
use nvf_net::repl::{self, Term, TermPage};
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// A command sooner than this after the player's last is not taken (the page again)
/// [design: a person does not choose ten rows a second].
pub(in crate::online) const GAP: Duration = Duration::from_millis(120);

/// Statement lines on its page.
const STATEMENT: usize = 10;
/// Ins and outs of a faction's treasury on its page, over the rows.
const FACTION_LINES: usize = 5;

/// Recipients a transfer's page lists at most [design: a terminal's screen of rows].
const RECIPIENTS: usize = 10;

/// Where caps go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Deposit,
    Withdraw,
    /// To this account.
    Transfer(u32),
    /// Into the player's faction's treasury (§26.135).
    FactionIn,
    /// Out of it.
    FactionOut,
}

/// Which of the bank's pages a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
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
}

/// A row of the main page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainRow {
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
    Exit,
}

/// The main page's rows: a banker's has the vault, one of a faction's the faction's.
fn main_rows(banker: bool, faction: bool) -> Vec<MainRow> {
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

/// Why a player cannot use banker `b` now (its text's key, `server::lang`), if it cannot
/// (module notes): the player's and the banker's spots, whether the banker stands in the
/// world, is dead, fights.
pub(in crate::online) fn banker_refusal(player: Option<super::server::checks::Spot>, banker: Option<super::server::checks::Spot>, stands: bool, dead: bool, fighting: bool) -> Option<&'static str> {
    if !stands {
        return Some("bank.banker-gone");
    }
    if dead {
        return Some("bank.banker-dead");
    }
    if fighting {
        return Some("bank.banker-busy");
    }
    super::server::checks::within(player, banker, fnv_game::remote_talk::REACH as f32).err().map(|_| "bank.banker-far")
}

/// A player's open screen of a server's terminal.
struct Screen {
    at: At,
    page: u32,
    result: String,
    /// The accounts the recipients' page listed, by row.
    recipients: Vec<u32>,
}

/// The server's terminals (module notes), and a player's game's side of none.
#[derive(Default)]
pub struct Terminals {
    /// The terminals' references, as made from the settings and the placed ones at
    /// [`Terminals::made`] (`Banks::rev`).
    refs: Vec<u32>,
    /// Where each came from: `esp` (a plugin's reference of an `NVFBankTerminal` base),
    /// `placed` (`bank place`) or `config` (`[bank] terminals`).
    sources: BTreeMap<u32, &'static str>,
    made: Option<u64>,
    /// What each session was last told.
    told: BTreeMap<SessionId, Vec<u32>>,
    open: BTreeMap<(SessionId, u32), Screen>,
    last: BTreeMap<SessionId, Instant>,
    next_page: u32,
    /// The chat's `/pay` lines heard (`online::chat`), each player's words after `/pay`.
    pub(in crate::online) pays: Vec<(SessionId, String)>,
    /// The number of the next `/pay` (its operation's key).
    pay_serial: u32,
    /// The bankers (module notes), by reference, made with the terminals' list.
    pub(in crate::online) bankers: BTreeMap<u32, Banker>,
    /// The bank's screens asked of a banker: a talk with it, or the chat's `/bank` (the
    /// banker within reach).
    pub(in crate::online) asks: Vec<(SessionId, Option<u32>)>,
}

impl Terminals {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, s: SessionId) {
        self.told.remove(&s);
        self.last.remove(&s);
        self.open.retain(|(o, _), _| *o != s);
        self.pays.retain(|(o, _)| *o != s);
        self.asks.retain(|(o, _)| *o != s);
    }

    /// The server's terminals now.
    pub(in crate::online) fn refs(&self) -> &[u32] {
        &self.refs
    }

    /// Where terminal `r` came from (module notes).
    pub(in crate::online) fn source(&self, r: u32) -> &'static str {
        self.sources.get(&r).copied().unwrap_or("?")
    }

    fn page_number(&mut self) -> u32 {
        self.next_page = self.next_page.wrapping_add(1).max(1);
        self.next_page
    }
}

/// A reference a setting names: a FormID in hex (`0x` or eight digits) or an Editor ID.
pub(in crate::online) fn reference_named(game: &fnv_game::Game<'_>, name: &str) -> Option<u32> {
    let hex = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")).or((name.len() == 8).then_some(name));
    if let Some(id) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
        return Some(id);
    }
    game.data.by_edid(name).map(|f| f.0)
}

/// Whether reference `r` stands in the world (there, not deleted, enabled).
fn stands(world: &fnv_sim::World<'_>, r: u32) -> bool {
    match world.peek(FormId(r)) {
        Some(s) => !s.deleted() && s.enabled(),
        None => world.placed.get(FormId(r)).is_some(),
    }
}

/// Why `actor` cannot use terminal `r` now, if it cannot (module notes): its text's key
/// (`server::lang`).
fn out_of_reach(world: &fnv_sim::World<'_>, actor: FormId, r: u32) -> Option<&'static str> {
    use super::server::checks::spot_of;
    if !stands(world, r) {
        return Some("bank.not-working");
    }
    let (Some((sa, pa)), Some((st, pt))) = (spot_of(world, actor), spot_of(world, FormId(r))) else { return Some("bank.too-far") };
    let d2: f64 = (0..3).map(|i| f64::from(pa[i] - pt[i]).powi(2)).sum();
    (sa != st || d2 > fnv_game::remote_talk::REACH.powi(2)).then_some("bank.too-far")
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
struct Seen {
    name: String,
    bank: String,
    balance: i64,
    held: i64,
    frozen: bool,
    rules: Rules,
    /// A transfer's recipient: its name and balance.
    to: Option<(String, i64)>,
    /// A banker's greeting, over its main page; its main page has the vault's row.
    greeting: Option<String>,
    /// The recipients' page's names, by row.
    choices: Vec<String>,
    /// What the account may still send today (`None`: no limit).
    left_today: Option<i64>,
    /// The player's faction (§26.135), if it is of one.
    faction: Option<super::factions::Mine>,
}

impl Seen {
    /// The most this page lets move.
    fn max(&self, m: Move) -> i64 {
        match m {
            Move::Deposit => self.rules.max_deposit(self.held, self.balance),
            Move::Withdraw => self.rules.max_withdraw(self.held, self.balance),
            Move::Transfer(_) => {
                let most = self.rules.max_transfer(self.balance, self.to.as_ref().map_or(0, |t| t.1));
                self.left_today.map_or(most, |l| most.min(l.max(0)))
            }
            Move::FactionIn => self.held.max(0),
            Move::FactionOut => self.faction.as_ref().filter(|f| f.may_take).map_or(0, |f| f.treasury.max(0)),
        }
    }
}

/// Page `n` of terminal `reference` as screen `at` shows it, in language `l`
/// (`server::lang`'s `bank.*` texts).
fn page(at: At, n: u32, reference: u32, s: &Seen, result: &str, statement: &[nvf_store::LedgerRow], l: &str) -> TermPage {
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
    let or = |key: &str| if result.is_empty() { t(key, &[]) } else { result.to_string() };
    let (rows, note, amount, result) = match at {
        At::Main => (
            main_rows(s.greeting.is_some(), s.faction.is_some())
                .into_iter()
                .map(|r| match r {
                    MainRow::Deposit => (t("bank.menu-deposit", &[]), open && s.held > 0),
                    MainRow::Withdraw => (t("bank.menu-withdraw", &[]), open && s.balance > 0),
                    MainRow::Transfer => (t("bank.menu-transfer", &[]), open && s.balance > 0),
                    MainRow::Statement => (t("bank.menu-statement", &[]), true),
                    MainRow::Vault => (t("bank.menu-vault", &[]), true),
                    MainRow::Treasury => (t("bank.menu-faction", &[]), true),
                    MainRow::FactionVault => (t("bank.menu-faction-vault", &[]), true),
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

/// The page that closes the player's screen (page 0).
fn closing(reference: u32) -> TermPage {
    TermPage { reference, page: 0, ..Default::default() }
}

/// What a command asks.
enum Asked {
    Open,
    Row(u16),
    Amount(u32),
}

/// A transfer asked by a player (a terminal's confirmed page or the chat's `/pay`).
struct Send<'a> {
    id: SessionId,
    who: &'a str,
    account: u32,
    to: u32,
    amount: i64,
    key: Key,
    frozen: bool,
}

/// Why a transfer is not made before its operation: the daily limit (what is left).
enum Before {
    Refused(Refused),
    Limit(i64),
}

impl Before {
    fn text(&self, l: &str) -> String {
        match self {
            Before::Refused(r) => refused_text(l, r),
            Before::Limit(left) => lang::text(l, "bank.refused-limit", &[("left", &(*left).max(0))]),
        }
    }
}

/// The session of the player whose character has `account`, when on the server.
fn session_of(chars: &crate::online::ServerCharacters, sessions: &crate::online::Sessions, account: u32) -> Option<SessionId> {
    sessions.iter().filter(|e| e.closing.is_none()).map(|e| e.id).find(|s| chars.characters.public_of(*s) == Some(account))
}

/// Make a transfer (module notes): the checks only the bank knows (its recipient, the daily
/// limit), the operation, then its notes and alerts. `reply` makes the sender's answer.
#[allow(clippy::too_many_arguments)]
fn transfer(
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

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn terminals_server(
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut progress: Option<ResMut<nvf_play::online::progress::OnlineProgress>>,
    mut factions: ResMut<super::factions::Factions>,
) {
    let online_state = &mut *online_state;
    let factions = &mut *factions;
    let chars = &mut *chars;
    let persist = &mut *persist;
    let heard = std::mem::take(&mut online_state.repl.term_in);
    if online_state.link.as_ref().is_none_or(|l| !l.is_host()) {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    let rt = script.as_deref().and_then(|s| s.rt.as_ref());
    let settings = bank::settings();
    let t = &mut online_state.terminals;
    // The list, made again when the placed ones changed (and once the game is there).
    let banks = &chars.characters.banks;
    if let (true, Some(rt)) = (t.made != Some(banks.rev), rt) {
        let mut sources: BTreeMap<u32, &'static str> = BTreeMap::new();
        // A plugin's: every reference of a terminal whose Editor ID starts with
        // `NVFBankTerminal` (`bank::ESP_TERMINAL`), by Editor ID, never by FormID.
        let prefix = bank::ESP_TERMINAL.to_ascii_lowercase();
        let bases: std::collections::BTreeSet<FormId> = rt.game.data.edids.iter().filter(|(e, id)| e.starts_with(&prefix) && sim.forms.sig(**id) == Some(*b"TERM")).map(|(_, id)| *id).collect();
        if !bases.is_empty() {
            for (r, p) in &sim.world.placed.refs {
                if bases.contains(&p.base) {
                    sources.insert(r.0, "esp");
                }
            }
        }
        for name in &settings.terminals {
            match reference_named(&rt.game, name) {
                Some(r) => {
                    sources.entry(r).or_insert("config");
                }
                None => warn!("terminals: [bank] terminals names {name:?}, no reference of the load order"),
            }
        }
        for r in &banks.placed {
            sources.insert(*r, "placed");
        }
        let refs: Vec<u32> = sources.keys().copied().collect();
        let count = |what: &str| sources.values().filter(|s| **s == what).count();
        info!(
            "terminals: the bank's terminals: {} ({} of plugins' {} bases, {} placed, {} of [bank] terminals)",
            if refs.is_empty() { "none (bank place, [bank] terminals, or a plugin's NVFBankTerminal)".into() } else { refs.iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(", ") },
            count("esp"),
            bases.len(),
            count("placed"),
            count("config")
        );
        t.sources = sources;
        t.refs = refs;
        t.made = Some(banks.rev);
        let (bankers, cell_vaults) = make_bankers(&sim.world, rt, banks, &settings);
        info!(
            "terminals: the bankers: {} ({} of plugins, {} of [bank] bankers, {} by bank banker); vaults of their cells: {}",
            if bankers.is_empty() { "none (an NPC whose Editor ID starts with NVFBanker, [bank] bankers, bank banker)".into() } else { bankers.iter().map(|(r, b)| format!("{r:08X} at {} ({})", b.bank, b.shown)).collect::<Vec<_>>().join(", ") },
            bankers.values().filter(|b| b.source == "esp").count(),
            bankers.values().filter(|b| b.source == "config").count(),
            bankers.values().filter(|b| b.source == "placed").count(),
            if cell_vaults.is_empty() { "none".into() } else { cell_vaults.iter().map(|(r, b)| format!("{r:08X} {b}")).collect::<Vec<_>>().join(", ") },
        );
        t.bankers = bankers;
        chars.characters.banks.cell_vaults = cell_vaults;
        if let Some(p) = progress.as_deref_mut() {
            p.bankers = t.bankers.keys().copied().collect();
        }
    }
    // A talk with a banker: the bank's screen instead (`nvf_play::online::progress`).
    if let Some(p) = progress.as_deref_mut() {
        for (slot, banker) in std::mem::take(&mut p.banker_talks) {
            if let Some(e) = sessions.iter().find(|e| e.id.slot() == slot && e.closing.is_none()) {
                t.asks.push((e.id, Some(banker)));
            }
        }
    }
    let link = online_state.link.as_ref().expect("hosting");
    // The bankers are told with the terminals: a player's game offers a talk with one
    // though the actor has nothing to say to a guest (no service of its own, or its
    // quest not running on this server: `server-quests = 'own'`), and opens its screen
    // (`nvf_play::activate::server_talkers`; the owner's test of 2026-12-12).
    let screens: Vec<u32> = t.refs.iter().copied().chain(t.bankers.keys().copied()).collect();
    for e in sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()) {
        if online_state.peers.of(e.id).is_none() || t.told.get(&e.id) == Some(&screens) {
            continue;
        }
        link.send_to(e.id, repl::pack_term(&Term::Remote { references: screens.clone() }));
        t.told.insert(e.id, screens.clone());
    }
    let langs = &online_state.langs;
    let lang_of = |s: SessionId| langs.get(&s).map_or(lang::ENGLISH, String::as_str).to_string();
    let actors = Live::actors_of(&online_state.peers, &sessions);
    let now = Instant::now();
    // The chat's `/pay <name> <caps>` (module notes).
    for (id, words) in std::mem::take(&mut t.pays) {
        let l = lang_of(id);
        let who = sessions.name(id).unwrap_or("?").to_string();
        let tell = |text: String| {
            link.send_to(id, repl::pack_notice(&text));
        };
        let (Some(actor), Some(account), true) = (online_state.peers.stand_in(id), chars.characters.public_of(id), sessions.live(id)) else { continue };
        let mut parts: Vec<&str> = words.split_whitespace().collect();
        let amount = parts.pop().and_then(|a| a.parse::<i64>().ok());
        let name = parts.join(" ");
        let (Some(amount), false) = (amount, name.is_empty()) else {
            // Its usage in the asker's chat, not a notice (§26.138).
            super::chat::help(link, id, &lang::text(&l, "bank.pay-usage", &[]));
            continue;
        };
        if !chars.characters.banks.loaded {
            tell(lang::text(&l, "bank.closed", &[]));
            continue;
        }
        if !settings.pay_anywhere && t.refs.iter().all(|r| out_of_reach(&sim.world, actor, *r).is_some()) {
            info!("terminals: {who}'s /pay {words}: no bank terminal within reach");
            tell(lang::text(&l, "bank.pay-terminal", &[]));
            continue;
        }
        if settings.rules.no_combat && rt.is_some_and(|rt| rt.game.awareness.hunted(actor)) {
            tell(lang::text(&l, "bank.combat", &[]));
            continue;
        }
        // A player on the server by its name, else a kept character's.
        let low = name.to_lowercase();
        let on = online_state.peers.slots().filter(|(_, p)| p.name.to_lowercase() == low).find_map(|(slot, _)| sessions.iter().find(|e| e.id.slot() == slot && e.closing.is_none()).and_then(|e| chars.characters.public_of(e.id)));
        let Some(to) = on.or_else(|| chars.characters.banks.account_named(&name)) else {
            tell(lang::text(&l, "bank.refused-recipient", &[]));
            continue;
        };
        t.pay_serial = t.pay_serial.wrapping_add(1);
        let key = Key { session: id, kind: "pay", serial: t.pay_serial };
        let frozen = chars.characters.banks.frozen(account);
        let to_session = session_of(chars, &sessions, to).map(|s| (s, lang_of(s)));
        let to_name = chars.characters.banks.name_of(to);
        let reply = |d: &Done| Some(repl::pack_notice(&lang::text(&l, "bank.paid", &[("amount", &d.quote.amount), ("name", &to_name), ("fee", &d.quote.fee), ("balance", &d.balance)])));
        let ask = Send { id, who: &who, account, to, amount, key, frozen };
        if let Err(why) = transfer(ask, &settings, chars, persist, &mut sim.world, actors.clone(), to_session, reply) {
            info!("terminals: {who}'s /pay {words} refused: {}", match &why {
                Before::Refused(r) => r.to_string(),
                Before::Limit(left) => format!("over the daily limit ({left} left)"),
            });
            tell(why.text(&l));
        }
    }
    // A banker's screen asked (a talk, `/bank`): checked, then opened on the player's game.
    for (id, banker) in std::mem::take(&mut t.asks) {
        let l = lang_of(id);
        let who = sessions.name(id).unwrap_or("?").to_string();
        let tell = |text: String| {
            link.send_to(id, repl::pack_notice(&text));
        };
        let (Some(actor), true) = (online_state.peers.stand_in(id), sessions.live(id)) else { continue };
        let player = super::server::checks::spot_of(&sim.world, actor);
        // `/bank`: the nearest banker within reach.
        let banker = banker.or_else(|| {
            t.bankers.keys().copied().filter_map(|b| Some((b, super::server::checks::within(player, super::server::checks::spot_of(&sim.world, FormId(b)), fnv_game::remote_talk::REACH as f32).ok()?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(b, _)| b)
        });
        let Some(banker) = banker.filter(|b| t.bankers.contains_key(b)) else {
            info!("terminals: {who} asked for the bank: no banker within reach");
            tell(lang::text(&l, "bank.no-banker", &[]));
            continue;
        };
        if let Some(why) = banker_check(&sim.world, rt, actor, banker) {
            info!("terminals: {who} at the banker {banker:08X}: {why}");
            tell(lang::text(&l, why, &[]));
            continue;
        }
        if settings.rules.no_combat && rt.is_some_and(|rt| rt.game.awareness.hunted(actor)) {
            tell(lang::text(&l, "bank.combat", &[]));
            continue;
        }
        info!("terminals: {who} talks to the banker {banker:08X} ({}): its screen", t.bankers[&banker].bank);
        link.send_to(id, repl::pack_term(&Term::Show { reference: banker }));
    }
    for (id, m) in heard {
        let (reference, page_no, asked, serial) = match m {
            Term::Open { reference } => (reference, None, Asked::Open, 0),
            Term::Choose { reference, page, row, serial } => (reference, Some(page), Asked::Row(row), serial),
            Term::Amount { reference, page, value, serial } => (reference, Some(page), Asked::Amount(value), serial),
            Term::Close { reference } => {
                t.open.remove(&(id, reference));
                continue;
            }
            Term::Remote { .. } | Term::Page(_) | Term::Show { .. } | Term::OpenContainer { .. } => continue,
        };
        let who = sessions.name(id).unwrap_or("?").to_string();
        let l = lang_of(id);
        let l = l.as_str();
        let send = |p: TermPage| {
            link.send_to(id, repl::pack_term(&Term::Page(p)));
        };
        // A command heard before (its copy, §26.46): answered as the first, not made again;
        // one not yet kept is answered once it is.
        let key = Key { session: id, kind: "bank", serial };
        if let Some(e) = (serial != 0).then(|| persist.ops.seen(&key)).flatten() {
            info!("terminals: {who}'s bank #{serial} heard again: {:?}, not made again", e.state);
            // Not kept yet: its answer goes once it is; refused: answered then.
            if let (super::server::ops::State::Saved, Some(b)) = (&e.state, &e.reply) {
                link.send_to(id, b.clone());
            }
            continue;
        }
        let banker = t.bankers.get(&reference).cloned();
        if !t.refs.contains(&reference) && banker.is_none() {
            info!("terminals: {who} asked {reference:08X}, not one of the server's terminals");
            send(closing(reference));
            continue;
        }
        let actor = online_state.peers.stand_in(id);
        let account = chars.characters.public_of(id);
        let (Some(actor), Some(account), true) = (actor, account, sessions.live(id)) else {
            send(closing(reference));
            continue;
        };
        // The players on the server, for the recipients' page: account and name.
        let online: Vec<(u32, String)> = sessions.iter().filter(|e| e.closing.is_none() && e.id != id).filter_map(|e| chars.characters.public_of(e.id).map(|a| (a, chars.characters.banks.name_of(a)))).collect();
        // The player's faction as this command found it (§26.135).
        let mine = factions.mine(account);
        // What the page shows, read now.
        let seen = |chars: &mut crate::online::ServerCharacters, world: &mut fnv_sim::World<'_>, at: At, screen: &mut Screen| -> Seen {
            let banks = &mut chars.characters.banks;
            let (balance, frozen, name) = (banks.balance(account), banks.frozen(account), banks.name_of(account));
            let to = match at {
                At::Pick(Move::Transfer(to)) | At::Amount(Move::Transfer(to)) | At::Confirm(to, _) => Some((banks.name_of(to), banks.balance(to))),
                _ => None,
            };
            let left_today = (settings.daily_limit > 0).then(|| settings.daily_limit - banks.sent_within(account, 86_400).0);
            let mut choices = Vec::new();
            if at == At::Recipients {
                let mut list: Vec<u32> = online.iter().map(|(a, _)| *a).collect();
                for r in banks.recipients(account) {
                    if !list.contains(&r) && r != account {
                        list.push(r);
                    }
                }
                list.truncate(RECIPIENTS);
                choices = list.iter().map(|a| banks.name_of(*a)).collect();
                screen.recipients = list;
            }
            let mut live = Live { world, kept: &mut chars.characters, actors: actors.clone() };
            let held = live.inventory(Holder::Player(id)).map_or(0, |i| i64::from(i.free_count(FormId(CAPS))));
            let greeting = banker.as_ref().map(|b| greeting(l, &b.bank, &b.shown, &name));
            let bank = banker.as_ref().map_or_else(|| settings.name.clone(), |b| b.shown.clone());
            Seen { name, bank, balance, held, frozen, rules: settings.rules, to, choices, left_today, greeting, faction: mine.clone() }
        };
        let statement = |chars: &crate::online::ServerCharacters| chars.characters.banks.recent(account, STATEMENT);
        let n = t.page_number();
        let screen = t.open.entry((id, reference)).or_insert(Screen { at: At::Main, page: 0, result: String::new(), recipients: Vec::new() });
        let refuse = |screen: &mut Screen, why: &str, chars: &mut crate::online::ServerCharacters, world: &mut fnv_sim::World<'_>| {
            screen.page = n;
            screen.result = why.to_string();
            let s = seen(chars, world, screen.at, screen);
            send(page(screen.at, n, reference, &s, why, &statement(chars), l));
        };
        if !chars.characters.banks.loaded {
            refuse(screen, &lang::text(l, "bank.closed", &[]), chars, &mut sim.world);
            continue;
        }
        let why = match &banker {
            Some(_) => banker_check(&sim.world, rt, actor, reference),
            None => out_of_reach(&sim.world, actor, reference),
        };
        if let Some(why) = why {
            info!("terminals: {who} at {reference:08X}: {why}");
            refuse(screen, &lang::text(l, why, &[]), chars, &mut sim.world);
            continue;
        }
        if t.last.get(&id).is_some_and(|l| now.duration_since(*l) < GAP) {
            refuse(screen, &lang::text(l, "bank.one-at-a-time", &[]), chars, &mut sim.world);
            continue;
        }
        t.last.insert(id, now);
        // A choice on a page the server no longer shows: the page again.
        if page_no.is_some_and(|p| p != screen.page) {
            let r = screen.result.clone();
            refuse(screen, &r, chars, &mut sim.world);
            continue;
        }
        let rules = settings.rules;
        let held_now = seen(chars, &mut sim.world, screen.at, screen);
        // What the choice is: a page to go to, an amount to move, or out.
        let mv: Option<(Move, i64)> = match (asked, screen.at) {
            (Asked::Open, _) => {
                info!("terminals: {who} opens the bank at {reference:08X} (balance {})", held_now.balance);
                screen.at = At::Main;
                screen.result.clear();
                None
            }
            (Asked::Row(repl::TERM_BACK), At::Main) => {
                t.open.remove(&(id, reference));
                send(closing(reference));
                continue;
            }
            (Asked::Row(repl::TERM_BACK), at) => {
                screen.at = match at {
                    At::Amount(m) => At::Pick(m),
                    At::Pick(Move::Transfer(_)) => At::Recipients,
                    At::Pick(Move::FactionIn | Move::FactionOut) => At::Faction,
                    At::Confirm(to, _) => At::Pick(Move::Transfer(to)),
                    _ => At::Main,
                };
                screen.result.clear();
                None
            }
            (Asked::Row(row), At::Main) => {
                screen.result.clear();
                match main_rows(banker.is_some(), mine.is_some()).get(usize::from(row)).copied().unwrap_or(MainRow::Exit) {
                    MainRow::Deposit => screen.at = At::Pick(Move::Deposit),
                    MainRow::Withdraw => screen.at = At::Pick(Move::Withdraw),
                    MainRow::Transfer => screen.at = At::Recipients,
                    MainRow::Statement => screen.at = At::Statement,
                    MainRow::Treasury => screen.at = At::Faction,
                    // A banker's vault, the player's own or its faction's: its bank's vault
                    // container near the banker opens.
                    row @ (MainRow::Vault | MainRow::FactionVault) if banker.is_some() => {
                        let b = banker.as_ref().expect("a banker");
                        let faction = if row == MainRow::FactionVault { mine.as_ref() } else { None };
                        match vault_near(&sim.world, rt, &chars.characters.banks, reference, &b.bank) {
                            Some(c) => {
                                match faction {
                                    Some(f) => {
                                        info!("terminals: {who} opens the vault of the faction {} at {} through the banker {reference:08X}: container {c:08X}", f.name, b.bank);
                                        online_state.stash.faction_vaults.insert((id, c), f.id);
                                    }
                                    None => {
                                        info!("terminals: {who} opens its vault at {} through the banker {reference:08X}: container {c:08X}", b.bank);
                                        online_state.stash.faction_vaults.remove(&(id, c));
                                    }
                                }
                                online_state.stash.by_banker.insert((id, c), reference);
                                t.open.remove(&(id, reference));
                                send(closing(reference));
                                link.send_to(id, repl::pack_term(&Term::OpenContainer { reference: c }));
                                continue;
                            }
                            None => {
                                info!("terminals: {who} asked for its vault at {}: no vault container near the banker {reference:08X}", b.bank);
                                screen.result = lang::text(l, "bank.no-vault", &[]);
                            }
                        }
                    }
                    _ => {
                        t.open.remove(&(id, reference));
                        send(closing(reference));
                        continue;
                    }
                }
                None
            }
            (Asked::Row(row), At::Faction) => {
                screen.result.clear();
                match row {
                    0 => screen.at = At::Pick(Move::FactionIn),
                    1 if mine.as_ref().is_some_and(|f| f.may_take) => screen.at = At::Pick(Move::FactionOut),
                    1 => screen.result = lang::text(l, "bank.faction-no-take", &[]),
                    _ => screen.at = At::Main,
                }
                None
            }
            (Asked::Row(row), At::Recipients) => {
                screen.result.clear();
                screen.at = match screen.recipients.get(usize::from(row)) {
                    Some(to) => At::Pick(Move::Transfer(*to)),
                    None => At::Main,
                };
                None
            }
            (Asked::Row(row), At::Pick(m)) => {
                let max = held_now.max(m);
                let presets = offered(max);
                let row = usize::from(row);
                let chosen = if row < presets.len() {
                    Some(presets[row])
                } else if row == presets.len() {
                    Some(max)
                } else if row == presets.len() + 1 {
                    screen.at = At::Amount(m);
                    screen.result.clear();
                    None
                } else {
                    screen.at = match m {
                        Move::Transfer(_) => At::Recipients,
                        Move::FactionIn | Move::FactionOut => At::Faction,
                        _ => At::Main,
                    };
                    screen.result.clear();
                    None
                };
                match (chosen, m) {
                    // A transfer is shown with its fee before it is made.
                    (Some(a), Move::Transfer(to)) => {
                        screen.at = At::Confirm(to, a);
                        screen.result.clear();
                        None
                    }
                    (Some(a), m) => Some((m, a)),
                    (None, _) => None,
                }
            }
            (Asked::Amount(v), At::Amount(Move::Transfer(to)) | At::Pick(Move::Transfer(to))) => {
                screen.at = At::Confirm(to, i64::from(v));
                screen.result.clear();
                None
            }
            (Asked::Amount(v), At::Amount(m) | At::Pick(m)) => Some((m, i64::from(v))),
            (Asked::Row(0), At::Confirm(to, a)) => Some((Move::Transfer(to), a)),
            (Asked::Row(_), At::Confirm(to, _)) => {
                screen.at = At::Pick(Move::Transfer(to));
                screen.result.clear();
                None
            }
            _ => {
                let r = screen.result.clone();
                refuse(screen, &r, chars, &mut sim.world);
                continue;
            }
        };
        let Some((m, amount)) = mv else {
            let (at, r) = (screen.at, screen.result.clone());
            screen.page = n;
            let s = seen(chars, &mut sim.world, at, screen);
            send(page(at, n, reference, &s, &r, &statement(chars), l));
            continue;
        };
        if settings.rules.no_combat && rt.is_some_and(|rt| rt.game.awareness.hunted(actor)) {
            refuse(screen, &lang::text(l, "bank.combat", &[]), chars, &mut sim.world);
            continue;
        }
        // The faction's treasury (§26.135): the factions' own move, its page again.
        if matches!(m, Move::FactionIn | Move::FactionOut) {
            let put = m == Move::FactionIn;
            let caps = u32::try_from(amount).unwrap_or(0);
            let said = factions.bank_move(chars, persist, &mut sim.world, actors.clone(), id, &who, caps, put);
            info!("terminals: {who} {} {amount} caps {} its faction's treasury at {reference:08X}: {}", if put { "puts" } else { "takes" }, if put { "into" } else { "out of" }, match &said {
                Ok(_) => "done".to_string(),
                Err(why) => format!("refused: {why}"),
            });
            screen.at = if said.is_ok() { At::Faction } else { screen.at };
            screen.page = n;
            screen.result = match said {
                Ok(t) | Err(t) => t,
            };
            let mut s = seen(chars, &mut sim.world, screen.at, screen);
            s.faction = factions.mine(account);
            send(page(screen.at, n, reference, &s, &screen.result, &statement(chars), l));
            continue;
        }
        let base = held_now;
        let result = |d: &Done| -> String {
            let key = match m {
                Move::Deposit => "bank.deposited",
                Move::Withdraw if d.quote.fee > 0 => "bank.withdrew-fee",
                Move::Withdraw => "bank.withdrew",
                Move::Transfer(_) | Move::FactionIn | Move::FactionOut => "bank.sent",
            };
            let to = base.to.as_ref().map_or_else(String::new, |t| t.0.clone());
            lang::text(l, key, &[("credit", &d.quote.credit), ("amount", &d.quote.amount), ("fee", &d.quote.fee), ("balance", &d.balance), ("name", &to)])
        };
        let reply = |d: &Done| {
            let s = Seen { balance: d.balance, held: d.held, name: base.name.clone(), bank: base.bank.clone(), frozen: base.frozen, rules: base.rules, to: None, choices: Vec::new(), left_today: None, greeting: base.greeting.clone(), faction: base.faction.clone() };
            Some(repl::pack_term(&Term::Page(page(At::Main, n, reference, &s, &result(d), &[], l))))
        };
        let outcome = match m {
            Move::Transfer(to) => {
                let to_session = session_of(chars, &sessions, to).map(|s| (s, lang_of(s)));
                let ask = Send { id, who: &who, account, to, amount, key, frozen: base.frozen };
                transfer(ask, &settings, chars, persist, &mut sim.world, actors.clone(), to_session, reply)
            }
            _ => {
                let kind = if m == Move::Deposit { Kind::Deposit } else { Kind::Withdraw };
                let ask = Ask { kind, amount, account, player: Some(id), who: who.clone(), other: format!("{reference:08X}"), key: Some(key), frozen: base.frozen, from_name: String::new() };
                let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: actors.clone() };
                bank::bank_op(&mut persist.ops, &mut live, &rules, ask, reply).inspect(|done| chars.characters.banks.noted(&done.lines)).map_err(Before::Refused)
            }
        };
        let what = match m {
            Move::Deposit => "deposit",
            Move::Withdraw => "withdrawal",
            Move::Transfer(_) | Move::FactionIn | Move::FactionOut => "transfer",
        };
        match outcome {
            Ok(done) => {
                chars.characters.recount(id, CAPS);
                info!("terminals: {who} {} {} at {reference:08X}: balance {}, caps on the character {}", match m { Move::Deposit => "deposits", Move::Withdraw => "withdraws", Move::Transfer(_) | Move::FactionIn | Move::FactionOut => "transfers" }, done.quote.amount, done.balance, done.held);
                screen.at = At::Main;
                screen.page = n;
                screen.result.clear();
            }
            Err(Before::Refused(Refused::Repeat)) => {
                let r = screen.result.clone();
                refuse(screen, &r, chars, &mut sim.world);
            }
            Err(why) => {
                info!("terminals: {who}'s {what} of {amount} refused: {}", match &why {
                    Before::Refused(r) => r.to_string(),
                    Before::Limit(left) => format!("over the daily limit ({left} left)"),
                });
                refuse(screen, &why.text(l), chars, &mut sim.world);
            }
        }
    }
}

/// The banker's greeting in language `l` (module notes): the bank's own line
/// (`[bank.greetings] <bank> = "..."` in a language's file), else the default
/// (`bank.greeting`); `{player}` and `{bank}` filled in.
fn greeting(l: &str, bank: &str, shown: &str, player: &str) -> String {
    let with: [(&str, &dyn std::fmt::Display); 2] = [("player", &player), ("bank", &shown)];
    lang::find(l, &format!("bank.greetings.{bank}"), &with).or_else(|| lang::find(l, &format!("bank.greetings.{}", bank.to_ascii_lowercase()), &with)).unwrap_or_else(|| lang::text(l, "bank.greeting", &with))
}

/// Why `actor` cannot use banker `b` now, if it cannot ([`banker_refusal`]).
fn banker_check(world: &fnv_sim::World<'_>, rt: Option<&nvf_play::script::Runtime>, actor: FormId, b: u32) -> Option<&'static str> {
    use super::server::checks::spot_of;
    let dead = rt.is_some_and(|rt| rt.game.is_dead(FormId(b)));
    let fighting = rt.is_some_and(|rt| rt.game.awareness.state(FormId(b)).in_combat());
    banker_refusal(spot_of(world, actor), spot_of(world, FormId(b)), stands(world, b), dead, fighting)
}

/// The vault container of `bank` nearest banker `banker`, in its cell (a plugin's
/// `NVFBankVault...`, one `bank vault-place` put down, one of the banker's cell).
fn vault_near(world: &fnv_sim::World<'_>, rt: Option<&nvf_play::script::Runtime>, banks: &bank::Banks, banker: u32, bank: &str) -> Option<u32> {
    use super::server::checks::spot_of;
    let rt = rt?;
    let here = spot_of(world, FormId(banker))?;
    let cell = world.peek(FormId(banker)).and_then(|s| s.cell).or_else(|| world.placed.get(FormId(banker)).and_then(|p| p.cell));
    let mut near: Vec<u32> = cell.and_then(|c| world.placed.by_cell.get(&c)).into_iter().flatten().map(|r| r.0).collect();
    near.extend(banks.placed_vaults.keys().chain(banks.cell_vaults.keys()));
    near.sort_unstable();
    near.dedup();
    near.into_iter()
        .filter(|c| stands(world, *c) && super::stash::vault_of(world, rt, banks, *c).is_some_and(|b| b.eq_ignore_ascii_case(bank)))
        .filter_map(|c| {
            let (s, p) = spot_of(world, FormId(c))?;
            (s == here.0).then(|| (c, (0..3).map(|i| (p[i] - here.1[i]).powi(2)).sum::<f32>()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(c, _)| c)
}

/// The bankers (module notes) and the vaults of their cells, from the world's references,
/// `[bank] bankers` and the ones `bank banker` named.
fn make_bankers(world: &fnv_sim::World<'_>, rt: &nvf_play::script::Runtime, banks: &bank::Banks, settings: &bank::Settings) -> (BTreeMap<u32, Banker>, BTreeMap<u32, String>) {
    let data = &rt.game.data;
    let actor = |base: FormId| matches!(world.forms.sig(base).as_ref(), Some(b"NPC_" | b"CREA"));
    let cell_of = |r: FormId| world.peek(r).and_then(|s| s.cell).or_else(|| world.placed.get(r).and_then(|p| p.cell));
    // A bank of a cell: named by the cell's Editor ID, shown by the cell's own name.
    let of_cell = |r: FormId| -> Option<(String, Option<String>)> {
        let c = cell_of(r)?;
        let edid = data.edid_of.get(&c)?;
        Some((bank::bank_of_cell(edid), world.forms.get(c).and_then(|f| f.name.clone())))
    };
    let mut out: BTreeMap<u32, Banker> = BTreeMap::new();
    let add = |out: &mut BTreeMap<u32, Banker>, r: FormId, bank: Option<String>, source: &'static str| {
        let (bank, cell_name) = match bank {
            Some(b) => (b, None),
            None => match of_cell(r) {
                Some((b, n)) => (b, n),
                None => {
                    warn!("terminals: the banker {r} has no bank: its cell has no Editor ID (name one: [bank] bankers = [\"<Editor ID>=NVFBankVault<Bank>\"])");
                    return;
                }
            },
        };
        let shown = bank::bank_shown(&bank, cell_name.as_deref(), settings);
        out.insert(r.0, Banker { bank, shown, source });
    };
    // A plugin's: by Editor ID (`NVFBanker...`), the reference's before its base's.
    let config: Vec<(String, Option<String>)> = settings.bankers.iter().map(|e| bank::banker_entry(e)).collect();
    for (r, p) in &world.placed.refs {
        if !actor(p.base) {
            continue;
        }
        let base_edid = data.edid_of.get(&p.base).map(String::as_str);
        let esp = [p.edid.as_deref(), base_edid].into_iter().flatten().find(|e| e.len() >= bank::ESP_BANKER.len() && e.get(..bank::ESP_BANKER.len()).is_some_and(|h| h.eq_ignore_ascii_case(bank::ESP_BANKER)));
        if let Some(e) = esp {
            add(&mut out, *r, bank::bank_of_banker_edid(e), "esp");
            continue;
        }
        // `[bank] bankers`: a reference's Editor ID, or its base's (every reference of it).
        let named = config.iter().find(|(n, _)| p.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(n)) || base_edid.is_some_and(|e| e.eq_ignore_ascii_case(n)));
        if let Some((_, b)) = named {
            add(&mut out, *r, b.clone(), "config");
        }
    }
    for (n, _) in &config {
        if !data.edids.contains_key(&n.to_ascii_lowercase()) {
            warn!("terminals: [bank] bankers names {n:?}, no form of the load order");
        }
    }
    // `bank banker`'s: only an actor there now (one made at run time and not kept over a
    // restart is gone; its number is not taken for another's).
    for (r, b) in &banks.placed_bankers {
        let base = world.peek(FormId(*r)).filter(|s| !s.deleted()).map(|s| s.base).or_else(|| world.placed.get(FormId(*r)).map(|p| p.base));
        match base.filter(|b| actor(*b)) {
            Some(_) => add(&mut out, FormId(*r), Some(b.clone()), "placed"),
            None => warn!("terminals: the banker {r:08X} (bank banker, {b}) is not an actor of the world now: left out (bank banker-remove {r:08X})"),
        }
    }
    // The vaults of the bankers' cells: a `vault-base` container there, when the cell's
    // bankers are of one bank.
    let mut cell_vaults = BTreeMap::new();
    if settings.banker_cell_vaults {
        let base = super::terminals::reference_named(&rt.game, &settings.vault_base).map(FormId);
        let mut cells: BTreeMap<FormId, Vec<&str>> = BTreeMap::new();
        for (r, b) in &out {
            if let Some(c) = cell_of(FormId(*r)) {
                cells.entry(c).or_default().push(b.bank.as_str());
            }
        }
        for (cell, list) in cells {
            if list.iter().any(|b| !b.eq_ignore_ascii_case(list[0])) {
                warn!("terminals: the bankers of cell {cell} are of {} banks: its containers are not vaults", list.len());
                continue;
            }
            for r in world.placed.by_cell.get(&cell).into_iter().flatten() {
                if base.is_some_and(|b| world.placed.get(*r).is_some_and(|p| p.base == b)) {
                    cell_vaults.insert(r.0, list[0].to_string());
                }
            }
        }
    }
    (out, cell_vaults)
}

/// A player's game, each frame (module notes): the server's list and pages to the screen,
/// what the screen asks to the server.
pub(in crate::online) fn terminals_client(mut online_state: ResMut<OnlineState>, remote: Option<ResMut<nvf_play::terminal::RemoteTerminals>>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.term_in);
    let Some(mut remote) = remote else { return };
    if !online_state.server_heard() {
        remote.refs.clear();
        remote.out.clear();
        return;
    }
    for (_, m) in heard {
        match m {
            Term::Remote { references } => {
                info!("terminals: the server's terminals: {}", references.iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(", "));
                remote.refs = references.into_iter().collect();
            }
            Term::Page(p) => remote.pages.push(nvf_play::terminal::RemotePage { reference: p.reference, page: p.page, header: p.header, body: p.body, rows: p.rows, result: p.result, note: p.note, amount: p.amount }),
            Term::Show { reference } => {
                info!("terminals: the server shows {reference:08X}'s screen (a banker)");
                remote.show.push(reference);
            }
            Term::OpenContainer { reference } => {
                info!("terminals: the server opens container {reference:08X} (a vault)");
                remote.open_container = Some(reference);
            }
            _ => {}
        }
    }
    let Some(link) = online_state.link.as_ref() else { return };
    for a in std::mem::take(&mut remote.out) {
        use nvf_play::terminal::RemoteAsk;
        let m = match a {
            RemoteAsk::Open(reference) => Term::Open { reference },
            RemoteAsk::Choose { reference, page, row, serial } => Term::Choose { reference, page, row, serial },
            RemoteAsk::Amount { reference, page, value, serial } => Term::Amount { reference, page, value, serial },
            RemoteAsk::Close(reference) => Term::Close { reference },
        };
        link.send_reliable(None, repl::pack_term(&m));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §26.105: a banker is used only standing there, alive, not fighting, within reach in
    /// the player's space.
    #[test]
    fn a_banker_dead_fighting_gone_or_far_is_refused() {
        let room = Some(FormId(0x0300_0800));
        let at = |x: f32| Some((room, [x, 0.0, 0.0]));
        assert_eq!(banker_refusal(at(0.0), at(200.0), true, false, false), None);
        assert_eq!(banker_refusal(at(0.0), at(200.0), true, true, false), Some("bank.banker-dead"));
        assert_eq!(banker_refusal(at(0.0), at(200.0), true, false, true), Some("bank.banker-busy"));
        assert_eq!(banker_refusal(at(0.0), at(200.0), false, false, false), Some("bank.banker-gone"));
        assert_eq!(banker_refusal(at(0.0), at(5000.0), true, false, false), Some("bank.banker-far"));
        // Another space: as far as can be.
        assert_eq!(banker_refusal(at(0.0), Some((Some(FormId(0x0300_08F2)), [0.0; 3])), true, false, false), Some("bank.banker-far"));
        assert_eq!(banker_refusal(None, at(0.0), true, false, false), Some("bank.banker-far"));
    }

    /// §26.105: a banker's main page: its greeting over it, the vault's row before Exit; a
    /// terminal's has neither.
    #[test]
    fn a_bankers_page_greets_and_offers_the_vault() {
        let seen = |greeting: Option<&str>| Seen { name: "Benny".into(), bank: "Goodsprings Bank".into(), balance: 10, held: 5, frozen: false, rules: Rules::default(), to: None, choices: Vec::new(), left_today: None, greeting: greeting.map(str::to_string), faction: None };
        let p = page(At::Main, 3, 7, &seen(Some("Welcome, Benny.")), "", &[], "en");
        assert_eq!(p.body.first().map(String::as_str), Some("Welcome, Benny."));
        assert_eq!(p.header, vec!["Goodsprings Bank".to_string()]);
        assert_eq!(p.rows.len(), 6);
        assert_eq!(p.rows[4].0, lang::text("en", "bank.menu-vault", &[]));
        let p = page(At::Main, 3, 7, &seen(None), "", &[], "en");
        assert_eq!(p.rows.len(), 5);
        assert!(!p.body.iter().any(|l| l.contains("Welcome")));
        // One of a faction (§26.135): the treasury's row, and a banker's the faction's vault.
        let mine = super::super::factions::Mine { id: 1, name: "Khans".into(), rank: super::super::factions::MEMBER, treasury: 300, may_take: false, ledger: vec!["today - Ann put in 300 caps".into()] };
        let of = |greeting: Option<&str>| Seen { faction: Some(mine.clone()), ..seen(greeting) };
        let p = page(At::Main, 3, 7, &of(Some("Welcome, Benny.")), "", &[], "en");
        let labels: Vec<&str> = p.rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(labels[4..], [lang::text("en", "bank.menu-vault", &[]), lang::text("en", "bank.menu-faction", &[]), lang::text("en", "bank.menu-faction-vault", &[]), lang::text("en", "bank.menu-exit", &[])]);
        let p = page(At::Main, 3, 7, &of(None), "", &[], "en");
        assert_eq!((p.rows.len(), p.rows[4].0.clone()), (6, lang::text("en", "bank.menu-faction", &[])));
        assert_eq!(main_rows(false, true), [MainRow::Deposit, MainRow::Withdraw, MainRow::Transfer, MainRow::Statement, MainRow::Treasury, MainRow::Exit]);
        // Its page: the sum, the ins and outs; a member puts in and takes nothing out.
        let p = page(At::Faction, 4, 7, &of(None), "", &[], "en");
        assert!(p.body.iter().any(|l| l.contains("Khans")) && p.body.iter().any(|l| l.contains("300")));
        assert_eq!(p.body.last().map(String::as_str), Some("today - Ann put in 300 caps"));
        assert!(p.note.is_empty(), "a note would stand in the rows' place");
        assert_eq!(p.rows.iter().map(|r| r.1).collect::<Vec<_>>(), [true, false, true]);
        let officer = Seen { faction: Some(super::super::factions::Mine { may_take: true, ..mine.clone() }), ..seen(None) };
        assert_eq!((officer.max(Move::FactionOut), officer.max(Move::FactionIn), of(None).max(Move::FactionOut)), (300, 5, 0));
        assert_eq!(page(At::Faction, 4, 7, &officer, "", &[], "en").rows.iter().map(|r| r.1).collect::<Vec<_>>(), [true, true, true]);
        let g = greeting("ru", "NVFBankVaultBank", "Банк Гудспрингса", "Бенни");
        assert!(g.contains("Банк Гудспрингса") && g.contains("Бенни"), "{g}");
    }
}
