//! The online state in parts (stage 5, docs/design/online-server.md §26.47): resources of
//! their own taken out of [`super::OnlineState`], each named by what it holds, so a system
//! says in its parameters which part it reads and which it changes.
//!
//! - [`Sessions`]: who each player is (its session, its account, the log-in gate). The only
//!   part that holds anything of the log-in.
//! - [`PersistenceQueue`]: what goes to the database and comes back from its thread (the
//!   operations' journal and writes, the containers the server made, the world's snapshots).
//! - [`ServerCharacters`], [`ServerReplication`], [`ServerChecks`]: the server's own parts.
//! - [`ClientReplication`]: a player's game's copy of its server's world.
//! - [`ClientPresentation`]: what a player's game shows besides the world.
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
    /// The server: the items each player's state named that its stand-in does not hold, as
    /// last passed to the link (§26.165, `nvf_net::rules::ServerWord`), for the log.
    pub(in crate::online) denied: std::collections::HashMap<u8, Vec<u32>>,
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
    /// Its players' bodies that stay when their games go (`server::offline_body`).
    pub(in crate::online) bodies: super::server::offline_body::Bodies,
    /// Its players' breath under water, reckoned by the server itself (`server::drowning`).
    pub(in crate::online) breaths: super::server::drowning::Breaths,
}

/// A player's game's copy of its server's world (stage 5): the server's own state as
/// heard, its NPCs' samples, its places, its world's presence and doors, its NPCs' looks,
/// and how this game's own world logic is held while it follows. What this game shows of
/// it is drawn from here; nothing here drives the server's characters. Inserted for both
/// roles; a server leaves it empty.
#[derive(Resource, Default)]
pub(crate) struct ClientReplication {
    /// The link to the server is lost (a player's).
    pub(in crate::online) host_lost: bool,
    /// A guest's: the host's NPCs as heard, by reference.
    pub(in crate::online) npcs: std::collections::HashMap<u32, super::NpcTrack>,
    /// A player's: the place it is arriving in, and the one the server answered about.
    pub(in crate::online) arrival: super::client::syncing::Arrival,
    /// A guest's: its own actors near the host that the host's world does not have, since
    /// when each has not been heard of, and those it disabled ((`not_in_hosts_world`)).
    pub(in crate::online) unheard: std::collections::HashMap<u32, f32>,
    pub(in crate::online) hidden: std::collections::HashSet<fnv_sim::FormId>,
    /// A guest's: references the host's scripts disabled (and have not enabled since):
    /// an NPC sample of the host's from before the disable does not show it here again
    /// ((`place_like_host`); item 186).
    pub(in crate::online) host_disabled: std::collections::HashSet<u32>,
    /// A guest's: the host's world's presence as heard ((`follow_presence`)), and the
    /// enabled flags it changed in this world, as they were (put back on leaving).
    pub(in crate::online) presence: super::HostPresence,
    pub(in crate::online) presence_was: std::collections::HashMap<fnv_sim::FormId, bool>,
    pub(in crate::online) doors_heard: super::HostPresence,
    pub(in crate::online) doors_was: std::collections::HashMap<fnv_sim::FormId, bool>,
    /// A guest's: the host's level, all-levels flag and rolls taken for each NPC
    /// ((`follow_looks`)), and whether its own created references are numbered from
    /// `GUEST_CREATED` yet.
    pub(in crate::online) looks_taken: std::collections::HashMap<u32, (u16, bool, u8)>,
    pub(in crate::online) numbered: bool,
    /// A guest: what the host's game draws each of its NPCs wearing and holding
    /// (`net::Msg::Wear`), and what this game last dressed each in ((`follow_looks`)).
    pub(in crate::online) wear_heard: std::collections::HashMap<u32, Vec<u32>>,
    pub(in crate::online) wear_taken: std::collections::HashMap<u32, Vec<u32>>,
    /// A guest following the host's world: whether this game's actors' AI was off before.
    pub(in crate::online) ai_was_off: Option<bool>,
    /// A joining guest: its own world logic is held until it is flagged a guest
    /// ((`hold_joining_world`)).
    pub(in crate::online) joining_held: bool,
}

/// What a player's game shows of the online game besides the world (stage 5): its own
/// downed and respawn notices, its standing and name-tag range as the
/// server set them, the server's lines and the replication line on screen. Read and set
/// only by the player's game; the server never reads it, and nothing here drives a
/// character. Inserted for both roles; a server leaves it empty.
#[derive(Resource, Default)]
pub(crate) struct ClientPresentation {
    /// This player is down: since when (seconds of `Time`), and whether it was told it
    /// can respawn.
    pub(in crate::online) downed_at: Option<f32>,
    pub(in crate::online) told_respawn: bool,
    /// A player's: the server's Hardcore mode and this player's godmode, as it last said
    /// (`standing`).
    pub(in crate::online) standing: Option<(bool, bool)>,
    /// A player's: how far the other players' name tags are seen at most (game units), as
    /// the server last said (`standing`, §26.38).
    pub(in crate::online) tag_range: Option<u16>,
    /// A player's: an aid item's AP from a quick slot and the healing items' wait (ms), as
    /// the server last said (`standing`, §26.141).
    pub(in crate::online) quick_use: Option<(u16, u32)>,
    /// A player's: the actors that know of it, as the server last said (`server::noticed`,
    /// §26.252), not yet given to its game.
    pub(in crate::online) noticed: Option<Vec<u32>>,
    /// A player's: which placed things stand still, as the server last said (`standing`,
    /// §26.253).
    pub(in crate::online) still: Option<u8>,
    /// A player's: the server's voice chat (on, range in game units), as it last said
    /// (`voice`, §26.145).
    pub(in crate::online) voice: Option<(bool, u16)>,
    /// A player's: its admin's modes (flying at that many times its run, 0 not; hidden),
    /// as the server last said (`standing`, §26.154).
    pub(in crate::online) admin: Option<(u8, bool)>,
    /// A player's: the server's rules of the settings page (`Effect::SettingsFrom`,
    /// `Effect::Setting`, §26.163): how many it said follow, and those heard so far.
    pub(in crate::online) settings: Option<(u16, Vec<(String, String)>)>,
    /// A player's: items the server asked it to put on (`Effect::Equip`, §26.160), each with
    /// the frames it has waited to be held.
    pub(in crate::online) equip: Vec<(u32, u16)>,
    /// A guest's: the lines the host's NPCs are saying, and when they came.
    pub(in crate::online) host_lines: Option<(f32, Vec<nvf_net::net::LineView>)>,
    pub(in crate::online) repl_hud: Option<String>,
}
