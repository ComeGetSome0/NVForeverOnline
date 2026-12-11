//! The server's bank (docs/design/online-server.md §26.59; the owner's design "Банковская
//! система онлайн", stages B0 and B1): one caps balance per character, kept by the server.
//!
//! - **An account** is a holder of the server's operations, [`Holder::Bank`] by the
//!   character's public id (`characters.id`, §26.57): its caps are rows of `items` (owner
//!   kind `bank`), all read into the server's memory at start ([`Banks::load`]), so an
//!   account is always here, its player on the server or not.
//! - **A deposit, a withdrawal, an admin's give or take** ([`bank_op`]) is one operation
//!   (`server::ops`): the player's caps and the account's, checked as one, both changed in
//!   the same call, and kept with the operation's line and the account's journal lines
//!   (`bank_ledger`) in one transaction (`nvf_store::Store::commit`). A crash before the
//!   commit keeps neither side, after it both: no state "taken here, not given there" is
//!   ever in the database. Its answer to the player goes only once it is kept
//!   (`ops::Command::reply`). A player's command carries its own number: heard again, it is
//!   answered as the first and not made again.
//! - **The rules** (fees, the ceiling) are `fnv_game::online::bank`'s, set by `[bank]` in
//!   server.toml ([`Settings`]). A frozen account takes no operation but an admin's.
//! - **The journal** of each account: its last lines kept here for the terminal's statement
//!   ([`RECENT`]); the whole journal in the database (`bank log`, `bank check`).
//!
//! Log: `bank: ...`.

use super::ops::{Command, Holder, Holdings, Key, Ops, Outcome};
use fnv_game::online::bank::{Fee, Quote, Rules, CAPS};
use fnv_game::online::ops::Plan;
use nvf_net::sessions::SessionId;
use nvf_store::LedgerRow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::RwLock;
use std::time::Duration;

/// Journal lines kept in memory per account, for the terminal's statement [design: the
/// owner's "last 10", with room].
pub(in crate::online) const RECENT: usize = 20;

/// How long an admin command waits for the database's answer (`bank log`, `bank check`)
/// [design: the store's thread answers in milliseconds; a longer wait is a stuck database].
const READ_WAIT: Duration = Duration::from_secs(5);

/// The server's bank settings (`[bank]` in server.toml, module notes).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub rules: Rules,
    /// The bank's name on its terminals' screens [design: the owner's "Mojave Credit Union"].
    pub name: String,
    /// The terminal `bank place` puts down when given none (an Editor ID or a FormID):
    /// [`TERMINAL_BASE`] by default.
    pub terminal_base: String,
    /// References of the world that are bank terminals (Editor IDs or FormIDs).
    pub terminals: Vec<String>,
    /// The most caps one account may send in 24 hours (0: no limit), §26.61.
    pub daily_limit: i64,
    /// `/pay` anywhere, not only within reach of a bank terminal.
    pub pay_anywhere: bool,
    /// A transfer of this many caps or more is logged as a warning (0: none).
    pub alert_over: i64,
    /// A vault's most stacks and weight (§26.83) [design: the owner's 20 and 200].
    pub vault_stacks: usize,
    pub vault_weight: f32,
    /// The container `bank vault-place` puts down (an Editor ID or a FormID).
    pub vault_base: String,
    /// Actors that are bankers (§26.100): an Editor ID (a reference's or a base's, every
    /// reference of it then), `=<bank>` after it naming the bank, else the bank of its cell
    /// ([`bank_of_cell`]).
    pub bankers: Vec<String>,
    /// The banks' names on their screens: `<bank>=<name>` (else the cell's name for a
    /// bank of a cell, else [`Settings::name`]).
    pub bank_names: Vec<String>,
    /// A container of `vault-base`'s base in a banker's cell is that bank's vault.
    pub banker_cell_vaults: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { rules: Rules::default(), name: "Mojave Credit Union".into(), terminal_base: TERMINAL_BASE.into(), terminals: Vec::new(), daily_limit: 0, pay_anywhere: false, alert_over: ALERT_OVER, vault_stacks: VAULT_STACKS, vault_weight: VAULT_WEIGHT, vault_base: VAULT_BASE.into(), bankers: Vec::new(), bank_names: Vec::new(), banker_cell_vaults: true }
    }
}

/// A transfer this large is a warning in the log by default [design: well above a day's
/// trading in the Mojave's prices].
pub const ALERT_OVER: i64 = 10_000;

/// More transfers than this from one account in an hour is a warning in the log [design:
/// the owner's "more than 20 an hour"].
pub const ALERTS_PER_HOUR: usize = 20;

/// A vault's most stacks and weight by default (§26.83) [design: the owner's decision].
pub const VAULT_STACKS: usize = 20;
pub const VAULT_WEIGHT: f32 = 200.0;

/// The container `bank vault-place` puts down by default: the game's empty safe
/// (`LootSafeEmpty`, 0x0011BC83 in FalloutNV.esm [observed: `fnvtool esm inventory`]).
pub const VAULT_BASE: &str = "LootSafeEmpty";

/// The Editor ID a placed terminal's base starts with to be a bank terminal of a plugin
/// (§26.83): `NVFBankTerminal` and any longer (`NVFBankTerminalWall`).
pub const ESP_TERMINAL: &str = "NVFBankTerminal";

/// The Editor ID a container (its reference's or its base's) starts with to be a bank's
/// vault (§26.83): the bank's number is that Editor ID (`NVFBankVaultPrimm`).
pub const ESP_VAULT: &str = "NVFBankVault";

/// Recipients a terminal offers again, per account [design: the owner's "last 5"].
pub const LAST_RECIPIENTS: usize = 5;

/// Seconds since 1970 (the journal's time).
pub(in crate::online) fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The terminal `bank place` puts down by default: the game's unlocked desk terminal
/// (`DefaultDeskTerminalUnlocked`, 0x000E810B in FalloutNV.esm [observed: `fnvtool esm
/// inventory`], named by its Editor ID, so the data decides).
pub const TERMINAL_BASE: &str = "DefaultDeskTerminalUnlocked";

static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// The bank's settings in force (the defaults until server.toml sets them).
pub fn settings() -> Settings {
    SETTINGS.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Set the bank's settings (server.toml's `[bank]`, read at start).
pub fn set_settings(s: Settings) {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Some(s);
}

/// The keys `[bank]` takes, and what each is.
pub const KEYS: &[(&str, &str)] = &[
    ("name", "the bank's name on its terminals"),
    ("deposit-fee", "percent of a deposit kept as a fee (0 to 100; 0 by default)"),
    ("withdraw-fee", "percent of a withdrawal kept as a fee (2 by default)"),
    ("transfer-fee", "percent of a transfer kept as a fee (2 by default)"),
    ("fee-min", "the least fee in caps when a fee's percent is above 0 (1 by default)"),
    ("max-balance", "no account above this many caps (1000000000 by default)"),
    ("no-combat", "no bank use while the player is in combat (true by default)"),
    ("terminal-base", "the terminal `bank place` puts down when given none"),
    ("terminals", "references of the world that are bank terminals"),
    ("daily-transfer-limit", "the most caps one account may send in 24 hours (0: no limit, the default)"),
    ("pay-anywhere", "the chat's /pay works anywhere, not only within reach of a bank terminal (false by default)"),
    ("alert-over", "a transfer of this many caps or more is a warning in the log (10000 by default; 0: none)"),
    ("vault-stacks", "the most stacks a character's vault at one bank holds (20 by default)"),
    ("vault-weight", "the most weight a character's vault at one bank holds (200 by default)"),
    ("vault-base", "the container `bank vault-place` puts down when given none (LootSafeEmpty by default)"),
    ("bankers", "actors that are bankers: an Editor ID (a reference's or a base's), =<bank> after it for its bank, else its cell's"),
    ("bank-names", "the banks' names on their screens: <bank>=<name>"),
    ("banker-cell-vaults", "a vault-base container in a banker's cell is that bank's vault (true by default)"),
];

/// A setting that is on or off.
fn on_off(v: &str, what: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        v => Err(format!("[bank] {what} is on or off, got {v:?}")),
    }
}

