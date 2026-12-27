//! A player's death and respawn on an online server (private fork,
//! docs/design/online-server.md §11.1, D5, phase P7). A player whose health runs out is
//! down (`online::downed`) until it respawns: nobody revives it (§26.111).
//!
//! - **Death** is the server's word (server authority, stage 2): a player dies when its
//!   stand-in's health (the truth, `online::holdings`) is gone. The server places a body
//!   where the stand-in stands, a container of its own world ([`BODY`], an empty duffle
//!   bag the data gives: no script, no contents, does not refill), moves everything the
//!   stand-in carries into it (the Pip-Boy, other non-playable items and quest items stay
//!   with it), and tells the client (`Life::Body`) with the spawn points' names, nearest
//!   where it fell first. The client dies if it has not (a god's test,
//!   `NVF_ONLINE_TEST_FORGE=god`) and takes the same items out of its own inventory. A
//!   client's `Life::Fell` is only a hint of where (logged when the server's character
//!   still lives). The body is a shared container like any other: whoever comes first
//!   takes from it. It goes after [`Settings::corpse_minutes`] with what is left, an
//!   empty one after [`EMPTY_AFTER`]; one a restart left standing (the database keeps it,
//!   `server::placed`) is counted from that start. It has no collision
//!   (`nvf_play::phys::set_walked_through`): players, NPCs and shots pass through it, and
//!   it is placed on the ground under a player who died in the air. Nobody revives a
//!   player on a server (`online::downed_body`).
//! - **Respawn** (§26.103, §26.114). The downed screen counts the server's wait
//!   ([`Settings::respawn_seconds`], 120 by default, told with the body) over the nearest
//!   spawn point's name ([`nearest`]). When the wait is over the server brings the player
//!   back there itself: nothing is pressed and the client asks for nothing (owner,
//!   2026-12-12); the server says where (`Life::SpawnAt`) and gives the starting kit.
//!   With no spawn points, where the player fell: never the server's start place (§20).
//!   The player's level, perks, skills and quests are as they were; its stand-in is whole
//!   again (health and limbs), and only a player the server holds dead comes back.
//! - **Spawn points** are references of the load order: every one a plugin places whose
//!   own Editor ID, or its base's, starts with [`ESP_POINT`] (the owner's plugin, read by
//!   Editor ID, never by FormID; one initially disabled is left out), and the lines of
//!   `--spawn-points`.
//! - **First join.** A character new to the server (none kept under its name,
//!   `online::characters`) starts at the first-join list's point with the starting kit
//!   (`Life::SpawnAt` without a death); with no list, it stays where its game started
//!   (the server has no player to stand beside, online-server.md §20).
//! - **Settings** (the server's command line): `--spawn-points <file>` and `--first-join
//!   <file>` (TOML `points = [{ place, name }]`, `crate::server_lists`: a reference, an
//!   Editor ID or hex FormID, of an XMarker or any placed reference, and the name the
//!   downed screen shows for it, else its cell's or its own; the older text file, one a
//!   line, is still read), `--start-kit <file>` (`items = [{ form, count }]`),
//!   `--corpse-minutes <n>` (10 by default), `--respawn-seconds <n>` (120 by default).
//!
//! Not yet [design]: a body drawn as the character's corpse (a bag stands for it),
//! the time a body lay before a server restart. Log: `life: ...`.

use bevy::prelude::*;
use fnv_sim::FormId;
use fnv_game::quest_targets::DoorGraph;
use std::sync::OnceLock;

/// A player's body: `NVDuffleBagContainerEmpty`, "Duffle Bag", a container with no
/// contents and no script that does not respawn [observed: FalloutNV.esm CONT 0x000FE2F6,
/// `fnvtool sim containers`] [design: the bag stands for the body until one is drawn].
pub const BODY: FormId = FormId(0x000F_E2F6);

/// A dead player comes back after this long (seconds) when the server says
/// nothing else (`respawn-seconds`) [design: the owner's two minutes, 2026-12-11].
pub const RESPAWN_AFTER: u16 = 120;

