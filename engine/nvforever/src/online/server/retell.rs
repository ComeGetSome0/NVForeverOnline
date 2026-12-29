//! A stream started again: what was told on the old one is told again
//! (docs/design/online-server.md §26.251).
//!
//! The link starts a player's reliable stream again when it stops (§26.50) or its state
//! queue runs over (§26.52), and drops what waited on the old one. `replication` then sends
//! the world's state afresh. Much else is told only when it changes, against a table of what
//! each session was last told: with that table kept, a line lost with the old stream was
//! never said again, for as long as the session lasted. So each such table forgets the
//! session here, or marks what it holds of it as unlike anything, and its own system tells
//! it all again at its next round.
//!
//! What is told once and in no table: a death and a return (`life`, [`Lives::again`]); the
//! answers to a trade or a pocket's move, which the player's game asks for again by their
//! numbers (`client::trade`, `client::stash`); the open container, which it opens again.
//! Lines (chat, notices, a safe zone's greeting) are not said again.
//!
//! [`Lives::again`]: crate::online::life::Lives

use super::{building::Building, captures::Captures, factions::Factions, grants::Grants, housing::Housing, travel_points::TravelPoints};
use crate::online::{gm::Gms, party::Parties, OnlineState};
use bevy::prelude::*;

/// The server, each frame, after the link's events (module notes).
#[allow(clippy::too_many_arguments)]
pub(super) fn tell_again(
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut parties: ResMut<Parties>,
    mut gms: ResMut<Gms>,
    mut housing: ResMut<Housing>,
    mut building: ResMut<Building>,
    mut factions: ResMut<Factions>,
    mut points: ResMut<TravelPoints>,
    mut captures: ResMut<Captures>,
    mut grants: ResMut<Grants>,
) {
    if online_state.restarted.is_empty() {
        return;
    }
    for s in std::mem::take(&mut online_state.restarted) {
        online_state.stash.tell_again(s);
        online_state.terminals.tell_again(s);
        parties.tell_again(s);
        gms.told.remove(&s);
        housing.tell_again(s);
        building.tell_again(s);
        factions.tell_again(s);
        points.tell_again(s);
        captures.tell_again(s);
        grants.tell_again(s);
        chars.needs.tell_again(s);
        chars.life.tell_again(s);
    }
}
