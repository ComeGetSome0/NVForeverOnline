//! The game's side of the online game: the other players' characters as the server keeps
//! them ([`character`]), their rules ([`rules`], [`perks`]), the services NPCs give them
//! ([`services`]), their merchants ([`traders`]) and their kills and hits ([`kills`]), their parties ([`party`]), the boxes that turn into
//! what is in them ([`unpack`]), the traps a player lays a hand on ([`rigs`]), and the rules of the
//! server's operations on items ([`ops`]) and its bank ([`bank`]) (docs/design/online-server.md).

pub mod bank;
pub mod character;
pub mod kills;
pub mod ops;
pub mod party;
pub mod perks;
pub mod rigs;
pub mod rules;
pub mod services;
pub mod traders;
pub mod trips;
pub mod unpack;

#[cfg(test)]
mod actor_tests;
