//! The locks each player passes though they stay shut in the world
//! (docs/design/online-server.md §26.298): the doors of the houses it may come into
//! (`housing`, §26.104) and the chests of the capture points open to it (`captures`). Both
//! are one list in the player's game (`repl::House::Doors`,
//! `fnv_sim::World::set_granted_doors`), so it is put together and told here, whole, when it
//! changes and once to each new session.

use super::{captures, housing::Housing};
use crate::online::{OnlineState, Sessions};
use bevy::prelude::*;
use nvf_net::repl;
use nvf_net::sessions::{Phase, SessionId};
use std::collections::BTreeMap;

/// What each player was last told it passes.
#[derive(Resource, Default)]
pub struct Grants {
    told: BTreeMap<SessionId, Vec<u32>>,
}

impl Grants {
    /// A stream started again (`server::retell`): told again.
    pub(super) fn tell_again(&mut self, s: SessionId) {
        self.told.remove(&s);
    }
}

/// The list told: the chests first (they are few and open for a minute), as many as fit.
fn list(chests: Vec<u32>, doors: &[u32]) -> Vec<u32> {
    chests.into_iter().chain(doors.iter().copied()).take(repl::HOUSE_DOORS_MAX).collect()
}

/// The server, each frame, after the houses' and the captures' rounds (module notes).
pub(super) fn grants_server(online_state: Res<OnlineState>, sessions: Res<Sessions>, housing: Res<Housing>, mut grants: ResMut<Grants>) {
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    grants.told.retain(|s, _| sessions.live(*s));
    for e in sessions.iter().filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing)) {
        let all = list(captures::opened(e.id), housing.passes(e.id));
        if grants.told.get(&e.id) != Some(&all) {
            link.send_to(e.id, repl::pack_house(&repl::House::Doors { doors: all.clone() }));
            grants.told.insert(e.id, all);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chest_open_now_is_told_before_the_houses_doors() {
        assert_eq!(list(vec![9], &[1, 2]), [9, 1, 2]);
        let many: Vec<u32> = (0..100).collect();
        let all = list(vec![900], &many);
        assert_eq!((all.len(), all[0]), (repl::HOUSE_DOORS_MAX, 900));
    }
}
