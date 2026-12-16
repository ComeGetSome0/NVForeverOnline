//! An online server's accounts (private fork, docs/design/online-server.md §17.2, phase
//! A1): a player logs in (or registers) before the server keeps its character, which then
//! belongs to the account and goes by its name (`online::characters`).
//!
//! - **The client** logs in with the account its log-in screen takes
//!   (`nvf_play::account_screen`, shown once the server has welcomed it and again after a
//!   refusal), or the one the command line names (`--account`, `--register` to make it,
//!   the password in `NVF_ACCOUNT_PASSWORD`, never on the command line: a restarted game's
//!   command line goes to the log). It sends `nvf_net::repl::Account::LogIn` (or
//!   `Register`) on the encrypted link, again after a server that started again welcomes
//!   it anew.
//! - **The name** (§26.10): asked for once, at registration. The account's name is the
//!   player's and its character's: the server calls the player by it from the log-in on
//!   (its list of names, chat, its window), whatever its game says; the client puts it on
//!   its own player.
//! - **The server** answers once the store's thread has checked it (Argon2id, off the
//!   frame): the account's name as kept, or why not. One session per account: the
//!   account is held by the player's session from the moment its password is being
//!   checked (`nvf_net::sessions::Sessions::reserve`), so a second log-in to it meanwhile
//!   is refused, and the answer is taken only for that very session (its slot may have a
//!   new player by then: `online::server::sessions`, §26.43). Limits
//!   [design: §17.2's "a few registrations per address per hour, and a pause after failed
//!   log-ins"]: [`REGISTER_PER_HOUR`] registrations per address an hour; after
//!   [`FAILS_BEFORE_PAUSE`] failed log-ins of an account or from an address, [`PAUSE`] of
//!   refusals; the server's own PC (a loopback address) makes accounts unlimited. Each registration, log-in and refusal is in the audit, never the password.
//! - **Its plugins first** (`online::plugins`, §26.6, §26.14): the client logs in only once
//!   its plugins are the server's (`online::plugin_sync`), and its list, with each file's
//!   size and SHA-256, goes before the log-in. A log-in or a registration from a game
//!   whose list is not the server's is refused with what differs, and that game is sent
//!   away [`KICK_AFTER`] later. The server's own netbots have no game: they are let through
//!   (`NetBot<n>` from this PC, with the password only its `bots` command knows).
//! - **Before log-in** (online-server.md §26.2) the gate drops a player's movement and
//!   actions (`online::server::gate`), and its link lets it in (`nvf_net::net::Session::
//!   admit`: nobody hears it nor it anyone before) only once the server keeps a character
//!   for it. A
//!   player still logged in to no account [`Accounts::set_login_within`] after it joined
//!   (`--login-seconds`, `login-seconds` in server.toml, 180 by default) is sent away, so
//!   an idle or forged connection does not keep a player's place.
//!
//! Not yet [design, A1's later steps]: a log-in screen, a kept log-in token, invite codes
//! and closed registration (`server.toml`), refused words in names, several characters an
//! account. Log: `accounts: ...`.

use bevy::prelude::*;
use nvf_net::repl::Account;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::mpsc::Receiver;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The client's account, from the command line and the environment (main).
#[derive(Clone)]
pub(crate) struct Client {
    pub(crate) name: String,
    pub(crate) password: String,
    pub(crate) register: bool,
}

pub(crate) static CLIENT: OnceLock<Option<Client>> = OnceLock::new();

/// The command line's account and its password, for a run started again with the server's
/// plugins (`online::plugin_sync`): its `--account` stays on the command line, the
/// password goes in the new run's environment.
pub(super) fn client_password() -> Option<String> {
    CLIENT.get().cloned().flatten().map(|c| c.password)
}

/// Note the client's account (main, at start): `--account`, `--register`, and the
/// password from `NVF_ACCOUNT_PASSWORD` (taken out of the environment, so a game it starts
/// does not see it).
pub fn set_client(name: Option<&str>, register: bool) {
    let password = std::env::var("NVF_ACCOUNT_PASSWORD").ok();
    std::env::remove_var("NVF_ACCOUNT_PASSWORD");
    let client = match (name, password) {
        (Some(n), Some(p)) => Some(Client { name: n.to_string(), password: p, register }),
        (Some(n), None) => {
            eprintln!("accounts: --account {n} needs its password in NVF_ACCOUNT_PASSWORD; not logged in");
            None
        }
        _ => None,
    };
    let _ = CLIENT.set(client);
}