/// `[bank]`'s keys (module notes) as settings: an unknown key or a bad value is an error
/// naming it. A key may be written with `_` for `-`.
pub fn settings_from(keys: &[(String, crate::server_config::Val)]) -> Result<Settings, String> {
    let mut s = Settings::default();
    let (mut deposit, mut withdraw, mut transfer, mut min) = (0.0, 2.0, 2.0, 1i64);
    for (key, val) in keys {
        let key = key.replace('_', "-");
        let one = || val.one(&key).map(str::trim);
        let number = |what: &str| -> Result<f64, String> { one()?.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("[bank] {what} is a number")) };
        match key.as_str() {
            "name" => s.name = one()?.to_string(),
            "deposit-fee" => deposit = number("deposit-fee")?,
            "withdraw-fee" => withdraw = number("withdraw-fee")?,
            "transfer-fee" => transfer = number("transfer-fee")?,
            "fee-min" => min = one()?.parse().ok().filter(|m: &i64| *m >= 0).ok_or("[bank] fee-min is a whole number, 0 or more")?,
            "max-balance" => s.rules.max_balance = one()?.parse().ok().filter(|m: &i64| *m >= 1).ok_or("[bank] max-balance is a whole number above 0")?,
            "no-combat" => s.rules.no_combat = on_off(one()?, "no-combat")?,
            "terminal-base" => s.terminal_base = one()?.to_string(),
            "terminals" => s.terminals = val.items(crate::server_config::list_items)?,
            "daily-transfer-limit" => s.daily_limit = one()?.parse().ok().filter(|m: &i64| *m >= 0).ok_or("[bank] daily-transfer-limit is a whole number, 0 or more")?,
            "alert-over" => s.alert_over = one()?.parse().ok().filter(|m: &i64| *m >= 0).ok_or("[bank] alert-over is a whole number, 0 or more")?,
            "pay-anywhere" => s.pay_anywhere = on_off(one()?, "pay-anywhere")?,
            "vault-stacks" => s.vault_stacks = one()?.parse().ok().filter(|m: &usize| *m >= 1).ok_or("[bank] vault-stacks is a whole number above 0")?,
            "vault-base" => s.vault_base = one()?.to_string(),
            "bankers" => s.bankers = val.items(crate::server_config::list_items)?,
            "bank-names" => {
                s.bank_names = val.items(crate::server_config::list_items)?;
                if let Some(bad) = s.bank_names.iter().find(|n| n.split_once('=').is_none_or(|(b, n)| b.trim().is_empty() || n.trim().is_empty())) {
                    return Err(format!("[bank] bank-names takes <bank>=<name>, got {bad:?}"));
                }
            }
            "banker-cell-vaults" => s.banker_cell_vaults = on_off(one()?, "banker-cell-vaults")?,
            "vault-weight" => s.vault_weight = number("vault-weight").ok().filter(|w| *w > 0.0).map(|w| w as f32).ok_or("[bank] vault-weight is a number above 0")?,
            _ => return Err(format!("unknown key [bank] {key:?} (known: {})", KEYS.iter().map(|k| k.0).collect::<Vec<_>>().join(", "))),
        }
    }
    // A fee of 0% is none: its least has no use (and the settings read the same as the defaults).
    let fee = |p: f64, what: &str| Fee::percent(p, min).map(|f| if f.basis == 0 { Fee::NONE } else { f }).ok_or_else(|| format!("[bank] {what} is a percent from 0 to 100"));
    s.rules.deposit_fee = fee(deposit, "deposit-fee")?;
    s.rules.withdraw_fee = fee(withdraw, "withdraw-fee")?;
    s.rules.transfer_fee = fee(transfer, "transfer-fee")?;
    if s.rules.max_balance > fnv_game::online::bank::MAX_BALANCE {
        return Err(format!("[bank] max-balance is at most {}", fnv_game::online::bank::MAX_BALANCE));
    }
    Ok(s)
}

/// The settings' lines for the log and `bank stats`.
pub fn shown(s: &Settings) -> String {
    let r = &s.rules;
    let fee = |f: Fee| if f.basis == 0 { "none".to_string() } else { format!("{} (min {})", f.shown(), f.min) };
    format!(
        "{}: deposit fee {}, withdraw fee {}, transfer fee {}, at most {} caps an account, {} in combat; transfers {} a day, /pay {}, alert at {}; vaults of {} stacks, {} weight",
        s.name,
        fee(r.deposit_fee),
        fee(r.withdraw_fee),
        fee(r.transfer_fee),
        r.ceiling(),
        if r.no_combat { "not" } else { "also" },
        if s.daily_limit > 0 { format!("at most {}", s.daily_limit) } else { "no limit".into() },
        if s.pay_anywhere { "anywhere" } else { "at a terminal" },
        if s.alert_over > 0 { s.alert_over.to_string() } else { "none".into() },
        s.vault_stacks,
        s.vault_weight,
    )
}

/// The server's bank accounts (module notes): kept by `characters::Kept`, which the
/// operations reach them through.
#[derive(Default)]
pub(in crate::online) struct Banks {
    /// Each account's caps, by the character's public id.
    accounts: BTreeMap<u32, fnv_sim::Inventory>,
    /// Frozen accounts.
    frozen: BTreeSet<u32>,
    /// Each account's newest journal lines, newest first ([`RECENT`]).
    recent: BTreeMap<u32, VecDeque<LedgerRow>>,
    /// Every kept character's name by public id (read at start, and each player's as it
    /// comes): an admin names an account by its character.
    names: BTreeMap<u32, String>,
    /// The bank terminals placed by `bank place` (meta `bank-terminals`), by number.
    pub placed: BTreeSet<u32>,
    /// Moved on each change of [`Banks::placed`] (the terminals' list is made again).
    pub rev: u64,
    /// Read from the database.
    pub loaded: bool,
    /// Each account's transfers sent in the last 24 hours: (seconds since 1970, amount),
    /// oldest first (its daily limit and its alerts, §26.61).
    sent: BTreeMap<u32, VecDeque<(i64, i64)>>,
    /// Each account's last recipients, newest first ([`LAST_RECIPIENTS`]).
    recipients: BTreeMap<u32, VecDeque<u32>>,
    /// The banks' numbers by their Editor IDs (§26.83: a vault's [`Holder::Vault`]), in
    /// the order first seen.
    bank_ids: Vec<String>,
    /// Each character's vault at each bank (§26.83).
    vaults: BTreeMap<(u32, u16), fnv_sim::Inventory>,
    /// The vault containers placed by `bank vault-place` (meta `bank-vaults`), each with
    /// its bank's Editor ID.
    pub placed_vaults: BTreeMap<u32, String>,
    /// The actors `bank banker` made bankers (meta `bank-bankers`), each with its bank.
    pub placed_bankers: BTreeMap<u32, String>,
    /// The vaults of the bankers' cells (`[bank] banker-cell-vaults`), made with the
    /// bankers' list (`online::terminals`), each with its bank.
    pub cell_vaults: BTreeMap<u32, String>,
}

/// The database's meta key of the bankers `bank banker` named (§26.100).
pub(in crate::online) const META_BANKERS: &str = "bank-bankers";

/// A plugin's bankers: an actor whose reference's or base's Editor ID starts with this
/// (§26.100).
pub const ESP_BANKER: &str = "NVFBanker";

/// The bank of a banker by its Editor ID (§26.100): `NVFBanker<Bank>` banks at
/// `NVFBankVault<Bank>`; plain `NVFBanker` (the plugin's base) at its cell's bank
/// ([`bank_of_cell`], `None` here). An Editor ID without the prefix: `None`.
pub fn bank_of_banker_edid(edid: &str) -> Option<String> {
    let head = edid.get(..ESP_BANKER.len()).filter(|h| h.eq_ignore_ascii_case(ESP_BANKER))?;
    let rest = &edid[head.len()..];
    (!rest.is_empty()).then(|| format!("{ESP_VAULT}{rest}"))
}

/// The bank of a cell (§26.100): `NVFBankVault` and the cell's Editor ID, its first letter
/// upper case (`banknovac` banks at `NVFBankVaultBanknovac`).
pub fn bank_of_cell(cell_edid: &str) -> String {
    let mut c = cell_edid.chars();
    let first: String = c.next().map(|f| f.to_uppercase().collect()).unwrap_or_default();
    format!("{ESP_VAULT}{first}{}", c.as_str())
}

/// A `[bank] bankers` entry: the Editor ID and the bank it names, if it names one.
pub fn banker_entry(e: &str) -> (String, Option<String>) {
    match e.split_once('=') {
        Some((n, b)) if !b.trim().is_empty() => (n.trim().to_string(), Some(b.trim().to_string())),
        _ => (e.trim_end_matches('=').trim().to_string(), None),
    }
}

