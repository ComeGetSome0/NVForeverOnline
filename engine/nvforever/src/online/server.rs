//! What only an online server runs (`--server`, [`super::Role::Server`]): its systems,
//! added by [`add`] and by nothing else, so none of them runs in a player's game and none
//! has to ask which game it is in. Docs/design/online-server.md §26.1.

use super::*;

pub mod admin;
pub(super) mod areas;
pub(super) mod authority;
pub(crate) mod bank;
pub(super) mod beats;
pub(super) mod stocks;
pub(crate) mod lang;
pub(super) mod checks;
pub(super) mod combat_lock;
pub(super) mod doctors;
pub(super) mod drowning;
pub mod events;
pub mod loot;
pub(super) mod far_combat;
pub mod gate;
pub(super) mod hits;
pub(super) mod loose;
pub(super) mod needs;
pub mod offline_body;
pub(super) mod ops;
pub(super) mod holdings;
pub mod factions;
pub mod building;
pub mod housing;
pub(super) mod ownership;
pub(super) mod passages;
pub(super) mod quick_use;
pub(super) mod placed;
pub mod respawn;
pub(super) mod revisions;
pub mod roles;
pub mod scripting;
pub(super) mod sessions;
pub mod snapshot;
pub(super) mod teleport;
pub mod vendors;
pub mod world_loot;
pub(super) mod world;
pub(super) mod replication;
pub(super) mod content_http;
pub mod update;
pub mod quests;
pub mod rules;
pub(super) mod plugins;
pub(super) mod keys;
pub(super) mod characters;
pub(super) mod resources;
pub(super) mod accounts;
pub(super) mod life;
pub(super) mod party;
pub(super) mod plugin_sync;
pub(super) mod stash;
pub(super) mod terminals;
pub(super) mod traps;
pub(super) mod voice;
pub(super) mod chat;
pub(super) mod gm;
pub(super) mod zones;
pub(super) mod standing;
pub(super) mod trade;
pub(super) mod creation;
pub(super) mod wagers;
mod blackjack;
mod travel_points;
pub mod captures;
mod grants;
mod retell;
mod noticed;

