//! The play side of the online game (docs/design/online-server.md): the other players'
//! voices and heads, their companions, being downed, progress, the social screens
//! ([`social`]), this player's party ([`party`]), the houses' panel ([`houses`]), the players' factions ([`factions`]), conversations ([`dialogue`]) and the shared
//! tables ([`minigames`]).

pub mod audio;
pub mod casings;
pub mod capture;
pub mod combat_lock;
pub mod companions;
pub mod dialogue;
pub mod downed;
pub mod heads;
pub mod factions;
pub mod build;
pub mod houses;
pub mod journal;
pub mod minigames;
pub mod party;
pub mod progress;
pub mod quick_use;
pub mod repairs;
pub mod settings;
pub mod social;
pub mod still_things;
pub mod sync_screen;

/// A player as the other players' games know it: its character's public id (nvf-net's
/// `net::PlayerId`, online-server.md §26.57), the same over reconnects and server restarts
/// and never another's; never [`SERVER`]. The tables, the social screens and the minigames'
/// views name players by it (they go between games: a link's slot is the server's address
/// of a player only).
pub type PlayerId = u32;

/// The server's own id on the wire (nvf-net's `net::NOBODY`): what its table views and
/// actions carry (the arm wrestling matches it decides, §26.60). It is no player.
pub const SERVER: PlayerId = 0;