/// The name bank `bank` shows (§26.100): `[bank] bank-names`, else `cell_name` (the
/// cell's own name, for a bank of a cell), else the bank's name.
pub fn bank_shown(bank: &str, cell_name: Option<&str>, s: &Settings) -> String {
    s.bank_names
        .iter()
        .filter_map(|e| e.split_once('='))
        .find(|(b, _)| b.trim().eq_ignore_ascii_case(bank))
        .map(|(_, n)| n.trim().to_string())
        .or_else(|| cell_name.filter(|n| !n.trim().is_empty()).map(str::to_string))
        .unwrap_or_else(|| s.name.clone())
}

/// The database's meta key of the vaults `bank vault-place` put down.
pub(in crate::online) const META_VAULTS: &str = "bank-vaults";

/// The journal's line kinds of a transfer (§26.61).
pub(in crate::online) const SENT: &str = "transfer-out";
pub(in crate::online) const RECEIVED: &str = "transfer-in";

/// The account a transfer line names on its other side (`#<id> <name>`).
fn other_account(other: &str) -> Option<u32> {
    other.strip_prefix('#')?.split_whitespace().next()?.parse().ok()
}

/// The database's meta key of the terminals `bank place` put down.
pub(in crate::online) const META_TERMINALS: &str = "bank-terminals";

impl Banks {
    /// Read every account, its last lines, the frozen ones and the characters' names
    /// (module notes).
    pub fn load(&mut self, s: &nvf_store::Store) -> Result<(), nvf_store::Error> {
        for (account, rows) in s.banks()? {
            self.accounts.insert(account, crate::online::stash::inventory_of(&rows));
        }
        self.recent = s.bank_recent(RECENT)?.into_iter().map(|(a, l)| (a, l.into())).collect();
        self.frozen = s.bank_frozen()?.into_iter().collect();
        self.names = s.character_ids()?.into_iter().collect();
        let day = now_secs() - 86_400;
        for l in s.bank_lines_since(SENT, day)? {
            self.sent.entry(l.account).or_default().push_back((l.at, -l.delta));
        }
        for (a, lines) in &self.recent {
            for to in lines.iter().filter(|l| l.kind == SENT).filter_map(|l| other_account(&l.other)) {
                let r = self.recipients.entry(*a).or_default();
                if !r.contains(&to) && r.len() < LAST_RECIPIENTS {
                    r.push_back(to);
                }
            }
        }
        for (owner, rows) in s.items_of_kind(nvf_store::OWNER_VAULT)? {
            let Some((a, bank)) = owner.split_once(':') else { continue };
            let Ok(a) = a.parse::<u32>() else { continue };
            let b = self.bank_no(bank);
            self.vaults.insert((a, b), crate::online::stash::inventory_of(&rows));
        }
        self.placed_vaults = s.meta(META_VAULTS)?.map(|v| v.split(',').filter_map(|e| e.split_once('=')).filter_map(|(r, b)| Some((u32::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok()?, b.trim().to_string()))).collect()).unwrap_or_default();
        self.placed_bankers = s.meta(META_BANKERS)?.map(|v| v.split(',').filter_map(|e| e.split_once('=')).filter_map(|(r, b)| Some((u32::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok()?, b.trim().to_string()))).collect()).unwrap_or_default();
        self.placed = s.meta(META_TERMINALS)?.map(|v| v.split(',').filter_map(|r| u32::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok()).collect()).unwrap_or_default();
        self.loaded = true;
        Ok(())
    }

    /// `account`'s inventory: there for every account, made empty on its first use.
    pub fn account_mut(&mut self, account: u32) -> &mut fnv_sim::Inventory {
        self.accounts.entry(account).or_default()
    }

    /// `account`'s balance.
    pub fn balance(&self, account: u32) -> i64 {
        self.accounts.get(&account).map_or(0, |i| i64::from(i.count(fnv_sim::FormId(CAPS))))
    }

    /// Every account's balance, summed.
    pub fn total(&self) -> i64 {
        self.accounts.keys().map(|a| self.balance(*a)).sum()
    }

    /// Accounts with caps.
    pub fn accounts(&self) -> impl Iterator<Item = (u32, i64)> + '_ {
        self.accounts.keys().map(|a| (*a, self.balance(*a))).filter(|(_, b)| *b != 0)
    }

    pub fn frozen(&self, account: u32) -> bool {
        self.frozen.contains(&account)
    }

    pub fn set_frozen(&mut self, account: u32, on: bool) {
        if on {
            self.frozen.insert(account);
        } else {
            self.frozen.remove(&account);
        }
    }

    /// `account`'s newest `n` lines, newest first.
    pub fn recent(&self, account: u32, n: usize) -> Vec<LedgerRow> {
        self.recent.get(&account).map(|l| l.iter().take(n).cloned().collect()).unwrap_or_default()
    }

    /// An operation's lines, now applied (newest last in `lines`): the statement's, and a
    /// transfer's sum for the daily limit and its recipient among the last ones.
    pub fn noted(&mut self, lines: &[LedgerRow]) {
        let now = now_secs();
        for l in lines {
            let r = self.recent.entry(l.account).or_default();
            r.push_front(l.clone());
            r.truncate(RECENT);
            if l.kind == SENT {
                self.sent.entry(l.account).or_default().push_back((now, -l.delta));
                if let Some(to) = other_account(&l.other) {
                    let r = self.recipients.entry(l.account).or_default();
                    r.retain(|a| *a != to);
                    r.push_front(to);
                    r.truncate(LAST_RECIPIENTS);
                }
            }
        }
    }

    /// Caps `account` sent in the last `secs` seconds, and how many transfers.
    pub fn sent_within(&mut self, account: u32, secs: i64) -> (i64, usize) {
        let now = now_secs();
        let Some(q) = self.sent.get_mut(&account) else { return (0, 0) };
        while q.front().is_some_and(|(at, _)| *at < now - 86_400) {
            q.pop_front();
        }
        q.iter().filter(|(at, _)| *at >= now - secs).fold((0, 0), |(s, n), (_, a)| (s + a, n + 1))
    }

    /// `account`'s last recipients, newest first.
    pub fn recipients(&self, account: u32) -> Vec<u32> {
        self.recipients.get(&account).map(|r| r.iter().copied().collect()).unwrap_or_default()
    }

    /// Whether `account` is a kept character's (one a transfer may go to).
    pub fn known(&self, account: u32) -> bool {
        self.names.contains_key(&account)
    }

    /// A character's name is `name` (a player whose character came).
    pub fn named(&mut self, account: u32, name: &str) {
        if account != 0 {
            self.names.insert(account, name.to_string());
        }
    }

    /// The account of the character named `name` (any case), or `#<id>`.
    pub fn account_named(&self, name: &str) -> Option<u32> {
        if let Some(id) = name.strip_prefix('#').and_then(|n| n.parse().ok()) {
            return Some(id);
        }
        self.names.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)).map(|(a, _)| *a)
    }

    /// The name of `account`'s character (its number when none is known).
    pub fn name_of(&self, account: u32) -> String {
        self.names.get(&account).cloned().unwrap_or_else(|| format!("#{account}"))
    }

    /// The number of the bank named `bank` (its vault container's Editor ID, any case):
    /// given on its first use.
    pub fn bank_no(&mut self, bank: &str) -> u16 {
        match self.bank_ids.iter().position(|b| b.eq_ignore_ascii_case(bank)) {
            Some(i) => i as u16,
            None => {
                self.bank_ids.push(bank.to_string());
                (self.bank_ids.len() - 1) as u16
            }
        }
    }

    /// The Editor ID of bank number `b`.
    pub fn bank_name(&self, b: u16) -> &str {
        self.bank_ids.get(usize::from(b)).map_or("?", String::as_str)
    }

    /// `account`'s vault at bank `b`: there for every account, made empty on its first use.
    pub fn vault_mut(&mut self, account: u32, b: u16) -> &mut fnv_sim::Inventory {
        self.vaults.entry((account, b)).or_default()
    }

    /// `account`'s vault at bank `b`, when it ever held anything.
    pub fn vault(&self, account: u32, b: u16) -> Option<&fnv_sim::Inventory> {
        self.vaults.get(&(account, b))
    }

    /// A vault's owner in the database (`<public id>:<bank>`).
    pub fn vault_owner(&self, account: u32, b: u16) -> String {
        format!("{account}:{}", self.bank_name(b))
    }

    /// `account`'s vaults that hold something: the bank and the vault's stacks.
    pub fn vaults_of(&self, account: u32) -> Vec<(String, &fnv_sim::Inventory)> {
        self.vaults.range((account, 0)..=(account, u16::MAX)).filter(|(_, i)| !i.is_empty()).map(|((_, b), i)| (self.bank_name(*b).to_string(), i)).collect()
    }

    /// The meta value of the placed vaults.
    pub fn vaults_meta(&self) -> String {
        self.placed_vaults.iter().map(|(r, b)| format!("{r:08X}={b}")).collect::<Vec<_>>().join(",")
    }

    /// The bank of container `c` when it is a vault by the server's lists (one
    /// `bank vault-place` put down, one of a banker's cell), not by its Editor ID.
    pub fn extra_vault(&self, c: u32) -> Option<&str> {
        self.placed_vaults.get(&c).or_else(|| self.cell_vaults.get(&c)).map(String::as_str)
    }

    /// The meta value of the bankers `bank banker` named.
    pub fn bankers_meta(&self) -> String {
        self.placed_bankers.iter().map(|(r, b)| format!("{r:08X}={b}")).collect::<Vec<_>>().join(",")
    }

    /// The meta value of the placed terminals.
    pub fn placed_meta(&self) -> String {
        self.placed.iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(",")
    }
}

