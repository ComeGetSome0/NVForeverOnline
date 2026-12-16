//! An online server's game master tools, their network side (online-server.md §26.26; the
//! owner, 2026-12-05: "in the game, for the GM, a window with a search over items, and
//! spawn them"; the window is `nvf_play::gm_window`).
//!
//! - **The server** ([`gm_server`]) tells each logged-in player whether it is a game master
//!   (an admin, `online::server::roles`), again whenever that changes (`admin <player>
//!   on|off`). A spawn asked by a player who is not one is refused and logged. A game
//!   master's spawn is checked: the form is an item of the load order, the count 1 to
//!   [`nvf_play::gm_window::COUNT_MAX`]; then it is put on the player's character, the
//!   server's truth of its inventory, as one operation (`server::ops`, kept in the
//!   database at once; as `give` does, `online::server::admin::gm_give`), and its game is
//!   told the server's count. The answer is a notice on its screen.
//! - **A player's game** ([`gm_client`]) opens the window only while the server says it is
//!   a game master, and sends what it asks for.
//!
//! Log: `gm: ...` (every spawn, with the account's name, so the server window shows it).

use bevy::prelude::*;
use nvf_net::repl::Gm;
use std::collections::BTreeMap;

/// The server's state: what each player's session was last told it is (by session: a new
/// player in a slot is told its own, stage 5).
///
/// Its own resource (§26.60), with the messages heard (`replication` fills it).
#[derive(Resource, Default)]
pub struct Gms {
    pub(crate) told: BTreeMap<nvf_net::sessions::SessionId, bool>,
    /// Heard, by sender, not yet read.
    pub(in crate::online) inbox: Vec<(nvf_net::sessions::SessionId, Gm)>,
}
