//! An online server's own terminals, their network side (docs/design/online-server.md
//! §26.59, the bank's stage B1; the player's screen is `nvf_play::terminal::remote`).
//!
//! - **Which**: the references `[bank] terminals` names (Editor IDs or FormIDs) and the
//!   ones an admin put down (`bank place`, kept by the server: `server::bank::Banks::placed`,
//!   and their references by `server::placed`). Each logged-in player is told the list
//!   ([`Term::Remote`]) and again when it changes.
//! - **Pages**: the server keeps each player's open screen ([`Screen`]: which page, its
//!   number) and makes every page: the bank's name, the account's balance, the caps the
//!   character holds, the rows. A player's game sends only the row chosen or the amount
//!   typed, with the page's number: a choice on a page the server no longer shows is not
//!   taken (the page is sent again).
//! - **Checks**, on every command: the terminal is one of the server's and stands in the
//!   world, the player is logged in with its character and stand-in, within
//!   [`fnv_game::remote_talk::REACH`] of it in the same space, not in combat (`[bank]
//!   no-combat`), and not faster than [`GAP`] since its last command. A refusal is the
//!   page again with why at the bottom.
//! - **A deposit or a withdrawal** is one operation of the server's (`server::bank::bank_op`):
//!   its page is the answer, sent only once the database keeps it.
//!
//! Log: `terminals: ...`.

use super::server::bank::{self, Ask, Done, Kind, Refused};
use super::server::ops::{Holder, Holdings, Key, Live};
use super::OnlineState;
use super::lang;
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

/// Which of the bank's pages a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Main,
    Deposit,
    Withdraw,
    Statement,
    /// An amount to type, to deposit (`true`) or withdraw.
    Amount(bool),
}

/// A player's open screen of a server's terminal.
struct Screen {
    at: At,
    page: u32,
    result: String,
}

/// The server's terminals (module notes), and a player's game's side of none.
#[derive(Default)]
pub struct Terminals {
    /// The terminals' references, as made from the settings and the placed ones at
    /// [`Terminals::made`] (`Banks::rev`).
    refs: Vec<u32>,
    made: Option<u64>,
    /// What each session was last told.
    told: BTreeMap<SessionId, Vec<u32>>,
    open: BTreeMap<(SessionId, u32), Screen>,
    last: BTreeMap<SessionId, Instant>,
    next_page: u32,
}

impl Terminals {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, s: SessionId) {
        self.told.remove(&s);
        self.last.remove(&s);
        self.open.retain(|(o, _), _| *o != s);
    }

    /// The server's terminals now.
    pub(in crate::online) fn refs(&self) -> &[u32] {
        &self.refs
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
}

