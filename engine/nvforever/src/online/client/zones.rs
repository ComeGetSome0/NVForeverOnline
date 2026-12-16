//! The player's game's side of [`crate::online::zones`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::zones::*;
use crate::online::OnlineState;
use bevy::prelude::*;

/// A player's game, each frame: the server's notices on this player's screen.
pub fn safe_zones_client(online_state: Res<OnlineState>, mut zones: ResMut<Zones>, mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>) {
    if online_state.link.is_none() {
        if zones.zones.is_some() || !zones.notices.is_empty() {
            *zones = Zones::default();
        }
        return;
    }
    for n in std::mem::take(&mut zones.notices) {
        info!("zones: the server says: {n}");
        if let Some(c) = corner.as_deref_mut() {
            c.push(n.into());
        }
    }
}