/// The server's systems, each in its phase ([`OnlineSet`], stage 5, online-server.md
/// §26.47). Within a phase the order is said where one system needs another's work.
pub(super) fn add(app: &mut App) {
    use OnlineSet::*;
    app.init_resource::<admin::Admin>()
        .init_resource::<blackjack::BlackjackTables>()
        // The frame's work timed for the status line (`work_ms`, §26.60).
        .add_systems(First, admin::frame_began)
        .add_systems(Last, admin::frame_ended)
        .init_resource::<events::Events>()
        .init_resource::<vendors::Vendors>()
        .init_resource::<world_loot::WorldLoot>()
        .init_resource::<travel_points::TravelPoints>()
        .init_resource::<housing::Housing>()
        .init_resource::<building::Building>()
        .init_resource::<factions::Factions>()
        .init_resource::<captures::Captures>()
        .init_resource::<grants::Grants>()
        // Receive: its players' messages sorted into each system's queue, after the link's
        // events (`replication::receive`).
        .add_systems(Update, replication::receive.after(take_events).in_set(Receive))
        // A stream started again: what was told on the old one is told again (`retell`,
        // §26.251).
        .add_systems(Update, retell::tell_again.after(take_events).in_set(Receive))
        // Its players hear only those near them (P4, [`share_interest`]).
        .add_systems(Update, share_interest.after(take_events))
        // Who knows of each player, for its sneak attacks (`noticed`, §26.252): once the
        // hits of this frame are judged.
        .add_systems(Update, noticed::tell_noticed.after(take_events))
        // And by voice, those within its voice range (`voice`, §26.145).
        .add_systems(Update, voice::share_voice.after(take_events))
        // A player's movement run on the server (`predict`, §18.2), before its stand-in is
        // put where the server holds it.
        .add_systems(Update, predict_server.after(take_events).before(stand_ins))
        .add_systems(Update, stand_in_spaces.after(stand_ins))
        .add_systems(Update, server_setup.before(nvf_play::PlaySet::Scripts))
        // Persisted: the operations' writes that came back from the database's thread and
        // their answers sent, the gifts waiting for a character given (`ops`, stage 4).
        .add_systems(Update, ops::ops_server.in_set(Persisted))
        // Commands: each system takes its own queue.
        .add_systems(
            Update,
            (
                // Its plugins to each player and handed out before the log-in
                // (`plugin_sync`), then the accounts (`accounts`), then a new character
                // made in the menus and checked (`creation`).
                (plugin_sync::plugin_sync_server, accounts::accounts_server, creation::make_characters_server).chain(),
                // Deaths and respawns (`life`): a dead player's things go to its body before
                // the stash's moves are read; merchants' presets and restocks (§26.35) after
                // the kept containers are put, and the containers loot presets name by
                // Editor ID (`world_loot`, §26.161).
                (life::lives_server, stash::share_containers_server, vendors::vendors_server, world_loot::world_loot_server).chain(),
                // The chat's lines passed on (`chat`); the game master's asks (`gm`, §26.26);
                // barter and crafting (`trade`, §18.3); stakes, wins and trades between
                // players (`wagers`, §26.6); the safe zones (`zones`); Hardcore mode and
                // godmode (`standing`, §26.25); drops and pickups (`replication`, §26.41).
                chat::chat_server,
                gm::gm_server,
                // The parties: who plays with whom (`party`, §26.84), after the chat's `/party`.
                party::party_server.after(chat::chat_server),
                // The players' houses: who owns which and who comes in (`housing`, §26.104),
                // after the parties (a party's members come in with the owner).
                housing::housing_server.after(chat::chat_server).after(party::party_server),
                // What an owner builds in its house (`building`, §26.130), after the houses'
                // round (whose house is whose).
                building::building_server.after(chat::chat_server).after(housing::housing_server),
                // The players' own factions (`factions`, §26.123), after the chat's `/faction`.
                factions::factions_server.after(chat::chat_server),
                // The server's own terminals: the bank's pages (`terminals`, §26.59).
                terminals::terminals_server,
                // The trips between travel points (`travel_points`, §26.212), which the
                // terminals' round hears.
                travel_points::travel_points_server.after(terminals::terminals_server),
                // The points the factions capture (`captures`, §26.293), after the terminals'
                // round, which hears theirs used, and the factions' (who is of which).
                captures::captures_server.after(terminals::terminals_server).after(factions::factions_server),
                trade::trades_server,
                // The blackjack tables the server deals (`blackjack`, §26.177), before the
                // stakes and wins they pay.
                blackjack::blackjack_server.before(wagers::wagers_server),
                wagers::wagers_server,
                zones::safe_zones_server,
                standing::standing_server.before(nvf_play::PlaySet::Scripts),
                replication::loose_server,
                // Mines, charges, rigged traps and gas clouds (`traps`, §26.306), after the
                // drops (a mine's item taken before it is laid).
                traps::traps_server.after(replication::loose_server).before(nvf_play::PlaySet::Scripts),
                // Its operator's commands and its status line (`admin`, §26).
                admin::admin,
            )
                .in_set(Commands),
        )
        // The locks each player passes, of both (`grants`, §26.300).
        .add_systems(Update, grants::grants_server.after(housing::housing_server).after(captures::captures_server).in_set(Commands))
        // Simulate: the NPCs round each player go to it, and the areas round the players run
        // (`areas`); then fights far from the server's own place (item 129), the world's
        // objects back on their own clocks (`respawn`, §26.28) and its events (`events`,
        // §26.32: a dungeon's door on a schedule, after the respawn's round so a dungeon
        // made anew is not undone by it).
        .add_systems(Update, (share_npcs, areas::online_areas, (far_combat::far_fights, (respawn::world_respawn, events::events_server).chain())).chain().in_set(Simulate))
        // Commit: its players' characters kept (`characters`: their messages taken, the
        // database's reads, the stand-ins dressed, the server's own moves and saves), then
        // the containers it made at run time and the numbers reserved (`placed`, §26.46),
        // its world kept in its database (`snapshot`). The progress phase's rewards and XP
        // (`progress`, after this) are kept by the next frame's commit.
        .add_systems(Update, (characters::keep_characters, (placed::placed_server, snapshot::take_snapshots)).chain().in_set(Commit))
        // Replicate: what the stream carries of this frame, before it is written.
        .add_systems(Update, (replication::dismember_out, replication::broken_out, replication::grass_fire_out, replication::corpses_out, replication::falls_out, traps::traps_out).before(replication::replicate).in_set(Replicate))
        // §26.63: the server's Lua scripts, after the world's frame and before it is kept.
        .add_systems(Update, scripting::scripts_server.after(Simulate).before(Commit))
        .add_systems(Last, leave::host_ends);
    app.insert_non_send(scripting::Scripts::default());
}
