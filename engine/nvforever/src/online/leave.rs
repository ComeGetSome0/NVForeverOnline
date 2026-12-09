//! Ending a game on a server (queue items 90 and 81, owner 2026-11-07).
//!
//! - **The server ends it** when it quits ([`host_ends`]): it says goodbye to every guest
//!   (`nvf_net::net`, the goodbye sent [`nvf_net::net::BYE_COPIES`] times, as a hit is)
//!   and stops serving.
//! - **The server starts again** (its `restart`, online-server.md §26.51): it says so
//!   instead of goodbye (`nvf_net::net::Link::restarting`). A guest told so says in the
//!   corner that it waits, says Hello until the server answers and logs in again
//!   (`accounts`), with no box; only `nvf_net::net::GRACE` without it ends the game as below.
//! - **A guest whose server ended the game** ([`guest_leaves`]), told so or after
//!   `nvf_net::net::GRACE` without a word (the server stopped or the connection is
//!   gone): it goes to the main menu, where a message box says [`ENDED_TEXT`]
//!   ([`tell_ended`]). Nothing is saved: the server keeps the character.
//! - **A guest that goes to the main menu itself** leaves the server on the way.
//!
//! Log: `online: the host ends the lobby (<why>)`, `online: the server starts again (<why>)`, `online: the server ended the game: to
//! the main menu`, `online: the main menu says "<text>"`.

use super::*;

/// What a guest is told at the main menu after its server ended the game [design].
pub const ENDED_TEXT: &str = "The server has ended the game.";
/// Carries [`ENDED_TEXT`] into the main menu's run (`crate::handoff` keeps the variables).
pub const ENDED_ENV: &str = "NVF_ONLINE_ENDED";
/// Set when a lobby ends, for the main menu's run: it neither hosts nor joins
/// (`--host` and `--join` stay on its command line).
pub const NO_LOBBY_ENV: &str = "NVF_ONLINE_NO_LOBBY";
/// The server ends the game as it quits (module notes).
pub(super) fn host_ends(
    mut commands: Commands,
    mut online_state: ResMut<OnlineState>,
    mut fighters: ResMut<Fighters>,
    (mut to_menu, mut exit): (MessageReader<nvf_play::pause::MainMenuRequest>, MessageReader<AppExit>),
) {
    let why = match (to_menu.read().last(), exit.read().last()) {
        (Some(_), _) => "back to the main menu",
        (_, Some(_)) => "the game quits",
        _ => return,
    };
    if online_state.is_host() && std::mem::take(&mut online_state.restarting) {
        info!("online: the server starts again ({why}): the players are told to wait for it");
        if let Some(link) = online_state.link.take() {
            link.restarting();
        }
        online_state.stop_hosting(&mut commands, &mut fighters);
        std::env::set_var(NO_LOBBY_ENV, "1");
    } else if online_state.is_host() {
        info!("online: the host ends the lobby ({why}): the guests are told");
        online_state.stop_hosting(&mut commands, &mut fighters);
        std::env::set_var(NO_LOBBY_ENV, "1");
    }
}

/// A guest leaves (module notes): to the main menu, told why when its server ended the
/// game.
pub(super) fn guest_leaves(mut commands: Commands, mut online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>, mut fighters: ResMut<Fighters>, mut to_menu: MessageReader<nvf_play::pause::MainMenuRequest>) {
    let crepl = &mut *crepl;
    let quit = to_menu.read().last().is_some();
    if std::mem::take(&mut online_state.ended) {
        // Why, when the server's plugins are not this game's (`plugin_sync`).
        let why = online_state.ended_why.take();
        let text = why.as_deref().unwrap_or(ENDED_TEXT);
        info!("online: the server ended the game: to the main menu, which says \"{text}\"");
        // Still in the server's world until the main menu is up (`follow_npcs`).
        online_state.parting = true;
        std::env::set_var(ENDED_ENV, text);
        std::env::set_var(NO_LOBBY_ENV, "1");
        online_state.stop_joining(crepl, &mut commands, &mut fighters);
        // Through the commands: this system reads the same messages (one borrow).
        commands.write_message(nvf_play::pause::MainMenuRequest);
    } else if quit && online_state.is_guest() {
        info!("online: leaving the server for the main menu");
        online_state.parting = true;
        std::env::set_var(NO_LOBBY_ENV, "1");
        online_state.stop_joining(crepl, &mut commands, &mut fighters);
    }
}

/// The main menu's run after a host ended the lobby: the game's message box says so, once
/// the menu is up and the game's scripts run behind it (module notes).
pub(super) fn tell_ended(
    mut text: Local<Option<Option<String>>>,
    menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
) {
    let t = text.get_or_insert_with(|| {
        let t = std::env::var(ENDED_ENV).ok().filter(|t| !t.trim().is_empty());
        std::env::remove_var(ENDED_ENV);
        t
    });
    let Some(words) = t.clone() else { return };
    if !menu.is_some_and(|m| m.open) {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    // The game's own box, as a script's MessageBoxEx shows it: its look and its OK.
    let line = format!("MessageBoxEx \"{}|OK\"", words.replace('"', "'"));
    match rt.game.run_source(&line, Default::default()) {
        Ok(_) => info!("online: the main menu says \"{words}\""),
        Err(e) => warn!("online: the main menu cannot say \"{words}\": {e}"),
    }
    *t = None;
}