/// Why a put of `count` of `item` in vault `inv` is refused (its text's key,
/// `server::lang`), if it is (§26.83): caps (money only through the terminal), a quest
/// item, a stack more than `vault-stacks`, more weight than `vault-weight`.
pub(in crate::online) fn vault_refusal(inv: &fnv_sim::Inventory, item: u32, count: i32, quest: bool, weight_of: impl Fn(u32) -> f32, s: &Settings) -> Option<&'static str> {
    if item == CAPS {
        return Some("bank.vault-caps");
    }
    if quest {
        return Some("bank.vault-quest");
    }
    let forms: BTreeSet<u32> = inv.iter().filter(|(_, n)| *n > 0).map(|(f, _)| f.0).collect();
    if !forms.contains(&item) && forms.len() >= s.vault_stacks {
        return Some("bank.vault-stacks");
    }
    let held: f32 = inv.iter().map(|(f, n)| weight_of(f.0) * n as f32).sum();
    if held + weight_of(item) * count as f32 > s.vault_weight + 0.001 {
        return Some("bank.vault-weight");
    }
    None
}

/// What a bank operation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::online) enum Kind {
    /// A player puts caps in.
    Deposit,
    /// A player takes caps out.
    Withdraw,
    /// An admin adds caps (a compensation, an event's prize).
    Give,
    /// An admin takes caps away (a fine, a dupe undone).
    Take,
    /// The account sends caps to another account (§26.61), the player there or not.
    Transfer(u32),
}

impl Kind {
    /// The operation's kind in the database.
    pub fn op(self) -> &'static str {
        match self {
            Kind::Deposit => "bank:deposit",
            Kind::Withdraw => "bank:withdraw",
            Kind::Give | Kind::Take => "bank:admin",
            Kind::Transfer(_) => "bank:transfer",
        }
    }
}

/// A bank operation asked ([`bank_op`]).
pub(in crate::online) struct Ask {
    pub kind: Kind,
    pub amount: i64,
    pub account: u32,
    /// The player at the terminal (a deposit's or a withdrawal's caps).
    pub player: Option<SessionId>,
    /// Who asks, for the operation's line ("Benny", "admin").
    pub who: String,
    /// The journal's other side: a terminal's reference, an admin's reason.
    pub other: String,
    /// The player's command number (a terminal's), or none (an admin's).
    pub key: Option<Key>,
    /// The account is frozen (only an admin's operation goes).
    pub frozen: bool,
    /// A transfer's sender as its recipient's journal names it (`#<id> <name>`); else empty.
    pub from_name: String,
}

/// What a bank operation came to, as applied.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) struct Done {
    pub quote: Quote,
    /// The account's balance and the player's caps after it.
    pub balance: i64,
    pub held: i64,
    /// Its journal lines, oldest first.
    pub lines: Vec<LedgerRow>,
}

/// Why a bank operation was not made, in words for the screen and the log.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) enum Refused {
    /// Heard before: answered as the first (the caller's [`Ops::replay`]).
    Repeat,
    /// Not made, and why (the server's words, for its log and console).
    No(String),
    /// Not made: the bank's rules refuse it (a player's screen says it in the player's
    /// language, `server::lang`).
    Rule(fnv_game::online::bank::Refusal),
    /// Not made: a player's operation on a frozen account.
    Frozen,
    /// Not made: a transfer to its own account.
    ToSelf,
    /// Not made: a transfer to an account no kept character has, or a frozen one.
    NoRecipient,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Repeat => f.write_str("heard before"),
            Refused::No(why) => f.write_str(why),
            Refused::Rule(r) => write!(f, "{r}"),
            Refused::Frozen => f.write_str("the account is frozen"),
            Refused::ToSelf => f.write_str("a transfer to its own account"),
            Refused::NoRecipient => f.write_str("no such account to send to (or it is frozen)"),
        }
    }
}

/// Check, apply and keep a bank operation (module notes): `reply` makes its answer from
/// what it came to (sent once kept). A refusal changes nothing.
pub(in crate::online) fn bank_op(ops: &mut Ops, h: &mut impl Holdings, rules: &Rules, ask: Ask, reply: impl FnOnce(&Done) -> Option<Vec<u8>>) -> Result<Done, Refused> {
    bank_op_also(ops, h, rules, ask, reply, |_| Vec::new())
}

/// [`bank_op`] with messages to other sessions sent once it is kept (`also`: a transfer's
/// notice to its recipient).
pub(in crate::online) fn bank_op_also(ops: &mut Ops, h: &mut impl Holdings, rules: &Rules, ask: Ask, reply: impl FnOnce(&Done) -> Option<Vec<u8>>, also: impl FnOnce(&Done) -> Vec<(SessionId, Vec<u8>)>) -> Result<Done, Refused> {
    let caps = fnv_sim::FormId(CAPS);
    if ask.account == 0 {
        return Err(Refused::No("no character's account".into()));
    }
    if ask.frozen && matches!(ask.kind, Kind::Deposit | Kind::Withdraw | Kind::Transfer(_)) {
        return Err(Refused::Frozen);
    }
    if ask.kind == Kind::Transfer(ask.account) {
        return Err(Refused::ToSelf);
    }
    let bank = Holder::Bank(ask.account);
    let balance = h.inventory(bank).map_or(0, |i| i64::from(i.count(caps)));
    let player = ask.player.map(Holder::Player);
    let held = match player {
        Some(p) => Some(h.inventory(p).map(|i| i64::from(i.free_count(caps))).ok_or_else(|| Refused::No("the player's character is not here".into()))?),
        None => None,
    };
    let to_balance = match ask.kind {
        Kind::Transfer(to) => h.inventory(Holder::Bank(to)).map_or(0, |i| i64::from(i.count(caps))),
        _ => 0,
    };
    let quote = match (ask.kind, held) {
        (Kind::Transfer(_), _) => rules.transfer(ask.amount, balance, to_balance),
        (Kind::Deposit, Some(held)) => rules.deposit(ask.amount, held, balance),
        (Kind::Withdraw, Some(held)) => rules.withdraw(ask.amount, held, balance),
        (Kind::Deposit | Kind::Withdraw, None) => return Err(Refused::No("no player".into())),
        (Kind::Give, _) => Rules { withdraw_fee: Fee::NONE, deposit_fee: Fee::NONE, ..*rules }.deposit(ask.amount, ask.amount, balance),
        (Kind::Take, _) => Rules { withdraw_fee: Fee::NONE, ..*rules }.withdraw(ask.amount, 0, balance),
    }
    .map_err(Refused::Rule)?;
    let mut plan = Plan::new();
    let mut lines = Vec::new();
    let line = |delta: i64, after: i64, kind: &str, detail: String| LedgerRow { account: ask.account, delta, balance_after: after, kind: kind.into(), other: ask.other.clone(), detail, ..Default::default() };
    let (after, held_after) = match ask.kind {
        Kind::Deposit => {
            plan.take(player.expect("a player"), CAPS, quote.debit).give(bank, CAPS, quote.credit);
            let detail = if quote.fee > 0 { format!("deposit {} (fee {})", quote.amount, quote.fee) } else { format!("deposit {}", quote.amount) };
            lines.push(line(quote.credit, balance + quote.credit, "deposit", detail));
            (balance + quote.credit, held.unwrap_or(0) - quote.debit)
        }
        Kind::Withdraw => {
            plan.take(bank, CAPS, quote.debit).give(player.expect("a player"), CAPS, quote.credit);
            lines.push(line(-quote.amount, balance - quote.amount, "withdraw", format!("withdraw {}", quote.amount)));
            if quote.fee > 0 {
                lines.push(line(-quote.fee, balance - quote.debit, "fee", format!("withdraw fee {}", quote.fee)));
            }
            (balance - quote.debit, held.unwrap_or(0) + quote.credit)
        }
        Kind::Give => {
            plan.give(bank, CAPS, quote.credit);
            lines.push(line(quote.credit, balance + quote.credit, "admin", format!("admin give {}", quote.credit)));
            (balance + quote.credit, 0)
        }
        Kind::Take => {
            plan.take(bank, CAPS, quote.debit);
            lines.push(line(-quote.debit, balance - quote.debit, "admin", format!("admin take {}", quote.debit)));
            (balance - quote.debit, 0)
        }
        Kind::Transfer(to) => {
            // One account to the other; the fee leaves the game.
            plan.take(bank, CAPS, quote.debit).give(Holder::Bank(to), CAPS, quote.credit);
            lines.push(line(-quote.amount, balance - quote.amount, SENT, format!("transfer {} to #{to}", quote.amount)));
            if quote.fee > 0 {
                lines.push(line(-quote.fee, balance - quote.debit, "fee", format!("transfer fee {}", quote.fee)));
            }
            let from = ask.account;
            let mut got = line(quote.credit, to_balance + quote.credit, RECEIVED, format!("transfer {} from #{from}", quote.credit));
            got.account = to;
            got.other = ask.from_name.clone();
            lines.push(got);
            (balance - quote.debit, held.unwrap_or(0))
        }
    };
    let done = Done { quote, balance: after, held: held_after, lines };
    let detail = format!("account {} ({}): {}", ask.account, ask.other, done.lines.iter().map(|l| l.detail.as_str()).collect::<Vec<_>>().join(", "));
    let mut cmd = Command::new(ask.kind.op(), &ask.who, detail, plan).keyed(ask.key).ledger(done.lines.clone());
    if let Some(r) = reply(&done) {
        cmd = cmd.reply(r);
    }
    for (s, b) in also(&done) {
        cmd = cmd.also(s, b);
    }
    match ops.execute(h, cmd) {
        Outcome::Done(_) => Ok(done),
        Outcome::Repeat(_) => Err(Refused::Repeat),
        Outcome::Refused(why) => Err(Refused::No(why.to_string())),
    }
}

