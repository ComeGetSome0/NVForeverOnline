//! This player's party on an online server, as its game knows it (docs/design/
//! online-server.md §23, §26.83; the owner, 2026-12-10). The server owns the parties:
//! this is what it last said (the members and the leader, an invitation waiting for this
//! player's answer, where the other members are) and what this player asks of it.
//! nvforever's `online::party` moves both over the link.
//!
//! - **Made on the interaction wheel** ([`crate::online::social`]): its Party slice on
//!   another player invites it, sends it out (the leader's) or leaves the party
//!   ([`PartyState::slice`]); an invitation is the social screens' Y/N prompt. The chat's
//!   `/party` does the same by name (the server's).
//! - **Pings** (`crate::world_marks`) are a party's: only a member pings, and only its
//!   party sees and hears it.
//! - **The maps** (`crate::pipboy::glance::OnlineMates`, filled by nvforever) show the
//!   party's members and no other player.
//!
//! Log lines: `party: …`.

use crate::online::PlayerId;
use bevy::prelude::*;

/// What this player asks the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Invite(PlayerId),
    /// Its answer to the invitation it holds.
    Answer(bool),
    Leave,
    Kick(PlayerId),
    /// A ping for its party (`crate::world_marks::PingMsg` encoded).
    Ping(Vec<u8>),
}

/// Where another member is, for the maps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemberPlace {
    pub player: PlayerId,
    pub interior: Option<u32>,
    pub world: u32,
    pub feet: [f32; 3],
    pub yaw: f32,
    /// Its health in percent.
    pub health: u8,
}

/// What the wheel's Party slice does on a player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slice {
    Invite,
    Kick,
    Leave,
    /// Nothing: why.
    Refused(&'static str),
}

impl Slice {
    /// The slice's words.
    pub fn label(&self) -> &'static str {
        match self {
            Slice::Invite | Slice::Refused(_) => "Invite to Party",
            Slice::Kick => "Remove from Party",
            Slice::Leave => "Leave Party",
        }
    }
}

/// This player's party (module notes).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct PartyState {
    /// On an online server: parties are the server's, and pings and the maps go by them.
    pub on: bool,
    /// The party's leader and members with their names, this player among them; no
    /// members: this player is in no party.
    pub leader: PlayerId,
    pub members: Vec<(PlayerId, String)>,
    /// Who invites this player (its id and name), until it answers or the server takes
    /// the invitation back.
    pub invited: Option<(PlayerId, String)>,
    /// Where the other members are, as the server last said.
    pub places: Vec<MemberPlace>,
    /// What this player asks, for nvforever to send.
    pub out: Vec<Ask>,
    /// The party's pings heard (the sender and `crate::world_marks::PingMsg` encoded).
    pub pings_in: Vec<(PlayerId, Vec<u8>)>,
}

impl PartyState {
    pub fn in_party(&self) -> bool {
        !self.members.is_empty()
    }

    /// Whether `id` is in this player's party.
    pub fn is_member(&self, id: PlayerId) -> bool {
        self.members.iter().any(|m| m.0 == id)
    }

    /// A member's name.
    pub fn name(&self, id: PlayerId) -> Option<&str> {
        self.members.iter().find(|m| m.0 == id).map(|m| m.1.as_str())
    }

    /// What the wheel's Party slice does on player `with`, for this player `me`: a member
    /// of its party is sent out by the leader, and is where another member leaves; anyone
    /// else is invited, by a player in no party (the first invitation taken makes one) or
    /// by its party's leader.
    pub fn slice(&self, me: Option<PlayerId>, with: PlayerId) -> Slice {
        let Some(me) = me.filter(|_| self.on) else { return Slice::Refused("Only on a server") };
        let leader = !self.in_party() || self.leader == me;
        match (self.is_member(with), leader) {
            (true, true) => Slice::Kick,
            (true, false) => Slice::Leave,
            (false, true) => Slice::Invite,
            (false, false) => Slice::Refused("Only the party's leader invites"),
        }
    }

    /// The server's word on the party. Whether it changed.
    pub fn told(&mut self, leader: PlayerId, members: Vec<(PlayerId, String)>) -> bool {
        if (self.leader, &self.members) == (leader, &members) {
            return false;
        }
        info!("party: {}", if members.is_empty() { "this player is in no party".to_string() } else { format!("{} member(s): {}", members.len(), members.iter().map(|m| if m.0 == leader { format!("{} (leader)", m.1) } else { m.1.clone() }).collect::<Vec<_>>().join(", ")) });
        self.places.retain(|p| members.iter().any(|m| m.0 == p.player));
        (self.leader, self.members) = (leader, members);
        true
    }

    /// Off the server: nothing of a party is left.
    pub fn clear(&mut self) {
        if *self != PartyState::default() {
            *self = PartyState::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheels_slice_by_who_leads_and_who_is_in() {
        let mut p = PartyState { on: true, ..Default::default() };
        assert_eq!(p.slice(Some(1), 2), Slice::Invite, "no party yet: the first invitation makes one");
        assert!(p.told(1, vec![(1, "Ann".into()), (2, "Bob".into())]));
        assert!(!p.told(1, vec![(1, "Ann".into()), (2, "Bob".into())]), "the same again");
        assert_eq!(p.slice(Some(1), 2), Slice::Kick);
        assert_eq!(p.slice(Some(1), 3), Slice::Invite);
        assert_eq!(p.slice(Some(2), 1), Slice::Leave);
        assert!(matches!(p.slice(Some(2), 3), Slice::Refused(_)));
        assert!(matches!(PartyState::default().slice(Some(1), 2), Slice::Refused(_)), "not on a server");
        assert_eq!((p.name(2), p.is_member(3)), (Some("Bob"), false));
    }
}
