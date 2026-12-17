//! The online server's network (private fork of NVForever): an online server and up to
//! `net::MAX_GUESTS` players, each running its own game and seeing the others as NPCs.
//! `net` is the link and its messages, `rel` the reliable stream, `secure` the encrypted
//! handshake, `repl` the replication stream's items, `parts` a message cut in parts and `sessions`
//! a server's players' sessions (who each is, and where its session is in its life),
//! `rules` who may send each kind of message;
//! the game side is `engine/nvforever/src/online.rs`.

pub mod net;
pub mod parts;
pub mod rel;
pub mod repl;
pub mod rules;
pub mod secure;
pub mod sessions;