/// An account named on the console (`<player>`): a player on the server (its number or
/// the start of its name), a kept character's name, or `#<id>`.
fn account_of(banks: &Banks, online: Option<u32>, who: &str) -> Result<u32, String> {
    if let Some(a) = online {
        return Ok(a);
    }
    banks.account_named(who).ok_or_else(|| format!("no character named {who:?} (a player on the server, a kept character's name, or #<id>)"))
}

/// A line of the journal as the console shows it.
fn ledger_text(l: &LedgerRow) -> String {
    format!("{:>+10}  = {:>10}  {:<9} {}{}", l.delta, l.balance_after, l.kind, l.detail, if l.other.is_empty() { String::new() } else { format!("  [{}]", l.other) })
}

/// A read on the database's thread, waited for ([`READ_WAIT`]).
fn read_db<T: Send + 'static>(store: Option<&nvf_store::StoreThread>, f: impl FnOnce(&nvf_store::Connection) -> Result<T, nvf_store::Error> + Send + 'static) -> Result<T, String> {
    let store = store.ok_or("the server has no database")?;
    let (tx, rx) = std::sync::mpsc::channel();
    store.read(move |db| drop(tx.send(f(db).map_err(|e| e.to_string()))));
    rx.recv_timeout(READ_WAIT).map_err(|_| "the database did not answer".to_string())?
}

/// What the console's `bank` command needs of the server.
pub(in crate::online) struct Console<'a, 'w> {
    pub ops: &'a mut Ops,
    pub kept: &'a mut crate::online::characters::Kept,
    pub world: Option<&'a mut fnv_sim::World<'w>>,
    pub actors: BTreeMap<SessionId, Option<fnv_sim::FormId>>,
    /// The session and account of the player `<player>` names, when it is on the server.
    pub online: Option<(SessionId, u32)>,
}

/// The console's `bank` commands (`help` lists them; B1's terminal commands are the
/// caller's): their answer's lines.
pub(in crate::online) fn command(args: &[&str], c: Console<'_, '_>) -> Result<Vec<String>, String> {
    let online = c.online.map(|o| o.1);
    let banks = &c.kept.banks;
    let words: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let w = |i: usize| words.get(i).map(String::as_str);
    let amount = |s: Option<&&str>| -> Result<i64, String> { s.and_then(|s| s.parse::<i64>().ok()).filter(|n| *n > 0).ok_or_else(|| "a number of caps above 0".to_string()) };
    match (w(0), args.len()) {
        (Some("stats"), 1) => {
            let s = settings();
            let total = banks.total();
            let n = banks.accounts().count();
            let frozen = banks.frozen.len();
            let fees = read_db(c.kept.store(), |db| {
                let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) - 86_400;
                db.query_row("SELECT COALESCE(-SUM(delta), 0) FROM bank_ledger WHERE kind = 'fee' AND at >= ?1", [since], |r| r.get::<_, i64>(0))
            });
            Ok(vec![
                shown(&s),
                format!("{n} accounts with caps, {total} caps in all; {frozen} frozen; terminals placed: {}", banks.placed.len()),
                match fees {
                    Ok(f) => format!("fees taken out of the game in the last 24 h: {f} caps"),
                    Err(e) => format!("fees of the last 24 h: not read ({e})"),
                },
            ])
        }
        (Some("check"), 1) => {
            let rows = read_db(c.kept.store(), nvf_store::bank_check_in)?;
            let pending = c.ops.unsaved();
            let mut out = Vec::new();
            let mut bad = 0;
            for r in &rows {
                let memory = banks.balance(r.account);
                if r.balance != r.ledger || (pending == 0 && memory != r.balance) {
                    bad += 1;
                    out.push(format!("  {} ({}): rows {} caps, journal sum {} over {} lines, server {}", banks.name_of(r.account), r.account, r.balance, r.ledger, r.lines, memory));
                }
            }
            out.insert(0, format!("bank check: {} accounts, {bad} that do not add up{}", rows.len(), if pending > 0 { format!(" ({pending} operations not yet kept: the server's balances not compared)") } else { String::new() }));
            Ok(out)
        }
        (Some("log"), 2..=3) => {
            let account = account_of(banks, online, args[1])?;
            let n: usize = args.get(2).map_or(Ok(10), |s| s.parse().map_err(|_| "bank log <player> [N]".to_string()))?;
            let rows = read_db(c.kept.store(), move |db| nvf_store::bank_ledger_in(db, account, n.clamp(1, 1000)))?;
            let mut out = vec![format!("{} ({account}): balance {}, its last {} lines (newest first)", banks.name_of(account), banks.balance(account), rows.len())];
            out.extend(rows.iter().map(ledger_text));
            Ok(out)
        }
        (Some("give" | "take"), 3..) => {
            let account = account_of(banks, online, args[1])?;
            let n = amount(args.get(2))?;
            let reason = if args.len() > 3 { args[3..].join(" ") } else { "no reason given".into() };
            let world = c.world.ok_or("no world yet")?;
            let name = banks.name_of(account);
            let kind = if w(0) == Some("give") { Kind::Give } else { Kind::Take };
            let ask = Ask { kind, amount: n, account, player: None, who: "admin".into(), other: reason.clone(), key: None, frozen: false, from_name: String::new() };
            if !c.kept.banks.loaded {
                return Err("the bank is closed: its accounts were not read from the database".into());
            }
            let mut live = super::ops::Live { world, kept: &mut *c.kept, actors: c.actors };
            match bank_op(c.ops, &mut live, &settings().rules, ask, |_| None) {
                Ok(done) => {
                    c.kept.banks.noted(&done.lines);
                    Ok(vec![format!("{} {n} caps {} {name}'s account ({reason}): balance {}", if kind == Kind::Give { "gave" } else { "took" }, if kind == Kind::Give { "to" } else { "from" }, done.balance)])
                }
                Err(why) => Err(why.to_string()),
            }
        }
        (Some("freeze" | "unfreeze"), 2..) => {
            let account = account_of(banks, online, args[1])?;
            let on = w(0) == Some("freeze");
            let reason = if args.len() > 2 { args[2..].join(" ") } else { "no reason given".into() };
            let name = banks.name_of(account);
            c.kept.banks.set_frozen(account, on);
            if let Some(store) = c.kept.store() {
                store.set_frozen(account, on, "admin", &reason);
            }
            Ok(vec![format!("{name}'s account ({account}) is {} ({reason})", if on { "frozen: no deposits or withdrawals until unfrozen" } else { "unfrozen" })])
        }
        (Some("vault"), 3) => {
            let account = account_of(banks, online, args[1])?;
            let bank = banks.bank_ids.iter().position(|b| b.eq_ignore_ascii_case(args[2])).map(|i| i as u16);
            let inv = bank.and_then(|b| banks.vault(account, b));
            let name = |f: fnv_sim::FormId| c.world.as_ref().and_then(|w| w.forms.get(f)).and_then(|b| b.name.clone().or(b.edid.clone())).unwrap_or_else(|| format!("{:08X}", f.0));
            let mut out = vec![format!("{} ({account}): vault at {}: {} stacks", banks.name_of(account), args[2], inv.map_or(0, |i| i.iter().count()))];
            for (f, e, n) in inv.into_iter().flat_map(|i| i.groups()) {
                out.push(format!("  {n} {} ({:08X}){}{}", name(f), f.0, e.condition.map_or(String::new(), |c| format!(", condition {:.0}%", c * 100.0)), if e.mods != 0 { format!(", mods {:#04x}", e.mods) } else { String::new() }));
            }
            Ok(out)
        }
        (Some(_), 1) if !matches!(w(0), Some("place" | "remove" | "terminals" | "plugin" | "vaults" | "bankers")) => {
            let account = account_of(banks, online, args[0])?;
            let mut out = vec![format!(
                "{} ({account}): balance {} caps{}",
                banks.name_of(account),
                banks.balance(account),
                if banks.frozen(account) { ", frozen" } else { "" }
            )];
            out.extend(banks.recent(account, 10).iter().map(ledger_text));
            for (bank, inv) in banks.vaults_of(account) {
                out.push(format!("  vault at {bank}: {} stacks (bank vault {} {bank})", inv.iter().count(), args[0]));
            }
            Ok(out)
        }
        _ => Err(USAGE.into()),
    }
}

