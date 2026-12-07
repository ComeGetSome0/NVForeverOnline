//! The play side of the online game (docs/design/online-server.md): the other players'
//! voices and heads, their companions, being downed, progress, the social screens
//! ([`social`]), conversations ([`dialogue`]) and the shared tables ([`minigames`]).

pub mod audio;
pub mod companions;
pub mod dialogue;
pub mod downed;
pub mod heads;
pub mod minigames;
pub mod progress;
pub mod social;
