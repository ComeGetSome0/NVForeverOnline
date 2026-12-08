//! The online state in parts (stage 5, docs/design/online-server.md §26.47): resources of
//! their own taken out of [`super::OnlineState`], each named by what it holds, so a system
//! says in its parameters which part it reads and which it changes.
//!
//! - [`Sessions`]: who each player is (its session, its account, the log-in gate). The only
//!   part that holds anything of the log-in.
//! - [`PersistenceQueue`]: what goes to the database and comes back from its thread (the
//!   operations' journal and writes, the containers the server made, the world's snapshots).
//!
//! What is still in `OnlineState` and why: the note's list (§26.47).

use bevy::prelude::*;
use nvf_net::sessions::SessionId;

/// The players' sessions, their accounts and the log-in gate (`nvf_net::sessions`,
/// `online::accounts`, `server::gate`). On a player's game only `accounts` (its own log-in)
/// is used; its table stays empty.
#[derive(Resource, Default)]
pub(crate) struct Sessions {
    /// Who each slot's player is and where it is in its life.
    pub(crate) table: nvf_net::sessions::Sessions,
    /// The accounts: a server's log-ins and sheets, a player's own log-in.
    pub(crate) accounts: super::accounts::Accounts,
    /// The server's log-in gate.
    pub(crate) gate: super::gate::Gate,
}

impl std::ops::Deref for Sessions {
    type Target = nvf_net::sessions::Sessions;
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}

impl std::ops::DerefMut for Sessions {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.table
    }
}

impl Sessions {
    /// The server: the session live in slot `slot` now: the player whose messages of this
    /// frame are taken. A closing or closed one is none.
    pub(crate) fn session(&self, slot: u8) -> Option<SessionId> {
        self.table.current(slot)
    }

    /// The server: the account (its name as given at its log-in) of the session live in
    /// slot `slot` now; none before its log-in, nor once it is closing.
    pub(crate) fn account_in(&self, slot: u8) -> Option<&str> {
        self.table.current(slot).and_then(|s| self.table.name(s))
    }
}

/// What goes to the database and what comes back from its thread: the operations on items
/// (`server::ops`), the containers the server made (`server::placed`) and the world's
/// snapshots (`server::snapshot`).
#[derive(Resource, Default)]
pub(in crate::online) struct PersistenceQueue {
    pub(in crate::online) ops: super::server::ops::Ops,
    pub(in crate::online) placed: super::server::placed::Placed,
    pub(in crate::online) snapshot: super::snapshot::Snapshots,
}

/// The server's characters and what changes with them (stage 5, §26.47 and its next
/// note): the characters kept (`characters::Kept`, its database too), new characters
/// made (`creation`), deaths and respawns (`life`), the players' needs (`needs`), the
/// stakes and trades between players (`wagers::Ledger`), what each player was last told
/// of its standing (`standing`), and who is cloaked by a Stealth Boy. On a player's game
/// the same parts hold its own side (its kept character, its sheet made, its respawn
/// menu); the server's tables stay empty there.
#[derive(Resource, Default)]
pub(crate) struct ServerCharacters {
    /// Characters kept by an online server ([`super::characters`]).
    pub(in crate::online) characters: super::characters::Kept,
    /// An online server's new characters ([`super::creation`]).
    pub(in crate::online) creation: super::creation::Creation,
    /// An online server's deaths and respawns ([`super::life`]).
    pub(in crate::online) life: super::life::Lives,
    /// The players' needs (§26.31).
    pub(in crate::online) needs: super::needs::Needs,
    /// The server: stakes and trades between players (`wagers`).
    pub(in crate::online) ledger: super::wagers::Ledger,
    /// The server's: what it last told each player of its standing (`standing`).
    pub(in crate::online) standing_sent: super::standing::Sent,
    /// The server: the players cloaked by a Stealth Boy's field on their stand-ins
    /// (§26.37), as last passed on.
    pub(in crate::online) cloaked: std::collections::HashSet<u8>,
}

/// The server's replication (stage 5): what it sent to whom and when (the stream's host
/// half, `replication::HostStream`: shadows, poses, areas held, the syncing screens'
/// asks), the areas run round its players and their fights far from its own place, the
/// NPCs it sends, when the presence and door lists were last made, and the ways between
/// places. Inserted for both roles (as [`Sessions`]); a player's game leaves it empty.
#[derive(Resource, Default)]
pub(crate) struct ServerReplication {
    /// The stream's server half (`replication`).
    pub(in crate::online) stream: super::replication::HostStream,
    /// The areas round the players run (`server::areas`).
    pub(in crate::online) areas: super::areas::Areas,
    /// The host's fights of its undrawn actors with guests away from it (item 129).
    pub(in crate::online) far: super::far_combat::FarFights,
    /// The NPCs it sent last round, and since when each has not been drawn
    /// (`share_npcs`: sent on a while from where its AI has it, item 179).
    pub(in crate::online) sent_npcs: std::collections::HashMap<u32, Option<f32>>,
    /// The attacks each of its NPCs began, counted (wrapping).
    pub(in crate::online) npc_attacks: std::collections::HashMap<u32, u8>,
    /// Its world's presence serial when the list was last made, and when.
    pub(in crate::online) presence_made: Option<(u64, f32)>,
    /// When its doors' list was last made (`share_doors`).
    pub(in crate::online) doors_made: Option<f32>,
    /// The ways between places, read once the world is (`server::passages`).
    pub(in crate::online) passages: Option<super::passages::Passages>,
}

/// The server's checks of what its players' games say they did (stage 5): their hits and
/// moves held to the world (`server::authority`), their drops, pickups, unlocks, doors and
/// carried objects (`server::checks`, §26.20), their hits judged by the server's own rules
/// (`server::hits`); each keeps its refusals and suspects. Inserted for both roles; a
/// player's game leaves it empty.
#[derive(Resource, Default)]
pub(crate) struct ServerChecks {
    /// Its players' hits and moves checked (`server::authority`).
    pub(in crate::online) authority: super::authority::Authority,
    /// Its players' drops, pickups, unlocks and doors checked (`server::checks`).
    pub(in crate::online) checks: super::checks::Checks,
    /// Its players' hits judged by its own rules (`server::hits`).
    pub(in crate::online) hits: super::hits::Hits,
}