/// Page `n` of terminal `reference` as screen `at` shows it, in language `l`
/// (`server::lang`'s `bank.*` texts).
#[allow(clippy::too_many_arguments)]
fn page(at: At, n: u32, reference: u32, s: &Seen, result: &str, statement: &[nvf_store::LedgerRow], l: &str) -> TermPage {
    let t = |key: &str, with: &[(&str, &dyn std::fmt::Display)]| lang::text(l, key, with);
    let mut body = vec![t("bank.account-of", &[("name", &s.name)]), t("bank.balance", &[("balance", &s.balance)]), t("bank.held", &[("held", &s.held)])];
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
    let or = |key: &str| if result.is_empty() { t(key, &[]) } else { result.to_string() };
    let (rows, note, amount, result) = match at {
        At::Main => (
            vec![(t("bank.menu-deposit", &[]), open && s.held > 0), (t("bank.menu-withdraw", &[]), open && s.balance > 0), (t("bank.menu-statement", &[]), true), (t("bank.menu-exit", &[]), true)],
            Vec::new(),
            None,
            result.to_string(),
        ),
        At::Deposit => {
            body.extend(fee(s.rules.deposit_fee, "bank.deposit-fee"));
            let mut rows = amounts(s.rules.max_deposit(s.held, s.balance));
            rows.push(back);
            (rows, Vec::new(), None, or("bank.ask-deposit"))
        }
        At::Withdraw => {
            body.extend(fee(s.rules.withdraw_fee, "bank.withdraw-fee"));
            let mut rows = amounts(s.rules.max_withdraw(s.held, s.balance));
            rows.push(back);
            (rows, Vec::new(), None, or("bank.ask-withdraw"))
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
        At::Amount(deposit) => {
            let max = if deposit { s.rules.max_deposit(s.held, s.balance) } else { s.rules.max_withdraw(s.held, s.balance) };
            let max = u32::try_from(max.max(0)).unwrap_or(u32::MAX);
            let prompt = t(if deposit { "bank.amount-deposit" } else { "bank.amount-withdraw" }, &[("max", &max)]);
            (Vec::new(), Vec::new(), Some((1, max, 0)), if result.is_empty() { prompt } else { format!("{result} {prompt}") })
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

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn terminals_server(
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
) {
    let online_state = &mut *online_state;
    let chars = &mut *chars;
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
    if t.made != Some(banks.rev) && rt.is_some() {
        let mut refs: Vec<u32> = banks.placed.iter().copied().collect();
        for name in &settings.terminals {
            match rt.and_then(|rt| reference_named(&rt.game, name)) {
                Some(r) => refs.push(r),
                None => warn!("terminals: [bank] terminals names {name:?}, no reference of the load order"),
            }
        }
        refs.sort_unstable();
        refs.dedup();
        info!("terminals: the bank's terminals: {}", if refs.is_empty() { "none (bank place, or [bank] terminals)".into() } else { refs.iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(", ") });
        t.refs = refs;
        t.made = Some(banks.rev);
    }
    let link = online_state.link.as_ref().expect("hosting");
    for e in sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()) {
        if online_state.peers.of(e.id).is_none() || t.told.get(&e.id) == Some(&t.refs) {
            continue;
        }
        link.send_to(e.id, repl::pack_term(&Term::Remote { references: t.refs.clone() }));
        t.told.insert(e.id, t.refs.clone());
    }
    let now = Instant::now();
    for (id, m) in heard {
        let (reference, page_no, asked, serial) = match m {
            Term::Open { reference } => (reference, None, Asked::Open, 0),
            Term::Choose { reference, page, row, serial } => (reference, Some(page), Asked::Row(row), serial),
            Term::Amount { reference, page, value, serial } => (reference, Some(page), Asked::Amount(value), serial),
            Term::Close { reference } => {
                t.open.remove(&(id, reference));
                continue;
            }
            Term::Remote { .. } | Term::Page(_) => continue,
        };
        let who = sessions.name(id).unwrap_or("?").to_string();
        let l = online_state.langs.get(&id).map_or(lang::ENGLISH, String::as_str);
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
        if !t.refs.contains(&reference) {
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
        // What the page shows, read now.
        let actors = Live::actors_of(&online_state.peers, &sessions);
        let seen = |chars: &mut crate::online::ServerCharacters, world: &mut fnv_sim::World<'_>, actors: &BTreeMap<SessionId, Option<FormId>>| -> Seen {
            let banks = &chars.characters.banks;
            let (balance, frozen, name) = (banks.balance(account), banks.frozen(account), banks.name_of(account));
            let mut live = Live { world, kept: &mut chars.characters, actors: actors.clone() };
            let held = live.inventory(Holder::Player(id)).map_or(0, |i| i64::from(i.free_count(FormId(CAPS))));
            Seen { name, bank: settings.name.clone(), balance, held, frozen, rules: settings.rules }
        };
        let statement = |chars: &crate::online::ServerCharacters| chars.characters.banks.recent(account, STATEMENT);
        let n = t.page_number();
        let screen = t.open.entry((id, reference)).or_insert(Screen { at: At::Main, page: 0, result: String::new() });
        let refuse = |screen: &mut Screen, why: &str, chars: &mut crate::online::ServerCharacters, world: &mut fnv_sim::World<'_>| {
            screen.page = n;
            screen.result = why.to_string();
            let s = seen(chars, world, &actors);
            send(page(screen.at, n, reference, &s, why, &statement(chars), l));
        };
        if !chars.characters.banks.loaded {
            refuse(screen, &lang::text(l, "bank.closed", &[]), chars, &mut sim.world);
            continue;
        }
        if let Some(why) = out_of_reach(&sim.world, actor, reference) {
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
        let held_now = seen(chars, &mut sim.world, &actors);
        // What the choice is: a page to go to, an amount to move, or out.
        let mv: Option<(bool, i64)> = match (asked, screen.at) {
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
            (Asked::Row(repl::TERM_BACK), _) => {
                screen.at = match screen.at {
                    At::Amount(true) => At::Deposit,
                    At::Amount(false) => At::Withdraw,
                    _ => At::Main,
                };
                screen.result.clear();
                None
            }
            (Asked::Row(row), At::Main) => {
                screen.result.clear();
                match row {
                    0 => screen.at = At::Deposit,
                    1 => screen.at = At::Withdraw,
                    2 => screen.at = At::Statement,
                    _ => {
                        t.open.remove(&(id, reference));
                        send(closing(reference));
                        continue;
                    }
                }
                None
            }
            (Asked::Row(row), At::Deposit | At::Withdraw) => {
                let deposit = screen.at == At::Deposit;
                let max = if deposit { rules.max_deposit(held_now.held, held_now.balance) } else { rules.max_withdraw(held_now.held, held_now.balance) };
                let presets = offered(max);
                let row = usize::from(row);
                if row < presets.len() {
                    Some((deposit, presets[row]))
                } else if row == presets.len() {
                    Some((deposit, max))
                } else if row == presets.len() + 1 {
                    screen.at = At::Amount(deposit);
                    screen.result.clear();
                    None
                } else {
                    screen.at = At::Main;
                    screen.result.clear();
                    None
                }
            }
            (Asked::Amount(v), At::Amount(deposit)) => Some((deposit, i64::from(v))),
            // An amount typed on a deposit's or a withdrawal's page goes as well.
            (Asked::Amount(v), At::Deposit | At::Withdraw) => Some((screen.at == At::Deposit, i64::from(v))),
            _ => {
                let r = screen.result.clone();
                refuse(screen, &r, chars, &mut sim.world);
                continue;
            }
        };
        let Some((deposit, amount)) = mv else {
            let (at, r) = (screen.at, screen.result.clone());
            screen.page = n;
            let s = seen(chars, &mut sim.world, &actors);
            send(page(at, n, reference, &s, &r, &statement(chars), l));
            continue;
        };
        if settings.rules.no_combat && rt.is_some_and(|rt| rt.game.awareness.hunted(actor)) {
            refuse(screen, &lang::text(l, "bank.combat", &[]), chars, &mut sim.world);
            continue;
        }
        let kind = if deposit { Kind::Deposit } else { Kind::Withdraw };
        let ask = Ask { kind, amount, account, player: Some(id), who: who.clone(), other: format!("{reference:08X}"), key: Some(key), frozen: held_now.frozen };
        let base = held_now;
        let reply = |d: &Done| {
            let key = if deposit {
                "bank.deposited"
            } else if d.quote.fee > 0 {
                "bank.withdrew-fee"
            } else {
                "bank.withdrew"
            };
            let text = lang::text(l, key, &[("credit", &d.quote.credit), ("fee", &d.quote.fee), ("balance", &d.balance)]);
            let s = Seen { balance: d.balance, held: d.held, name: base.name.clone(), bank: base.bank.clone(), frozen: base.frozen, rules: base.rules };
            Some(repl::pack_term(&Term::Page(page(At::Main, n, reference, &s, &text, &[], l))))
        };
        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: actors.clone() };
        match bank::bank_op(&mut persist.ops, &mut live, &rules, ask, reply) {
            Ok(done) => {
                chars.characters.banks.noted(&done.lines);
                chars.characters.recount(id, CAPS);
                info!("terminals: {who} {} {} at {reference:08X}: balance {}, caps on the character {}", if deposit { "deposits" } else { "withdraws" }, done.quote.amount, done.balance, done.held);
                screen.at = At::Main;
                screen.page = n;
                screen.result.clear();
            }
            Err(Refused::Repeat) => {
                let r = screen.result.clone();
                refuse(screen, &r, chars, &mut sim.world);
            }
            Err(why) => {
                info!("terminals: {who}'s {} of {amount} refused: {why}", if deposit { "deposit" } else { "withdrawal" });
                refuse(screen, &refused_text(l, &why), chars, &mut sim.world);
            }
        }
    }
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