/// The server's settings (module notes), as the command line gave them.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The first-join list as written (Editor IDs or hex FormIDs).
    pub first_join: Vec<String>,
    /// The starting kit as written: (form, count).
    pub kit: Vec<(String, i32)>,
    pub corpse_minutes: f32,
    /// How long a dead player waits before it can come back (seconds).
    pub respawn_seconds: u16,
}

pub(crate) static SETTINGS: OnceLock<Settings> = OnceLock::new();
/// The respawn points as written: the one list of these that is read again (`server::rules`).
pub(crate) static SPAWN_POINTS: crate::online::server::rules::Live<String> = crate::online::server::rules::Live::new();

/// Read `--spawn-points` (main, at start, and `server::rules`); how many.
pub fn set_spawn_points(path: Option<&std::path::Path>) -> Result<usize, String> {
    let l = path.map_or(Ok(Vec::new()), |p| crate::server_lists::read(p, crate::server_lists::List::Points))?;
    let n = l.len();
    SPAWN_POINTS.put(l);
    Ok(n)
}

/// Read the server's settings (main, at start). Errors name the file and the line.
pub fn set_settings(spawn_points: Option<&std::path::Path>, first_join: Option<&std::path::Path>, start_kit: Option<&std::path::Path>, corpse_minutes: f32, respawn_seconds: u16) -> Result<(), String> {
    use crate::server_lists::{read, List};
    let list = |p: Option<&std::path::Path>| -> Result<Vec<String>, String> { p.map_or(Ok(Vec::new()), |p| read(p, List::Points)) };
    set_spawn_points(spawn_points)?;
    let first_join = list(first_join)?;
    let mut kit = Vec::new();
    if let Some(p) = start_kit {
        for l in read(p, List::Kit)? {
            let mut w = l.split_whitespace();
            let (Some(form), count) = (w.next(), w.next().map(str::parse::<i32>)) else { continue };
            match count {
                None => kit.push((form.to_string(), 1)),
                Some(Ok(n)) if n > 0 => kit.push((form.to_string(), n)),
                _ => return Err(format!("{}: {l:?}: the count is not a whole number above 0", p.display())),
            }
        }
    }
    let _ = SETTINGS.set(Settings { first_join, kit, corpse_minutes, respawn_seconds });
    Ok(())
}

/// Spawn points (with the names shown), the first-join list and the starting kit as
/// forms.
#[derive(Clone, Default)]
pub(crate) struct Resolved {
    pub(crate) spawns: Vec<FormId>,
    pub(crate) names: std::collections::BTreeMap<FormId, String>,
    pub(crate) first: Vec<FormId>,
    /// Where those are that stand on a point of the quest editor's and on no reference
    /// (§26.278), by a number of no record: the cell, the feet, the heading.
    pub(crate) spots: std::collections::BTreeMap<FormId, (FormId, [f32; 3], f32)>,
    /// Which reading of the respawn points this is of.
    pub(crate) turn: u32,
    pub(crate) kit: Vec<(FormId, i32)>,
    /// The load order's doors, for the nearest point of a player that fell where none is.
    pub(crate) doors: std::sync::Arc<DoorGraph>,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Lives {
    /// The client: the server put this player somewhere this visit (a first join, a
    /// return to where it was, a respawn): the syncing screen waits for that trip
    /// (`online::syncing`).
    pub(super) placed: bool,
    /// The server: bodies (reference, its player's name, when made), and each dead
    /// player's spawn point, the nearest where it fell (by session: a new player in a
    /// slot is none of the last one's, stage 5).
    pub(crate) bodies: Vec<(FormId, String, f32)>,
    /// The server: when it last looked for bodies it does not count ([`ADOPT_EVERY`]).
    pub(crate) adopted_at: Option<f32>,
    pub(crate) order: std::collections::BTreeMap<nvf_net::sessions::SessionId, Vec<FormId>>,
    /// The server: where each dead player fell (cell, feet, heading), its place to come
    /// back to with no spawn point.
    pub(crate) fell_at: std::collections::BTreeMap<nvf_net::sessions::SessionId, (FormId, [f32; 3], f32)>,
    /// The server: the players' sessions it holds dead (stage 2), until they come back.
    pub(crate) dead: std::collections::BTreeSet<nvf_net::sessions::SessionId>,
    /// The server: when each dead player died (the wait before it comes back).
    pub(crate) died_at: std::collections::BTreeMap<nvf_net::sessions::SessionId, f32>,
    /// The server: the last death or return each player was told, and the players whose
    /// stream started again since (`server::retell`, §26.251).
    pub(crate) last_word: std::collections::BTreeMap<nvf_net::sessions::SessionId, nvf_net::repl::Life>,
    pub(crate) again: std::collections::BTreeSet<nvf_net::sessions::SessionId>,
    /// The client: the wait the server told with its body (seconds).
    pub(crate) wait: Option<u16>,
    pub(crate) resolved: Option<Resolved>,
    /// The client: its death was told, its things went to its body; the spawn point it
    /// comes back at (the nearest, the server's choice).
    pub(crate) fell_told: bool,
    pub(crate) emptied: bool,
    pub(crate) points: Vec<String>,
    /// The client: a respawn's trip is asked for, and this player stays dead until its
    /// loading screen is up (frames waited): stood up first, it was seen to get up where it
    /// died and its state there went out before the trip (§26.68).
    pub(crate) revive: Option<u32>,
}

impl Lives {
    /// The client: how long this player waits before it comes back (seconds): the
    /// server's word once its body is told, [`RESPAWN_AFTER`] until then.
    pub(super) fn wait(&self) -> f32 {
        f32::from(self.wait.unwrap_or(RESPAWN_AFTER))
    }