/// A check under way on the store's thread, for the session its ticket names.
pub(crate) struct Pending {
    pub(crate) ticket: nvf_net::sessions::Ticket,
    pub(crate) register: bool,
    pub(crate) name: String,
    pub(crate) answer: Mutex<Receiver<nvf_store::AccountAnswer>>,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Accounts {
    /// The server: checks under way (the accounts logged in to are the sessions',
    /// `OnlineState::sessions`).
    pub(crate) pending: Vec<Pending>,
    /// The server: registrations by address (when), failed log-ins by account and by
    /// address (how many, the last).
    pub(crate) registered: BTreeMap<IpAddr, Vec<Instant>>,
    pub(crate) fails: BTreeMap<String, (u32, Instant)>,
    pub(crate) fails_from: BTreeMap<IpAddr, (u32, Instant)>,
    /// The server: players told they need an account (once each).
    told: std::collections::BTreeSet<nvf_net::sessions::SessionId>,
    /// The client: its log-in was sent (since the last welcome) and its answer; the
    /// account it logs in with (the command line's, else the log-in screen's).
    pub(crate) sent: bool,
    pub(crate) creds: Option<Client>,
    pub(crate) creds_read: bool,
    /// New characters' sheets and their answers heard, for `online::creation`.
    pub(crate) sheets: Vec<(nvf_net::sessions::SessionId, Account)>,
    pub answered: Option<Result<String, String>>,
    /// The server: how long a player may stay logged in to no account (module notes), and
    /// when each player joined.
    pub(crate) login_within: Option<Duration>,
    pub(crate) joined: BTreeMap<nvf_net::sessions::SessionId, Instant>,
    /// The server: the plugins' lists under way, and what each player's says of its game:
    /// the same as the server's, or why not (`online::plugins`).
    pub(crate) plugin_parts: nvf_net::parts::Reassembly<nvf_net::sessions::SessionId>,
    pub(crate) plugins: BTreeMap<nvf_net::sessions::SessionId, Result<(), String>>,
    /// The server: players whose plugins were refused, sent away at this time.
    pub(crate) kick_at: BTreeMap<nvf_net::sessions::SessionId, Instant>,
    /// The client: the number of its list last sent.
    pub(crate) plugins_serial: u32,
}

/// The netbots' accounts (`netbot.rs`): only they log in without a list of plugins, from
/// this PC.
pub(crate) fn netbot(name: &str, from: Option<IpAddr>) -> bool {
    from.is_some_and(|a| a.is_loopback()) && name.strip_prefix("NetBot").is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// The server: whether session `s` is one of its own netbots (`authority` does not judge
/// where they stand: they are put round the world to load it).
pub(super) fn is_netbot(sessions: &super::Sessions, s: nvf_net::sessions::SessionId, from: Option<std::net::SocketAddr>) -> bool {
    sessions.name(s).is_some_and(|n| netbot(n, from.map(|a| a.ip())))
}

impl Accounts {
    /// A closed session's share (`online::server::sessions::release`): its check under
    /// way (its answer, should it come, is for nobody), its plugins' word, its times.
    pub(super) fn forget(&mut self, s: nvf_net::sessions::SessionId) {
        self.pending.retain(|p| p.ticket.session != s);
        self.told.remove(&s);
        self.plugins.remove(&s);
        self.plugin_parts.retain(|id| id != s);
        self.kick_at.remove(&s);
        self.joined.remove(&s);
        self.sheets.retain(|(id, _)| *id != s);
    }

    /// The client was welcomed anew (a server that started again knows it no more): it
    /// logs in again.
    pub(super) fn welcomed_again(&mut self) {
        self.sent = false;
        self.answered = None;
    }

    /// The client: the account it is logged in to.
    pub(super) fn name(&self) -> Option<&str> {
        self.answered.as_ref()?.as_deref().ok()
    }

    /// The sheets heard since last asked (`online::creation`).
    pub(super) fn take_sheets(&mut self) -> Vec<(nvf_net::sessions::SessionId, Account)> {
        std::mem::take(&mut self.sheets)
    }

    /// The server: how long a player may stay logged in to no account, seconds (0: no
    /// limit; module notes).
    pub(super) fn set_login_within(&mut self, secs: u32) {
        self.login_within = (secs > 0).then(|| Duration::from_secs(u64::from(secs)));
    }

    /// Whether player `id` should be told it needs an account (the first time only).
    pub(super) fn tell_needs_account(&mut self, s: nvf_net::sessions::SessionId) -> bool {
        self.told.insert(s)
    }

    /// The server: player `id`, logged in to no account, is fetching the server's plugins
    /// (`online::plugin_sync`): its time to log in starts again.
    pub(super) fn busy(&mut self, s: nvf_net::sessions::SessionId, now: Instant) {
        self.joined.insert(s, now);
    }
}
