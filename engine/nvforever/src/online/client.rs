//! What only a player's game runs ([`super::Role::Player`]: every run but `--server`, at
//! the main menu too, where it may join a server): its systems, added by [`add`] and by
//! nothing else, so none of them runs on the server. Docs/design/online-server.md §26.1.

use super::*;

/// A player's game's systems, in the frame's order ([`OnlineSet`]).
pub(super) fn add(app: &mut App) {
    app
        // The server's world followed: its NPCs' looks and places, the syncing screen
        // and the joining flow.
        .add_systems(Update, (follow_looks, follow_npcs, (syncing::syncing, syncing::join_flow).chain()).chain().in_set(OnlineSet::Follow))
        // This player's movement predicted and the server's answers taken (`predict`,
        // §18.2).
        .add_systems(Update, predict_client.after(take_events).before(stand_ins))
        // The services a server's player is offered (`fnv_game::Game::online_services`).
        .add_systems(Update, player_setup.before(nvf_play::PlaySet::Scripts))
        // A trip's arrival: also while the loading screen holds the game (the frame's
        // other online systems wait for it to end).
        .add_systems(Update, syncing::arrive.after(replication::replicate))
        // The server's NPCs' health, for the bars over their heads here (`world_marks`).
        .add_systems(Update, npc_health_heard.after(replication::replicate))
        .add_systems(Update, hold_joining_world.before(nvf_play::PlaySet::Scripts))
        .add_systems(Update, (replication::dismember_in, replication::grass_fire_in, replication::corpses_in).after(replication::replicate))
        // On the slide marker before the camera is placed, so the frame shows its view.
        .add_systems(Update, (leave::guest_leaves.before(crate::handoff::leave), leave::tell_ended));
}