    /// The server: whether it holds `session`'s player dead (until it comes back).
    pub(super) fn holds_dead(&self, session: nvf_net::sessions::SessionId) -> bool {
        self.dead.contains(&session)
    }

    /// The client: a respawn told (`Life::SpawnAt`) and this player not up yet: it waits
    /// for its loading screen (a frame or a few, `revive`).
    pub(super) fn getting_up(&self) -> bool {
        self.revive.is_some()
    }

    /// The client: the name of the spawn point this player comes back at (none: where
    /// the server puts it).
    pub(super) fn point(&self) -> Option<String> {
        self.points.first().cloned()
    }
}

/// Whether a dead player keeps `item` rather than leave it in its body: the Pip-Boy and
/// other non-playable items, and quest items.
pub(crate) fn left_with_player(world: &fnv_sim::World<'_>, item: FormId) -> bool {
    world.effective_non_playable_biped(item) || world.is_quest_item(item)
}

impl Lives {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, session: nvf_net::sessions::SessionId) {
        self.order.remove(&session);
        self.fell_at.remove(&session);
        self.dead.remove(&session);
        self.died_at.remove(&session);
        self.last_word.remove(&session);
        self.again.remove(&session);
    }

    /// The server: `session`'s stream started again (`server::retell`): its last death or
    /// return may have been lost with the old one ([`Lives::to_tell_again`]).
    pub(in crate::online) fn tell_again(&mut self, session: nvf_net::sessions::SessionId) {
        if self.last_word.contains_key(&session) {
            self.again.insert(session);
        }
    }

    /// The server: what `session` is told again of its death or return once its stream
    /// started again; `down`: its own game says it lies dead now. Held dead, its body's word
    /// (a game that heard it takes nothing from it twice). Back, and dead only in its own
    /// game: it never heard that it is back. Back and up there: it heard, and a second word
    /// would only take it from where it went since and give the kit twice.
    pub(crate) fn to_tell_again(&self, session: nvf_net::sessions::SessionId, down: bool) -> Option<&nvf_net::repl::Life> {
        use nvf_net::repl::Life;
        let word = self.last_word.get(&session)?;
        match word {
            Life::Body { .. } => self.holds_dead(session).then_some(word),
            Life::SpawnAt { .. } => (down && !self.holds_dead(session)).then_some(word),
            _ => None,
        }
    }
}
