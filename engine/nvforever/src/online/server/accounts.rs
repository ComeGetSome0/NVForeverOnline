//! The server's side of [`crate::online::accounts`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::accounts::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Account};
use std::collections::BTreeMap;
use std::sync::mpsc::TryRecvError;
use std::sync::Mutex;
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

/// Whether `fails` pauses log-ins now.
pub(super) fn paused(fails: Option<&(u32, Instant)>, now: Instant) -> bool {
    fails.is_some_and(|(n, last)| *n >= FAILS_BEFORE_PAUSE && now.duration_since(*last) < PAUSE)
}

pub(super) fn fail(map: &mut BTreeMap<String, (u32, Instant)>, key: &str, now: Instant) {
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
                    // Logged in to it already (its answer lost with a stream, a form sent
                    // twice): said again, never left without a word: a game that hears no
                    // answer waits for it for good (§26.259).
                    Err(nvf_net::sessions::Refusal::Busy) if sessions.account(sid) == Some(&nvf_net::sessions::AccountId::new(&name)) => {
                        let known = sessions.name(sid).unwrap_or(&name).to_string();
                        info!("accounts: player {} logs in as {known} again: it is logged in already, told so (session {})", sid.slot(), sid.generation);
                        link.send_to(sid, repl::pack_account(&Account::Answer { name: known, why: String::new() }));
                        continue;
                    }
                    // A check of its own under way (its answer comes), or its session over.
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
