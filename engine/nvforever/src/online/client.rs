//! What only a player's game runs ([`super::Role::Player`]: every run but `--server`, at
//! the main menu too, where it may join a server): its systems, added by [`add`] and by
//! nothing else, so none of them runs on the server. Docs/design/online-server.md §26.1.

use super::*;

pub(super) mod revive;
pub(super) mod syncing;
pub(super) mod world;
pub(super) mod replication;
pub(super) mod falls;
pub(super) mod content_http;
pub(super) mod plugins;
pub(super) mod leave;
pub(super) mod faction_tags;
pub(super) mod houses;
pub(super) mod script_windows;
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

/// A player's game's systems, in the frame's order ([`OnlineSet`]).
pub(super) fn add(app: &mut App) {
    app
        // The server's world followed: its NPCs' looks and places, the syncing screen
        // and the joining flow.
        .add_systems(Update, (follow_looks, follow_npcs, (syncing::syncing, syncing::join_flow, syncing::sync_progress).chain()).chain().in_set(OnlineSet::Follow))
        // This player's own character (`characters`): after the stream and the progress
        // (the server's answers of this frame).
        .add_systems(Update, characters::keep_characters.after(progress))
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
        // The server's NPCs that came back are made anew here (`respawned_npcs`, §26.28).
        .add_systems(Update, respawned_npcs.after(replication::replicate).after(replication::ash_in))
        .add_systems(Update, hold_joining_world.before(nvf_play::PlaySet::Scripts))
        .add_systems(Update, (replication::dismember_in, replication::broken_in, replication::ash_in, replication::grass_fire_in).after(replication::replicate))
        // The bodies that fall in the server's world and in the other players' games fall
        // here as there, and lie as they lie there; this player's own is told
        // (`falls`, §26.305).
        .init_resource::<falls::Falls>()
        .add_systems(Update, (falls::falls_in, replication::corpses_in, falls::own_fall_out).chain().after(replication::replicate))
        // On the slide marker before the camera is placed, so the frame shows its view.
        .add_systems(Update, (leave::guest_leaves.before(crate::handoff::leave), leave::tell_ended))
        // The chat box's lines sent and shown (`chat`).
        .add_systems(Update, chat::chat_client.after(replication::replicate))
        // A level earned waits behind a notice instead of opening its menu by itself
        // (`nvf_play::levelup_notice`, online-server.md §26.30).
        .add_systems(Update, levelup_by_notice.before(nvf_play::PlaySet::Ui))
        // The game master window's role and asks (`gm`, §26.26).
        .add_systems(Update, gm::gm_client.after(replication::replicate))
        // This player's party as the server says it, and its asks (`party`, §26.84).
        .add_systems(Update, party::party_client.after(replication::replicate).before(nvf_play::PlaySet::Ui))
        // The houses as the server tells them, for the panel at a house's door, and what
        // this player buys there (`houses`, §26.119).
        .add_systems(Update, houses::houses_client.after(replication::replicate).before(nvf_play::PlaySet::Ui))
        // Each player's faction as the server tells it, for the line over its name tag, and
        // the key's ask for the factions' window (`faction_tags`, §26.123).
        .add_systems(Update, faction_tags::factions_client.after(replication::replicate).before(nvf_play::PlaySet::Ui))
        .add_systems(Update, script_windows::windows_client.after(replication::replicate).before(nvf_play::PlaySet::Ui))
        // The server's own terminals: its list, its pages and what this player chooses
        // (`terminals`, §26.59).
        .add_systems(Update, terminals::terminals_client.after(replication::replicate).before(nvf_play::PlaySet::Ui))
        .add_systems(Update, trade::trades_client.after(replication::replicate))
        // What this player stakes, wins and trades (`wagers`, §26.6).
        .add_systems(Update, wagers::wagers_client.after(replication::replicate).before(characters::keep_characters))
        // The server's notices (`zones`).
        .add_systems(Update, zones::safe_zones_client.after(replication::replicate))
        // The server's Hardcore mode and this player's godmode (`standing`, §26.25).
        .add_systems(Update, standing::standing_client.after(replication::replicate))
        .add_systems(Update, standing::equip_client.after(replication::replicate))
        // The server's mines, charges, rigged traps and gas clouds: what this player does
        // with them, and what the server says of them (`traps`, §26.306).
        .add_systems(Update, traps::traps_client.after(replication::replicate).before(nvf_play::PlaySet::Ui))
        // Voice chat (`voice`, §26.145): this player's voice sent, the others' heard and their
        // mouths moved.
        .add_systems(Update, voice::voice_client.after(replication::replicate).after(take_events))
        // The server's plugins checked and fetched before the log-in (`plugin_sync`).
        .add_systems(Update, plugin_sync::plugin_sync_client.after(replication::replicate).before(accounts::accounts_client).before(syncing::syncing))
        // The accounts (`accounts`): a log-in before a character is kept.
        .add_systems(Update, accounts::accounts_client.after(replication::replicate).before(characters::keep_characters))
        // A new character made in the menus and checked by the server (`creation`).
        .add_systems(Update, creation::make_characters_client.after(accounts::accounts_client).before(characters::keep_characters))
        // The shared containers (`stash`), after the stream is read.
        .add_systems(Update, stash::share_containers_client.after(replication::replicate).after(trade::trades_client))
        // Deaths and respawns (`life`): a dead player's things go to its body before the
        // stash's moves are read.
        .add_systems(Update, life::lives_client.after(replication::replicate).before(stash::share_containers_client));
}

/// The level-up by notice while this game plays on a server (`nvf_play::levelup_notice`).
fn levelup_by_notice(online_state: Res<OnlineState>, notice: Option<ResMut<nvf_play::levelup_notice::LevelUpNotice>>) {
    let Some(mut n) = notice else { return };
    let on = online_state.server_heard();
    if n.on != on {
        info!("levelup notice: {}", if on { "on (an online server's player)" } else { "off" });
        n.on = on;
    }
}
