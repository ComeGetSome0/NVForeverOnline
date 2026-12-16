//! The player's game's side of [`crate::online::accounts`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::accounts::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Account};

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
