//! What only an online server runs (`--server`, [`super::Role::Server`]): its systems,
//! added by [`add`] and by nothing else, so none of them runs in a player's game and none
//! has to ask which game it is in. Docs/design/online-server.md §26.1.

use super::*;

pub mod admin;
pub(super) mod areas;
pub(super) mod authority;
pub(super) mod checks;
pub mod events;
pub mod loot;
pub(super) mod far_combat;
pub(super) mod gate;
pub(super) mod hits;
pub(super) mod loose;
pub(super) mod needs;
pub(super) mod ops;
pub(super) mod holdings;
pub(super) mod ownership;
pub(super) mod passages;
pub(super) mod placed;
pub mod respawn;
pub mod roles;
pub(super) mod sessions;
pub mod snapshot;
pub mod vendors;
pub(super) mod world;

/// The server's systems, in the frame's order ([`OnlineSet`]).
pub(super) fn add(app: &mut App) {
    app
        // The NPCs round each player go to it, and the areas round the players run
        // (`areas`), before the replication stream is written.
        .add_systems(Update, (share_npcs, areas::online_areas).chain().in_set(OnlineSet::World))
        // Its players hear only those near them (P4, [`share_interest`]).
        .add_systems(Update, share_interest.after(take_events))
        // A player's movement run on the server (`predict`, §18.2), before its stand-in is
        // put where the server holds it.
        .add_systems(Update, predict_server.after(take_events).before(stand_ins))
        .add_systems(Update, server_setup.before(nvf_play::PlaySet::Scripts))
        // Its world kept in its database (`snapshot`).
        .add_systems(Update, snapshot::take_snapshots)
        // Its commands and its status line (`admin`, §26).
        .init_resource::<admin::Admin>()
        .add_systems(Update, admin::admin.before(snapshot::take_snapshots))
        .add_systems(Update, (replication::dismember_out, replication::grass_fire_out, replication::corpses_out).before(replication::replicate))
        .add_systems(Update, far_combat::far_fights.after(areas::online_areas).before(replication::replicate))
        // The world's objects come back on their own clocks (`respawn`, §26.28), once the
        // players' areas are known.
        .add_systems(Update, respawn::world_respawn.after(areas::online_areas).before(replication::replicate))
        // The server's events (`events`, §26.32): a dungeon's door on a schedule, after the
        // respawn's round so a dungeon made anew is not undone by it.
        .init_resource::<events::Events>()
        .add_systems(Update, events::events_server.after(respawn::world_respawn).before(replication::replicate))
        .add_systems(Last, leave::host_ends)
        // The chat's lines passed on (`chat`).
        .add_systems(Update, chat::chat_server.after(replication::replicate))
        // The game master tools (`gm`, §26.26): who is one, and the items it asks for.
        .add_systems(Update, gm::gm_server.after(replication::replicate))
        // Barter and crafting the server makes (`trade`, §18.3).
        .add_systems(Update, trade::trades_server.after(replication::replicate))
        // Stakes, wins and trades between players (`wagers`, §26.6).
        .add_systems(Update, wagers::wagers_server.after(replication::replicate).before(characters::keep_characters))
        // The safe zones (`zones`): who entered or left one.
        .add_systems(Update, zones::safe_zones_server.after(replication::replicate))
        // Hardcore mode and godmode (`standing`, §26.25).
        .add_systems(Update, standing::standing_server.after(replication::replicate).before(nvf_play::PlaySet::Scripts))
        // Its plugins to each player and handed out before the log-in (`plugin_sync`).
        .add_systems(Update, plugin_sync::plugin_sync_server.after(replication::replicate).before(accounts::accounts_server))
        // The accounts (`accounts`): a log-in before a character is kept.
        .add_systems(Update, accounts::accounts_server.after(replication::replicate).before(characters::keep_characters))
        // A new character made in the menus and checked by the server (`creation`).
        .add_systems(Update, creation::make_characters_server.after(accounts::accounts_server).before(characters::keep_characters))
        // The shared containers (`stash`), after the stream is read.
        .add_systems(Update, stash::share_containers_server.after(replication::replicate))
        // Merchants' presets and restocks (§26.35), after the kept containers are put.
        .init_resource::<vendors::Vendors>()
        .add_systems(Update, vendors::vendors_server.after(stash::share_containers_server))
        // Deaths and respawns (`life`): a dead player's things go to its body before the
        // stash's moves are read.
        .add_systems(Update, life::lives_server.after(replication::replicate).before(stash::share_containers_server))
        // The operations' writes kept and their answers sent (`ops`, stage 4), after every system
        // that makes them.
        .add_systems(Update, ops::ops_server.after(trade::trades_server).after(stash::share_containers_server).after(wagers::wagers_server).after(life::lives_server).after(progress).after(replication::replicate))
        // The containers it made at run time and the numbers reserved (`placed`, §26.46),
        // after the systems that make or take them away.
        .add_systems(Update, placed::placed_server.after(ops::ops_server).after(admin::admin).after(events::events_server).after(respawn::world_respawn));
}
