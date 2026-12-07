//! The player layer (private fork, docs/design/online-server.md §5.4, phase P5a): code
//! that means "a player" asks so here instead of naming `FormId::PLAYER_REF`, so it holds
//! for every player of an online game or an online server.
//!
//! - [`Game::is_player`]: a real player. In solo and online the player and online's other
//!   players' actors (`Game::online_actors`); on an online server its players' actors only,
//!   never the server's own player, which nobody plays (nvforever `online.rs`'s ghost).
//! - [`Game::is_any_player`]: a player or the server's own player, for "not an NPC".
//! - [`Game::players`]: every real player, the player first where there is one, then the
//!   others in join order.
//! - Online's [`Game::as_player`] stays for what the world's actors take a player for in
//!   friendship and enmity: one side, keyed by `PLAYER_REF` [design §5.2].
//!
//! A test keeps the count of `PLAYER_REF` in the server-side crates from growing
//! (`tests/player_ref_guard.rs`); each system moved to these questions lowers its count.

use crate::Game;
use fnv_sim::FormId;

impl Game<'_> {
    /// Whether `r` is a real player (module notes).
    pub fn is_player(&self, r: FormId) -> bool {
        if self.online_server {
            self.is_online_actor(r)
        } else {
            r == FormId::PLAYER_REF || self.is_online_actor(r)
        }
    }

    /// Whether `r` is a player or the server's own player: anyone the world's actors do
    /// not count among themselves ("not an NPC"). The same as [`Game::is_player`] but on
    /// an online server, where it also takes the server's ghost.
    pub fn is_any_player(&self, r: FormId) -> bool {
        r == FormId::PLAYER_REF || self.is_online_actor(r)
    }

    /// Every real player (module notes).
    pub fn players(&self) -> Vec<FormId> {
        let others = self.online_actors.keys().copied();
        if self.online_server {
            others.collect()
        } else {
            std::iter::once(FormId::PLAYER_REF).chain(others).collect()
        }
    }
}