/// The `bank` command's forms, for `help` and an error.
pub(in crate::online) const USAGE: &str = "bank <player> | bank log <player> [N] | bank give|take <player> <caps> [reason] | bank freeze|unfreeze <player> [reason] | bank vault <player> <bank> | bank check | bank stats | bank place [base] | bank remove | bank terminals | bank plugin | bank vault-place <player> [bank] | bank vault-remove <number> | bank vaults | bank bankers | bank banker <actor> [bank] | bank banker-remove <number>";

#[cfg(test)]
mod tests {
    //! The owner's checks of stage 4, for the bank (B0): a command heard twice, a failed
    //! write, a player gone before its answer, not enough caps, an account that would run
    //! over; the world and the database compared, not log lines.
    use super::*;
    use crate::online::server::ops::Holdings;
    use fnv_sim::inventory::Inventory;
    use fnv_sim::FormId;
    use std::sync::mpsc::Receiver;

    const ACCOUNT: u32 = 7;
    const STIM: u32 = 0x0001_5169;
    const P: SessionId = SessionId::new(1, 1);

    /// A player's caps, its bank account and a real database.
    struct World {
        player: Inventory,
        banks: Banks,
        name: Option<String>,
        store: Option<nvf_store::StoreThread>,
    }

    impl Holdings for World {
        fn inventory(&mut self, h: Holder) -> Option<&mut Inventory> {
            match h {
                Holder::Player(s) if s == P => Some(&mut self.player),
                Holder::Bank(a) => Some(self.banks.account_mut(a)),
                Holder::Vault(a, b) => Some(self.banks.vault_mut(a, b)),
                _ => None,
            }
        }
        fn known(&self, form: u32) -> bool {
            form == CAPS || form == STIM
        }
        fn owner(&self, h: Holder) -> Option<String> {
            match h {
                Holder::Player(_) => self.name.clone(),
                Holder::Bank(a) => Some(a.to_string()),
                Holder::Vault(a, b) => Some(self.banks.vault_owner(a, b)),
                Holder::Container(c) => Some(crate::online::stash::owner(c.0)),
            }
        }
        fn commit(&self, op: nvf_store::Operation) -> Option<Receiver<nvf_store::CommitAnswer>> {
            self.store.as_ref().map(|s| s.commit(op))
        }
        fn lies(&self, _: u32) -> bool {
            false
        }
        fn placed(&self, _: Holder) -> Option<nvf_store::PlacedRow> {
            None
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nvf-bank-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("server.sqlite3")
    }

    /// Benny with `caps` caps, kept, and an empty account.
    fn world(path: &std::path::Path, caps: i32) -> World {
        let mut store = nvf_store::Store::open(path).unwrap();
        store.save_character("Benny", &nvf_store::CharacterRow { state: b"{}".to_vec(), items: vec![nvf_store::ItemRow { form: CAPS, count: caps, ..Default::default() }], ..Default::default() }).unwrap();
        let mut player = Inventory::new();
        player.add(FormId(CAPS), caps);
        World { player, banks: Banks::default(), name: Some("Benny".into()), store: Some(nvf_store::StoreThread::spawn(store)) }
    }

    fn ask(kind: Kind, amount: i64, serial: u32) -> Ask {
        Ask { kind, amount, account: ACCOUNT, player: Some(P), who: "Benny".into(), other: "0xFF000100".into(), key: Some(Key { session: P, kind: "bank", serial }), frozen: false, from_name: String::new() }
    }

