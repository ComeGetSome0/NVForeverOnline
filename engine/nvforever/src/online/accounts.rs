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

use super::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Account};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Registrations an address may make an hour.
pub const REGISTER_PER_HOUR: usize = 3;
/// Failed log-ins (of an account, or from an address) before a pause.
pub const FAILS_BEFORE_PAUSE: u32 = 5;
/// How long log-ins are refused after that.
pub const PAUSE: Duration = Duration::from_secs(60);
/// A game whose plugins are refused is sent away this long after its refusal went, so the
/// words reach it first.
pub const KICK_AFTER: Duration = Duration::from_secs(3);

/// The client's account, from the command line and the environment (main).
#[derive(Clone)]
struct Client {
    name: String,
    password: String,
    register: bool,
}

static CLIENT: OnceLock<Option<Client>> = OnceLock::new();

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
struct Pending {
    ticket: nvf_net::sessions::Ticket,
    register: bool,
    name: String,
    answer: Mutex<Receiver<nvf_store::AccountAnswer>>,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Accounts {
    /// The server: checks under way (the accounts logged in to are the sessions',
    /// `OnlineState::sessions`).
    pending: Vec<Pending>,
    /// The server: registrations by address (when), failed log-ins by account and by
    /// address (how many, the last).
    registered: BTreeMap<IpAddr, Vec<Instant>>,
    fails: BTreeMap<String, (u32, Instant)>,
    fails_from: BTreeMap<IpAddr, (u32, Instant)>,
    /// The server: players told they need an account (once each).
    told: std::collections::BTreeSet<nvf_net::sessions::SessionId>,
    /// The client: its log-in was sent (since the last welcome) and its answer; the
    /// account it logs in with (the command line's, else the log-in screen's).
    sent: bool,
    creds: Option<Client>,
    creds_read: bool,
    /// New characters' sheets and their answers heard, for `online::creation`.
    sheets: Vec<(nvf_net::sessions::SessionId, Account)>,
    pub answered: Option<Result<String, String>>,
    /// The server: how long a player may stay logged in to no account (module notes), and
    /// when each player joined.
    login_within: Option<Duration>,
    joined: BTreeMap<nvf_net::sessions::SessionId, Instant>,
    /// The server: the plugins' lists under way, and what each player's says of its game:
    /// the same as the server's, or why not (`online::plugins`).
    plugin_parts: nvf_net::parts::Reassembly<nvf_net::sessions::SessionId>,
    plugins: BTreeMap<nvf_net::sessions::SessionId, Result<(), String>>,
    /// The server: players whose plugins were refused, sent away at this time.
    kick_at: BTreeMap<nvf_net::sessions::SessionId, Instant>,
    /// The client: the number of its list last sent.
    plugins_serial: u32,
}

/// The netbots' accounts (`netbot.rs`): only they log in without a list of plugins, from
/// this PC.
fn netbot(name: &str, from: Option<IpAddr>) -> bool {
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

/// Whether `fails` pauses log-ins now.
fn paused(fails: Option<&(u32, Instant)>, now: Instant) -> bool {
    fails.is_some_and(|(n, last)| *n >= FAILS_BEFORE_PAUSE && now.duration_since(*last) < PAUSE)
}

fn fail(map: &mut BTreeMap<String, (u32, Instant)>, key: &str, now: Instant) {
    let e = map.entry(key.to_ascii_lowercase()).or_insert((0, now));
    if now.duration_since(e.1) >= PAUSE {
        e.0 = 0;
    }
    e.0 += 1;
    e.1 = now;
}

/// The server, each frame (module notes).
pub fn accounts_server(mut online_state: ResMut<OnlineState>, chars: Res<crate::online::ServerCharacters>, mut sessions: ResMut<crate::online::Sessions>, mut scripts: Option<NonSendMut<super::scripting::Scripts>>) {
    let chars = &*chars;
    let online_state = &mut *online_state;
    let (sheets, heard): (Vec<_>, Vec<_>) = std::mem::take(&mut online_state.repl.account_in).into_iter().partition(|(_, m)| matches!(m, Account::SheetPart { .. } | Account::SheetAnswer { .. }));
    sessions.accounts.sheets.extend(sheets);
    if online_state.link.is_none() {
        sessions.accounts = Accounts::default();
        return;
    }
    let now = Instant::now();
    // Sessions to send away, once the accounts are let go (`sessions::kick`).
    let mut kicks: Vec<(nvf_net::sessions::SessionId, String)> = Vec::new();
    {
        let all = &mut *sessions;
        let (st, sessions) = (&mut all.accounts, &all.table);
        // Games whose plugins were refused, once their refusal had time to reach them.
        let due: Vec<nvf_net::sessions::SessionId> = st.kick_at.iter().filter(|(_, at)| now >= **at).map(|(s, _)| *s).collect();
        for s in due {
            st.kick_at.remove(&s);
            if sessions.live(s) {
                info!("accounts: player {} was sent away: its plugins are not the server's", s.slot());
                kicks.push((s, "its plugins are not the server's".into()));
            }
        }
        // A player logged in to no account in time is sent away (module notes).
        for e in sessions.iter().filter(|e| e.closing.is_none()) {
            let id = e.id.slot();
            let since = *st.joined.entry(e.id).or_insert(now);
            let waiting = e.phase != nvf_net::sessions::Phase::Connected || e.checking.is_some();
            if let Some(within) = st.login_within.filter(|w| !waiting && now.duration_since(since) >= *w) {
                info!("accounts: player {id} was logged in to no account {} s after it joined: sent away", within.as_secs());
                kicks.push((e.id, format!("logged in to no account {} s after it joined", within.as_secs())));
                st.joined.remove(&e.id);
            }
        }
    }
    for (s, why) in kicks {
        super::sessions::kick(online_state, &mut sessions, s, &why);
    }
    // The database not open yet (a server starting, its players back at once): what they
    // sent waits for it. Before, it was thrown away here, and players welcomed by a server
    // that had just started again stayed logged in to no account until they were sent
    // away (online-server.md §26.50, seen live).
    let Some(store) = chars.characters.store() else {
        online_state.repl.account_in.splice(0..0, heard);
        return;
    };
    let Some(link) = online_state.link.as_ref() else { return };
    let all = &mut *sessions;
    let (st, sessions) = (&mut all.accounts, &mut all.table);
    // The address of a session's player, as the link has it now (that session's only).
    let ip = |s: nvf_net::sessions::SessionId| link.for_session(s, |l| l.peer_addr(s.slot())).flatten().map(|a| a.ip());
    // Log-ins that wait for a session's end (below).
    let mut later: Vec<(nvf_net::sessions::SessionId, Account)> = Vec::new();
    for (id, m) in heard {
        // The session these came from (its leaving released what it had not read).
        let Some(sid) = sessions.if_live(id) else { continue };
        let refuse = |why: &str| link.send_to(sid, repl::pack_account(&Account::Answer { name: String::new(), why: why.to_string() }));
        let register = matches!(m, Account::Register { .. });
        match m {
            Account::Register { name, password, lang } | Account::LogIn { name, password, lang } => {
                let from = ip(sid);
                // The language the server's own pages are written in for it (§26.59).
                online_state.langs.insert(sid, super::lang::normal(&lang));
                // Its plugins first (module notes).
                if !netbot(&name, from) {
                    let why = match st.plugins.get(&sid) {
                        Some(Ok(())) => None,
                        Some(Err(why)) => Some(why.clone()),
                        None => Some("your game did not say which plugins it loads: update it".to_string()),
                    };
                    if let Some(why) = why {
                        info!("accounts: player {}'s {} as {name:?} refused: {why} (session {})", sid.slot(), if register { "registration" } else { "log-in" }, sid.generation);
                        store.audit("plugins refused", &name, &why);
                        refuse(&why);
                        continue;
                    }
                }
                // The scripts' `can_login` hook (§26.63): a script may refuse it.
                if let Some(sc) = scripts.as_deref_mut().filter(|s| s.hooks("can_login")) {
                    let address = from.map_or(String::new(), |a| a.to_string());
                    if let Some(nvf_lua::Answer::Allow(Err(why))) = sc.hook(&nvf_lua::Hook::CanLogin { account: name.clone(), address }) {
                        info!("accounts: player {}'s {} as {name:?} refused by a script: {why} (session {})", sid.slot(), if register { "registration" } else { "log-in" }, sid.generation);
                        store.audit("log-in refused", &name, &format!("by a script: {why}"));
                        refuse(&why);
                        continue;
                    }
                }
                // One session an account, held from now until the answer (module notes).
                let ticket = match sessions.reserve(sid, &name) {
                    Ok(t) => t,
                    // Logged in already, or a check of its own under way.
                    Err(nvf_net::sessions::Refusal::Busy | nvf_net::sessions::Refusal::NoSession) => continue,
                    Err(nvf_net::sessions::Refusal::Taken) => {
                        // The account's own player back after its game ended without a
                        // goodbye (a crash, a stopped process): the session that holds
                        // it has a quiet link, which the link keeps for its grace (two
                        // minutes) in case that game comes back. A log-in from the same
                        // address says it will not: that session is ended now, and this
                        // log-in waits the frame or two its end takes. From another
                        // address the grace stands (anyone may ask for any name).
                        let holder = sessions.holder(&nvf_net::sessions::AccountId::new(&name)).and_then(|h| sessions.get(h)).filter(|e| e.id != sid).map(|e| (e.id, e.lost.is_some(), e.closing.is_some()));
                        let again = match holder {
                            Some((_, _, true)) => true,
                            Some((h, true, false)) if from.is_some() && ip(h) == from => {
                                let why = "its account logged in again from its address while its link was quiet";
                                if sessions.closing(h, nvf_net::sessions::Closed::Kicked(why.to_string())) {
                                    link.set_sessions(sessions.view());
                                    link.kick_session(h);
                                    info!("accounts: {h} is ended ({why}): player {} logs in to {name:?}", sid.slot());
                                    store.audit("session ended", &name, why);
                                }
                                true
                            }
                            _ => false,
                        };
                        if again {
                            later.push((sid, if register { Account::Register { name, password, lang } } else { Account::LogIn { name, password, lang } }));
                            continue;
                        }
                        info!("accounts: player {}'s {} as {name:?} refused: another player has it, or is logging in to it (session {})", sid.slot(), if register { "registration" } else { "log-in" }, sid.generation);
                        refuse("that account is playing already");
                        continue;
                    }
                };
                if register {
                    // The server's own PC (loopback) is not limited: its owner tests there.
                    let made = from.filter(|a| !a.is_loopback()).map(|a| st.registered.entry(a).or_default());
                    if let Some(times) = made {
                        times.retain(|t| now.duration_since(*t) < Duration::from_secs(3600));
                        if times.len() >= REGISTER_PER_HOUR {
                            warn!("accounts: player {} would register {name:?}: {REGISTER_PER_HOUR} from its address this hour already", sid.slot());
                            store.audit("register refused", &name, "too many from the address");
                            sessions.check_failed(&ticket);
                            refuse("too many accounts made from your address this hour");
                            continue;
                        }
                    }
                } else if paused(st.fails.get(&name.to_ascii_lowercase()), now) || from.is_some_and(|a| paused(st.fails_from.get(&a), now)) {
                    warn!("accounts: player {} would log in to {name:?}: paused after failed log-ins", sid.slot());
                    store.audit("log-in refused", &name, "paused after failed log-ins");
                    sessions.check_failed(&ticket);
                    refuse("too many failed log-ins: wait a minute");
                    continue;
                }
                let answer = if register { store.register(&name, &password) } else { store.log_in(&name, &password) };
                st.pending.push(Pending { ticket, register, name, answer: Mutex::new(answer) });
            }
            Account::PluginsPart { serial, index, total, bytes } => {
                let Some(whole) = st.plugin_parts.take(id, serial, index, total, bytes) else { continue };
                let Some(ours) = super::plugins::local() else { continue };
                let said = match super::resources::report_from_bytes(&whole) {
                    Some(r) => match super::plugins::differs(ours, &r.plugins) {
                        // The game's archives (§26.24): the server's own, by fingerprint.
                        None => match super::resources::differs(super::resources::local(), &r.archives) {
                            None => Ok((r.plugins.len(), r.archives.len())),
                            Some(why) => Err(format!("your game's files are not the server's: {why}")),
                        },
                        Some(why) => Err(why),
                    },
                    None => Err("your game's list of plugins does not read: update it".to_string()),
                };
                match &said {
                    Ok((n, a)) => info!("accounts: player {id} loads the server's {n} plugins, the same bytes, and the game's {a} archives, the same fingerprints"),
                    Err(why) => {
                        // Told why, then sent away (module notes): the server does not
                        // trust the game's own check.
                        info!("accounts: player {id}: {why}; sent away in {} s", KICK_AFTER.as_secs());
                        refuse(why);
                        st.kick_at.entry(sid).or_insert(now + KICK_AFTER);
                    }
                }
                st.plugins.insert(sid, said.map(|_| ()));
            }
            _ => {}
        }
    }
    // Checks that came back.
    let mut done = Vec::new();
    for (i, p) in st.pending.iter().enumerate() {
        let answer = match p.answer.lock() {
            Ok(r) => r.try_recv(),
            Err(_) => Err(TryRecvError::Disconnected),
        };
        let answer = match answer {
            Err(TryRecvError::Empty) => continue,
            Err(TryRecvError::Disconnected) => Err("the server's database is not answering".to_string()),
            Ok(a) => a,
        };
        done.push(i);
        let what = if p.register { "register" } else { "log-in" };
        let sid = p.ticket.session;
        match &answer {
            Ok(name) if sessions.authenticated(&p.ticket, name) => {
                info!("accounts: player {} {} {name} (session {})", sid.slot(), if p.register { "registered and logged in as" } else { "logged in as" }, sid.generation);
                store.audit(what, name, "");
                link.for_session(sid, |l| l.name_guest(sid.slot(), name));
                if let Some(peer) = online_state.peers.slot_mut(sid.slot()) {
                    peer.name.clone_from(name);
                }
                link.send_to(sid, repl::pack_account(&Account::Answer { name: name.clone(), why: String::new() }));
                if p.register {
                    if let Some(a) = ip(sid) {
                        st.registered.entry(a).or_default().push(now);
                    }
                }
            }
            // Its session is over (or another is in its slot): nobody is logged in by it.
            Ok(name) => {
                info!("accounts: the answer to player {}'s {what} as {name} came after its session ({}) ended: nobody is logged in by it", sid.slot(), sid.generation);
                store.audit(&format!("{what} dropped"), name, "its session had ended");
                sessions.check_failed(&p.ticket);
            }
            Err(why) => {
                info!("accounts: player {}'s {what} as {:?} refused: {why}", sid.slot(), p.name);
                store.audit(&format!("{what} refused"), &p.name, why);
                sessions.check_failed(&p.ticket);
                if !p.register {
                    fail(&mut st.fails, &p.name, now);
                    if let Some(a) = ip(sid) {
                        let e = st.fails_from.entry(a).or_insert((0, now));
                        if now.duration_since(e.1) >= PAUSE {
                            e.0 = 0;
                        }
                        e.0 += 1;
                        e.1 = now;
                    }
                }
                link.send_to(sid, repl::pack_account(&Account::Answer { name: String::new(), why: why.clone() }));
            }
        }
    }
    for i in done.into_iter().rev() {
        st.pending.remove(i);
    }
    online_state.repl.account_in.splice(0..0, later);
}

/// A player's game, each frame (module notes).
pub fn accounts_client(
    mut online_state: ResMut<OnlineState>, mut sessions: ResMut<crate::online::Sessions>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    mut screen: Option<ResMut<nvf_play::account_screen::AccountScreen>>,
    mut submits: MessageReader<nvf_play::account_screen::AccountSubmit>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
) {
    let submitted: Vec<nvf_play::account_screen::AccountSubmit> = submits.read().cloned().collect();
    let online_state = &mut *online_state;
    let (sheets, heard): (Vec<_>, Vec<_>) = std::mem::take(&mut online_state.repl.account_in).into_iter().partition(|(_, m)| matches!(m, Account::SheetPart { .. } | Account::SheetAnswer { .. }));
    sessions.accounts.sheets.extend(sheets);
    let Some(link) = online_state.link.as_ref() else {
        sessions.accounts = Accounts::default();
        return;
    };
    // Only once the server was heard (its rules and world on their way).
    if !online_state.server_heard() {
        return;
    }
    // Not before its plugins are the server's (`plugin_sync`).
    let plugins_ready = online_state.plugin_sync.ready();
    let st = &mut sessions.accounts;
    if !st.creds_read {
        st.creds_read = true;
        st.creds = CLIENT.get().cloned().flatten();
    }
    // The log-in screen's choice.
    if let Some(s) = submitted.into_iter().last() {
        st.creds = Some(Client { name: s.name, password: s.password, register: s.register });
        st.sent = false;
    }
    if plugins_ready && !st.sent && link.id().is_some() && st.answered.as_ref().is_none_or(|a| a.is_err()) {
        match &st.creds {
            Some(c) => {
                // The plugins this game loads, before the log-in on the same stream.
                let Some(list) = super::plugins::local() else { return };
                let report = super::resources::Report { plugins: list.to_vec(), archives: super::resources::local().to_vec() };
                let parts = nvf_net::parts::pack(&super::plugins::to_bytes(&report));
                let total = parts.len() as u16;
                st.plugins_serial = st.plugins_serial.wrapping_add(1);
                for (i, bytes) in parts.into_iter().enumerate() {
                    link.send_reliable(None, repl::pack_account(&Account::PluginsPart { serial: st.plugins_serial, index: i as u16, total, bytes }));
                }
                st.sent = true;
                info!("accounts: {} account {} on the server", if c.register { "registering" } else { "logging in to" }, c.name);
                let lang = fnv_util::words::language().to_string();
                let m = if c.register { Account::Register { name: c.name.clone(), password: c.password.clone(), lang } } else { Account::LogIn { name: c.name.clone(), password: c.password.clone(), lang } };
                link.send_reliable(None, repl::pack_account(&m));
            }
            // No account named: the log-in screen asks for one.
            None => {
                if let Some(s) = screen.as_deref_mut().filter(|s| !s.is_open()) {
                    info!("accounts: this server keeps characters by account: the log-in screen asks for one");
                    s.show(None);
                }
            }
        }
    }
    for (_, m) in heard {
        if let Account::Answer { name, why } = m {
            let line = if name.is_empty() { format!("Not logged in: {why}") } else { format!("Logged in as {name}") };
            info!("accounts: {line}");
            if let Some(c) = corner.as_deref_mut() {
                c.push(line.into());
            }
            if name.is_empty() {
                // The reason, should the server send this game away for it (`leave`).
                if why.starts_with(super::plugins::REFUSAL) {
                    online_state.ended_why = Some(why.clone());
                }
                // Asked again, with the server's words.
                st.creds = None;
                if let Some(s) = screen.as_deref_mut() {
                    s.show(Some(why.clone()));
                }
                st.answered = Some(Err(why));
            } else {
                if let Some(s) = screen.as_deref_mut() {
                    s.hide();
                }
                online_state.name.clone_from(&name);
                // The account is made now: a server that starts again is logged in to,
                // not asked to make it again (online-server.md §26.51: a client that had
                // registered was refused "that name is taken" after a restart).
                if let Some(c) = st.creds.as_mut() {
                    c.register = false;
                }
                st.answered = Some(Ok(name));
            }
        }
    }
    // The character goes by its account's name (module notes): one made here, one kept
    // under another name before, one a script would rename.
    let Some(name) = st.name() else { return };
    if script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.player.name.as_deref() != Some(name)) {
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            info!("accounts: this character goes by its account's name, {name} (was {:?})", rt.game.player.name);
            rt.game.player.name = Some(name.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_fails_pause_log_ins_for_a_minute() {
        let mut m = BTreeMap::new();
        let t = Instant::now();
        for _ in 0..FAILS_BEFORE_PAUSE {
            assert!(!paused(m.get("cass"), t));
            fail(&mut m, "Cass", t);
        }
        assert!(paused(m.get("cass"), t));
        assert!(!paused(m.get("cass"), t + PAUSE), "over after the pause");
    }
}
