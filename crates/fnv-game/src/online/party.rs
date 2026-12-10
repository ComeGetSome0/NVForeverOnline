//! Parties on an online server (docs/design/online-server.md §23, §26.83; the owner,
//! 2026-12-10): which players play together, as the game's rules see it.
//!
//! The server owns the parties (who invited whom, the leader: the engine's
//! `online::party`) and puts their membership here by each player's stand-in actor
//! ([`Game::set_online_parties`]), so the game's own rules and its scripts ask one place:
//!
//! - **A kill's XP** (`crate::online::kills`) is split between the killer and the members
//!   of its party near the kill ([`OnlineParties::xp_range`]); a player in no party
//!   shares with nobody.
//! - **Quests and scripts** ask [`Game::party_of`], [`Game::party_members`] and
//!   [`Game::in_same_party`] (a group quest's copy by party, §23, is not built yet).
//!
//! Not saved: a party lasts while its members are on the server.

use crate::game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// How near a kill a party's member earns its part, game units [design: §23].
pub const XP_RANGE: f64 = 5000.0;

/// The parties as the game's rules read them.
#[derive(Debug, Clone, PartialEq)]
pub struct OnlineParties {
    /// A player's actor (the host's `PLAYER_REF` or a stand-in) → its party's number.
    /// A player in no party is not here.
    pub of: BTreeMap<FormId, u32>,
    /// A party's number → its leader's actor.
    pub leaders: BTreeMap<u32, FormId>,
    /// How near the kill a member earns its part (game units, in the kill's space).
    pub xp_range: f64,
    /// What each member beyond the first adds to a kill's XP before it is split, as a
    /// part of it (0: the kill's XP is only split; 0.1: two members share 110 %).
    pub xp_bonus: f64,
}

impl Default for OnlineParties {
    fn default() -> Self {
        OnlineParties { of: BTreeMap::new(), leaders: BTreeMap::new(), xp_range: XP_RANGE, xp_bonus: 0.0 }
    }
}

/// Each member's part of a kill worth `xp` shared by `members` players: the XP, with
/// `bonus` of it more for each member beyond the first, in equal parts rounded down, at
/// least 1 (none of no XP). One member has it all.
pub fn split(xp: f64, members: usize, bonus: f64) -> f64 {
    if xp <= 0.0 || members == 0 {
        return 0.0;
    }
    if members == 1 {
        return xp;
    }
    let n = members as f64;
    (xp * (1.0 + bonus.max(0.0) * (n - 1.0)) / n).floor().max(1.0)
}

impl Game<'_> {
    /// The party `player` (an actor) is in.
    pub fn party_of(&self, player: FormId) -> Option<u32> {
        self.online_parties.of.get(&player).copied()
    }

    /// The members of `player`'s party, itself among them; empty when it is in none.
    pub fn party_members(&self, player: FormId) -> Vec<FormId> {
        match self.party_of(player) {
            Some(party) => self.online_parties.of.iter().filter(|(_, p)| **p == party).map(|(a, _)| *a).collect(),
            None => Vec::new(),
        }
    }

    /// Whether `a` and `b` are in one party (a player with itself only when it is in one).
    pub fn in_same_party(&self, a: FormId, b: FormId) -> bool {
        self.party_of(a).is_some_and(|p| self.party_of(b) == Some(p))
    }

    /// The leader of `player`'s party.
    pub fn party_leader(&self, player: FormId) -> Option<FormId> {
        self.party_of(player).and_then(|p| self.online_parties.leaders.get(&p).copied())
    }

    /// The server's parties as they are now (`of`: each member's actor and its party;
    /// `leaders`: each party's leader).
    pub fn set_online_parties(&mut self, of: BTreeMap<FormId, u32>, leaders: BTreeMap<u32, FormId>) {
        self.online_parties.of = of;
        self.online_parties.leaders = leaders;
    }

    /// The other members of `player`'s party within the party's XP range of `target`, in
    /// its space.
    pub(crate) fn party_mates_near(&self, player: FormId, target: FormId) -> Vec<FormId> {
        let range = self.online_parties.xp_range;
        self.party_members(player).into_iter().filter(|m| *m != player).filter(|m| crate::nvse_showoff5::distance_in(&self.world, *m, target).is_some_and(|d| d <= range)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kill_is_split_in_equal_parts_with_the_bonus() {
        assert_eq!(split(50.0, 1, 0.0), 50.0);
        assert_eq!(split(50.0, 2, 0.0), 25.0);
        assert_eq!(split(50.0, 3, 0.0), 16.0);
        assert_eq!(split(50.0, 2, 0.1), 27.0);
        assert_eq!(split(1.0, 4, 0.0), 1.0, "at least 1 each");
        assert_eq!(split(0.0, 4, 0.5), 0.0);
        assert_eq!(split(50.0, 1, 0.5), 50.0, "alone: no bonus");
    }
}