    fn settle(ops: &mut Ops, w: &mut World, live: impl Fn(SessionId) -> bool + Copy) -> Vec<(SessionId, Vec<u8>)> {
        let mut sent = Vec::new();
        for _ in 0..500 {
            ops.poll(w, live, |s, b| sent.push((s, b)));
            if ops.unsaved() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        sent
    }

    /// The database's caps of Benny and of the account, and the account's journal sum.
    fn kept(path: &std::path::Path) -> (i32, i64, i64) {
        let s = nvf_store::Store::open(path).unwrap();
        let held = s.items_of(nvf_store::OWNER_CHARACTER, "Benny").unwrap().iter().filter(|r| r.form == CAPS).map(|r| r.count).sum();
        let check = s.bank_check().unwrap();
        let c = check.iter().find(|c| c.account == ACCOUNT);
        (held, c.map_or(0, |c| c.balance), c.map_or(0, |c| c.ledger))
    }

    fn rules() -> Rules {
        Rules::default()
    }

    /// A deposit and a withdrawal with its fee: both sides and the lines, in the world and
    /// the database; the answer only once kept.
    #[test]
    fn a_deposit_and_a_withdrawal_keep_both_sides_and_the_journal() {
        let path = temp("both");
        let mut w = world(&path, 500);
        let mut ops = Ops::default();
        let d = bank_op(&mut ops, &mut w, &rules(), ask(Kind::Deposit, 300, 1), |d| Some(format!("in {}", d.balance).into_bytes())).unwrap();
        assert_eq!((d.balance, d.held), (300, 200));
        let wd = bank_op(&mut ops, &mut w, &rules(), ask(Kind::Withdraw, 100, 2), |d| Some(format!("out {}", d.balance).into_bytes())).unwrap();
        assert_eq!((wd.quote.fee, wd.balance, wd.held), (2, 198, 300));
        assert_eq!(wd.lines.iter().map(|l| (l.delta, l.balance_after)).collect::<Vec<_>>(), [(-100, 200), (-2, 198)]);
        let sent = settle(&mut ops, &mut w, |_| true);
        assert_eq!(sent, vec![(P, b"in 300".to_vec()), (P, b"out 198".to_vec())]);
        assert_eq!((w.player.count(FormId(CAPS)), w.banks.balance(ACCOUNT)), (300, 198));
        assert_eq!(kept(&path), (300, 198, 198), "the database as the world, the journal summing to the balance");
    }

    /// Check 1: the same command heard twice is made once.
    #[test]
    fn a_command_heard_twice_is_made_once() {
        let path = temp("twice");
        let mut w = world(&path, 500);
        let mut ops = Ops::default();
        assert!(bank_op(&mut ops, &mut w, &rules(), ask(Kind::Deposit, 100, 5), |_| None).is_ok());
        assert_eq!(bank_op(&mut ops, &mut w, &rules(), ask(Kind::Deposit, 100, 5), |_| None), Err(Refused::Repeat));
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((w.player.count(FormId(CAPS)), w.banks.balance(ACCOUNT)), (400, 100));
        assert_eq!(kept(&path), (400, 100, 100));
        assert_eq!(nvf_store::Store::open(&path).unwrap().bank_ledger(ACCOUNT, 10).unwrap().len(), 1);
    }

    /// Check 2: the database fails to write: the operation stands in the world, the player
    /// is not told, the database has neither side nor a line; written again, it is kept
    /// once, as the world is then.
    #[test]
    fn a_failed_write_keeps_neither_side_until_it_is_kept_once() {
        let path = temp("fail");
        let mut w = world(&path, 500);
        let mut ops = Ops::default();
        let side = nvf_store::Connection::open(&path).unwrap();
        side.execute_batch("CREATE TRIGGER no_ops BEFORE INSERT ON operations BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        assert!(bank_op(&mut ops, &mut w, &rules(), ask(Kind::Deposit, 200, 1), |_| Some(b"done".to_vec())).is_ok());
        let mut sent = Vec::new();
        for _ in 0..200 {
            ops.poll(&mut w, |_| true, |s, b| sent.push((s, b)));
            if ops.failed > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ops.failed > 0 && sent.is_empty(), "not told before it is kept");
        assert_eq!(kept(&path), (500, 0, 0), "a crash now: the caps on the character, none in the bank");
        side.execute_batch("DROP TRIGGER no_ops;").unwrap();
        let until = std::time::Instant::now() + super::super::ops::RETRY_MAX;
        while ops.unsaved() > 0 && std::time::Instant::now() < until {
            ops.poll(&mut w, |_| true, |s, b| sent.push((s, b)));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(sent, vec![(P, b"done".to_vec())]);
        assert_eq!(kept(&path), (300, 200, 200), "kept once, both sides and the line");
    }

    /// Check 3: the player gone before its answer: the operation stands, nobody is told.
    #[test]
    fn a_player_gone_before_its_answer_keeps_the_operation() {
        let path = temp("gone");
        let mut w = world(&path, 500);
        let mut ops = Ops::default();
        assert!(bank_op(&mut ops, &mut w, &rules(), ask(Kind::Deposit, 50, 1), |_| Some(b"done".to_vec())).is_ok());
        ops.forget(P);
        let sent = settle(&mut ops, &mut w, |s| s == SessionId::new(1, 2));
        assert!(sent.is_empty());
        assert_eq!(kept(&path), (450, 50, 50));
    }

    /// Checks 4 and 5: not enough caps (in the pocket, in the account with its fee), an
    /// account that would run over its ceiling, a frozen account, no account: refused,
    /// nothing changed.
    #[test]
    fn what_is_not_there_or_would_run_over_is_refused() {
        let path = temp("refused");
        let mut w = world(&path, 500);
        let mut ops = Ops::default();
        let r = Rules { max_balance: 400, ..rules() };
        let no = |x: Result<Done, Refused>| matches!(x, Err(Refused::No(_) | Refused::Rule(_) | Refused::Frozen));
        assert!(no(bank_op(&mut ops, &mut w, &r, ask(Kind::Deposit, 600, 1), |_| None)), "more than held");
        assert!(no(bank_op(&mut ops, &mut w, &r, ask(Kind::Withdraw, 1, 2), |_| None)), "an empty account");
        assert!(bank_op(&mut ops, &mut w, &r, ask(Kind::Deposit, 400, 3), |_| None).is_ok());
        assert!(no(bank_op(&mut ops, &mut w, &r, ask(Kind::Deposit, 1, 4), |_| None)), "past the ceiling");
        assert!(no(bank_op(&mut ops, &mut w, &r, ask(Kind::Withdraw, 400, 5), |_| None)), "the fee is not there");
        assert!(no(bank_op(&mut ops, &mut w, &r, Ask { frozen: true, ..ask(Kind::Withdraw, 10, 6) }, |_| None)), "frozen");
        assert!(no(bank_op(&mut ops, &mut w, &r, Ask { account: 0, ..ask(Kind::Deposit, 10, 7) }, |_| None)), "no account");
        assert!(no(bank_op(&mut ops, &mut w, &r, ask(Kind::Deposit, 0, 8), |_| None)), "no amount");
        // An admin's operation goes on a frozen account; its take refuses what is not there.
        let admin = |kind, n| Ask { kind, amount: n, account: ACCOUNT, player: None, who: "admin".into(), other: "test".into(), key: None, frozen: true, from_name: String::new() };
        assert!(bank_op(&mut ops, &mut w, &r, admin(Kind::Take, 150), |_| None).is_ok());
        assert!(no(bank_op(&mut ops, &mut w, &r, admin(Kind::Take, 300), |_| None)));
        assert!(no(bank_op(&mut ops, &mut w, &r, admin(Kind::Give, 200), |_| None)), "past the ceiling, an admin's too");
        settle(&mut ops, &mut w, |_| true);
        assert_eq!((w.player.count(FormId(CAPS)), w.banks.balance(ACCOUNT)), (100, 250));
        assert_eq!(kept(&path), (100, 250, 250));
    }

    /// §26.83: a put in a vault and a take out of it, each one operation kept with the
    /// character's rows; another bank's vault and another character's are others; a copy
    /// heard again is not made again; read back after a restart. A write under way (the
    /// server killed before its answer) keeps both sides or neither: the database's sum
    /// is the same.
    #[test]
    fn a_vault_is_each_characters_own_at_each_bank_and_kept_once() {
        use crate::online::stash::stash_move;
        let path = temp("vault");
        let mut w = world(&path, 100);
        w.player.add(FormId(STIM), 5);
        let mut ops = Ops::default();
        let (primm, freeside) = (w.banks.bank_no("NVFBankVaultPrimm"), w.banks.bank_no("NVFBankVaultFreeside"));
        let key = |serial| Some(Key { session: P, kind: "stash", serial });
        let vault = Holder::Vault(ACCOUNT, primm);
        let (done, _, why) = stash_move(&mut ops, &mut w, key(1), "Benny", (P, true), (vault, 0xFF00_0100, STIM, 3), Ok(()));
        assert_eq!((done, why.as_str()), (3, ""));
        let (again, _, _) = stash_move(&mut ops, &mut w, key(1), "Benny", (P, true), (vault, 0xFF00_0100, STIM, 3), Ok(()));
        assert_eq!(again, 0, "heard again: not made again");
        settle(&mut ops, &mut w, |_| true);
        let held = |w: &World, a, b| w.banks.vault(a, b).map_or(0, |i| i.count(FormId(STIM)));
        assert_eq!((w.player.count(FormId(STIM)), held(&w, ACCOUNT, primm), held(&w, ACCOUNT, freeside), held(&w, 9, primm)), (2, 3, 0, 0));
        let (took, _, _) = stash_move(&mut ops, &mut w, key(2), "Benny", (P, false), (vault, 0xFF00_0100, STIM, 1), Ok(()));
        assert_eq!(took, 1);
        settle(&mut ops, &mut w, |_| true);
        // Kept: the character's rows and the vault's, read back as a restart reads them.
        let db = |path: &std::path::Path| {
            let s = nvf_store::Store::open(path).unwrap();
            let n = |rows: Vec<nvf_store::ItemRow>| rows.iter().filter(|r| r.form == STIM).map(|r| r.count).sum::<i32>();
            (n(s.items_of(nvf_store::OWNER_CHARACTER, "Benny").unwrap()), n(s.items_of(nvf_store::OWNER_VAULT, "7:NVFBankVaultPrimm").unwrap()))
        };
        assert_eq!(db(&path), (3, 2));
        let mut b = Banks::default();
        b.load(&nvf_store::Store::open(&path).unwrap()).unwrap();
        let p = b.bank_no("nvfbankvaultprimm");
        assert_eq!(b.vault(ACCOUNT, p).map(|i| i.count(FormId(STIM))), Some(2));
        // A put whose write is under way: whatever the database has, both sides or neither.
        let (done, _, _) = stash_move(&mut ops, &mut w, key(3), "Benny", (P, true), (vault, 0xFF00_0100, STIM, 2), Ok(()));
        assert_eq!(done, 2);
        let (c, v) = db(&path);
        assert_eq!(c + v, 5, "no dupe while the write is under way: ({c}, {v})");
        settle(&mut ops, &mut w, |_| true);
        assert_eq!(db(&path), (1, 4));
    }

    /// §26.100: a banker's bank by its Editor ID, by its cell, by a `[bank] bankers`
    /// entry; the name a bank shows; the keys read.
    #[test]
    fn a_bankers_bank_comes_from_its_editor_id_or_its_cell() {
        assert_eq!(bank_of_banker_edid("NVFBankerPrimm").as_deref(), Some("NVFBankVaultPrimm"));
        assert_eq!(bank_of_banker_edid("nvfbankerNovac").as_deref(), Some("NVFBankVaultNovac"));
        assert_eq!(bank_of_banker_edid("NVFBanker"), None, "the plugin's base: its cell's bank");
        assert_eq!(bank_of_banker_edid("bankcashier"), None);
        assert_eq!(bank_of_banker_edid("NVFBankVaultPrimm"), None);
        assert_eq!(bank_of_cell("banknovac"), "NVFBankVaultBanknovac");
        assert_eq!(bank_of_cell("bank"), "NVFBankVaultBank");
        assert_eq!(banker_entry("bankcashier"), ("bankcashier".into(), None));
        assert_eq!(banker_entry(" bankcashier = NVFBankVaultPrimm "), ("bankcashier".into(), Some("NVFBankVaultPrimm".into())));
        let one = |k: &str, v: &str| (k.to_string(), crate::server_config::Val::One(v.into()));
        let many = |k: &str, v: &[&str]| (k.to_string(), crate::server_config::Val::Many(v.iter().map(|s| s.to_string()).collect()));
        let s = settings_from(&[one("name", "Mojave Credit Union"), many("bankers", &["bankcashier"]), many("bank-names", &["NVFBankVaultBank=Goodsprings Savings"]), one("banker-cell-vaults", "off")]).unwrap();
        assert_eq!((s.bankers.len(), s.banker_cell_vaults), (1, false));
        assert_eq!(bank_shown("nvfbankvaultbank", Some("Goodsprings Bank"), &s), "Goodsprings Savings");
        assert_eq!(bank_shown("NVFBankVaultBanknovac", Some("Novac Bank"), &s), "Novac Bank");
        assert_eq!(bank_shown("NVFBankVaultBankfreeside", None, &s), "Mojave Credit Union");
        assert!(settings_from(&[many("bank-names", &["no equals sign"])]).is_err());
    }

    /// §26.100: two players at one banker's bank: one bank, each its own vault; another
    /// bank's vault is another.
    #[test]
    fn one_bankers_bank_is_each_players_own_vault() {
        let mut b = Banks::default();
        let bank = bank_of_cell("bank");
        let n = b.bank_no(&bank);
        assert_eq!(b.bank_no("nvfbankvaultbank"), n, "one bank, any case");
        b.vault_mut(1, n).add(FormId(STIM), 3);
        assert_eq!(b.vault(2, n).map(|i| i.count(FormId(STIM))), None);
        let novac = b.bank_no("NVFBankVaultBanknovac");
        assert_ne!(novac, n);
        assert_eq!(b.vault(1, novac).map(|i| i.count(FormId(STIM))), None);
        assert_eq!((b.vault_owner(1, n), b.vault_owner(2, n)), ("1:NVFBankVaultBank".into(), "2:NVFBankVaultBank".into()));
        b.cell_vaults.insert(0x0300_0931, bank.clone());
        assert_eq!(b.extra_vault(0x0300_0931), Some(bank.as_str()));
        assert_eq!(b.extra_vault(0x0300_0930), None);
    }

    /// B2: a transfer to an account whose player is away (only its account here): one
    /// operation, the fee out of the game, both journals, the recipient's notice only once
    /// kept and only once; to itself, more than it holds, frozen: refused, nothing moved.
    #[test]
    fn a_transfer_moves_caps_between_accounts_once() {
        const TO: u32 = 9;
        const Q: SessionId = SessionId::new(2, 1);
        let path = temp("transfer");
        let mut w = world(&path, 500);
        let mut ops = Ops::default();
        let r = rules();
        assert!(bank_op(&mut ops, &mut w, &r, ask(Kind::Deposit, 300, 1), |_| None).is_ok());
        let send = |serial| Ask { from_name: "#7 Benny".into(), other: "#9 Cass".into(), ..ask(Kind::Transfer(TO), 100, serial) };
        let done = bank_op_also(&mut ops, &mut w, &r, send(2), |_| Some(b"sent".to_vec()), |_| vec![(Q, b"got".to_vec())]).unwrap();
        assert_eq!((done.quote.fee, done.balance, w.banks.balance(ACCOUNT), w.banks.balance(TO)), (2, 198, 198, 100));
        assert_eq!(done.lines.iter().map(|l| (l.account, l.delta, l.kind.as_str())).collect::<Vec<_>>(), vec![(ACCOUNT, -100, SENT), (ACCOUNT, -2, "fee"), (TO, 100, RECEIVED)]);
        // Heard again: not made again, no second notice.
        assert_eq!(bank_op_also(&mut ops, &mut w, &r, send(2), |_| None, |_| vec![(Q, b"got".to_vec())]), Err(Refused::Repeat));
        let sent = settle(&mut ops, &mut w, |_| true);
        assert_eq!(sent.iter().filter(|(s, _)| *s == Q).count(), 1, "the recipient told once, once kept");
        assert!(sent.iter().any(|(s, b)| *s == P && b == b"sent"));
        // Refused: to itself, more than the account holds, a frozen sender.
        assert_eq!(bank_op(&mut ops, &mut w, &r, Ask { kind: Kind::Transfer(ACCOUNT), ..send(3) }, |_| None), Err(Refused::ToSelf));
        assert!(matches!(bank_op(&mut ops, &mut w, &r, Ask { amount: 197, ..send(4) }, |_| None), Err(Refused::Rule(_))));
        assert_eq!(bank_op(&mut ops, &mut w, &r, Ask { frozen: true, ..send(5) }, |_| None), Err(Refused::Frozen));
        assert_eq!((w.banks.balance(ACCOUNT), w.banks.balance(TO)), (198, 100));
        let s = nvf_store::Store::open(&path).unwrap();
        let check = s.bank_check().unwrap();
        assert!(check.iter().all(|c| c.balance == c.ledger), "{check:?}");
        assert_eq!(check.iter().find(|c| c.account == TO).map(|c| c.balance), Some(100));
        // The limit's count reads back after a restart.
        assert_eq!(s.bank_lines_since(SENT, 0).unwrap().iter().map(|l| -l.delta).sum::<i64>(), 100);
        let mut b = Banks::default();
        b.load(&s).unwrap();
        assert_eq!((b.sent_within(ACCOUNT, 86_400), b.recipients(ACCOUNT)), ((100, 1), vec![TO]));
    }

    /// §26.83: caps, a quest item, a stack over the limit and weight over it are refused;
    /// more of a stack it holds is not a new stack.
    #[test]
    fn a_vault_refuses_caps_quest_items_and_too_much() {
        let s = Settings { vault_stacks: 2, vault_weight: 10.0, ..Settings::default() };
        let mut inv = Inventory::new();
        let w = |f: u32| if f == 0x100 { 4.0 } else { 1.0 };
        assert_eq!(vault_refusal(&inv, CAPS, 5, false, w, &s), Some("bank.vault-caps"));
        assert_eq!(vault_refusal(&inv, 0x200, 1, true, w, &s), Some("bank.vault-quest"));
        assert_eq!(vault_refusal(&inv, 0x100, 3, false, w, &s), Some("bank.vault-weight"));
        assert_eq!(vault_refusal(&inv, 0x100, 2, false, w, &s), None);
        inv.add(FormId(0x100), 2);
        inv.add(FormId(0x200), 1);
        assert_eq!(vault_refusal(&inv, 0x300, 1, false, w, &s), Some("bank.vault-stacks"));
        assert_eq!(vault_refusal(&inv, 0x200, 1, false, w, &s), None, "more of a stack it holds");
        assert_eq!(vault_refusal(&inv, 0x200, 2, false, w, &s), Some("bank.vault-weight"));
    }

    #[test]
    fn the_bank_section_reads_its_keys() {
        use crate::server_config::Val;
        let one = |k: &str, v: &str| (k.to_string(), Val::One(v.into()));
        let s = settings_from(&[one("name", "Primm Savings"), one("withdraw_fee", "3"), one("fee-min", "2"), one("max-balance", "5000"), one("no-combat", "off"), ("terminals".into(), Val::Many(vec!["0x0012ABCD".into(), "MyTerm".into()]))]).unwrap();
        assert_eq!(s.name, "Primm Savings");
        assert_eq!((s.rules.withdraw_fee, s.rules.transfer_fee, s.rules.deposit_fee), (Fee { basis: 300, min: 2 }, Fee { basis: 200, min: 2 }, Fee::NONE));
        assert_eq!((s.rules.max_balance, s.rules.no_combat, s.terminals.len()), (5000, false, 2));
        assert_eq!(settings_from(&[]).unwrap(), Settings::default());
        assert!(settings_from(&[one("withdraw-fee", "200")]).is_err());
        assert!(settings_from(&[one("interest", "1")]).unwrap_err().contains("unknown key"));
        assert!(settings_from(&[one("max-balance", "0")]).is_err());
    }
}
