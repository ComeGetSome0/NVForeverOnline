//! The online game (private fork, not upstream): an online server (`--server`, which has
//! no player of its own: [`server`], docs/design/online-server.md §20) and its players,
//! who join it from the main menu (Join Server, the server's address; the screens are
//! `nvf_play::lobby`) or with `--join <address>`. A player's own game never hosts (the
//! owner, 2026-11-29: the online server is the one multiplayer game). The protocol's and
//! the code's words "host" and "guest" are the server and a player.
//!
//! **The server's world.** The server runs the world: its NPCs are the only ones that
//! think (packages, fights, deaths), in the areas round its players (`areas`). It sends
//! each NPC near a player (where, facing, weapon out, sneaking, aim, attacks, dead;
//! [`share_npcs`]), and a player's game turns its own NPCs' AI off and draws them there
//! ([`follow_npcs`], `Residents::remote`). A player's hits on NPCs are not applied in its
//! game: they go to the server, which checks them (`authority`) and applies them as that
//! player's stand-in's (`nvf_play::combat::RemoteHit`), so the NPC reacts once, in the
//! one world, and every game sees it.
//!
//! **The players in the server's world.** On the server each player is an actor of the
//! world ([`stand_ins`]): a reference created from the player's record, its AI off, that
//! the network puts where the player is (disabled while the player is elsewhere, lost or
//! dead; deleted when it leaves, and never saved, `fnv_game::Game::online_actors`). The
//! world's actors take it for the player (`Game::as_player`): they detect it, hear its
//! shots ([`PuppetShot`]), attack it whenever they would attack the player, and fight it
//! back when its hits (applied as that actor's) provoke them. Their hits on it go to its
//! player (`CombatStats::online_hits`), whose game shows them on its own player.
//!
//! **Joining.** A welcomed game is marked the server's player once it runs
//! (`nvf_play::save::JoinAsked`, `JoinedServer`); until then nothing of the server's world
//! reaches it (its NPCs and clock), and its own world logic is held
//! ([`hold_joining_world`]). The server keeps the character (`characters`, `accounts`); a
//! player's game saves nothing of its own.
//!
//! **What a player does.** A player's game runs no story (the server's content mode,
//! online-server.md §4; `fnv_game::Game::is_remote_client`): no script of its game starts a
//! conversation with it, but it talks to any NPC it goes up to (`fnv_game::remote_talk`)
//! and plays at the casino tables. Its quest list, objectives, markers and quest messages
//! are its own. What a player unlocks is unlocked for everyone
//! (`nvf_play::lockpick::LockOpened`).
//!
//! Every game sends its player's place, feet and heading over `nvf_net::net` (the server
//! passes them to the players who hear it, [`share_interest`]), and draws the other
//! players as NPCs the network moves: engine-only puppets with a reference no load order
//! has, so no script, AI package or physics body ever sees or fights them (the same
//! drawing as the `--npc-travel` travellers, `nav::show_actor`).
//!
//! **The server's clock.** The server sends its game clock ([`net::ClockView`]) with its
//! TimeScale; a player's game sets its own to it when they differ, so the time of day,
//! and what NPCs do by it, is the same in every game.
//!
//! **The server's world on a player.** An NPC the server draws where the player is, the
//! player's game draws there too: one the server's scripts enabled is enabled there, and
//! one they moved is moved there ([`follow_npcs`]). An actor the server's scripts made (a
//! dynamic reference) is made in the player's world under the server's number, of the
//! server's base, and every NPC's leveled picks are read at the server's level and rolls,
//! so each looks the same on every screen ([`follow_looks`]); a player's own created
//! references are numbered above the server's ([`GUEST_CREATED`]). The server's world
//! wins: an NPC dead in the player's game but alive on the server stands up again
//! ([`place_like_host`]), and an actor the player's game draws that the server's world
//! does not have is disabled ([`not_in_hosts_world`]). What the server's scripts enabled
//! or disabled that is not an NPC it draws goes as its world's presence: every placed
//! reference whose own enabled flag differs from its plugin's ([`presence_of`],
//! `net::Msg::Presence`); a player's game takes those flags, and once it has the whole
//! list puts back its plugin's flag on what only its own game changed
//! ([`follow_presence`]). Doors go the same way ([`share_doors`]): one a player opens or
//! closes (or the server's world: a script's SetOpenState, an NPC) goes to everyone at
//! once (`net::Msg::Door`), and the server's doors whose open flag differs from their
//! plugin's go as a list, for a player who joins or arrives later. Lit campfires of
//! Burning Campfire Redone go the same way ([`campfires`]). The world as the server has
//! it reaches a player's game through the replication stream too (`replication`), behind
//! the syncing screen on joining (`syncing`).
//!
//! **What the server's NPCs say.** The lines the server's NPCs are saying (a scene
//! between two of them, a scripted Say or SayTo, a hello; `Game::speech`) go to the
//! players ([`net::LineView`]), whose games say them as the server does, voice and
//! subtitles, timed by the server and without their scripts (`Game::set_remote_speech`).
//!
//! **What they do.** Each state carries the weapon in hand, whether it is out, aimed or
//! down the sights, sneaking, in the air, the flashlight, what is worn, and counters of
//! the attacks and reloads begun: the puppet draws and holsters, crouches, aims (as a
//! fighter does, `npc_combat::Fighters::set_puppet`) and plays one attack or reload for
//! each the counter went up, so a lost packet loses none. A shot is heard where it is
//! fired (the gun's sound, near or distant, as an NPC's: [`shot_sound`]), and so is a
//! shot of an NPC a player follows. A puppet's flashlight is lit on it ([`peer_lights`]).
//! A puppet's head looks where its player's view does, up and down as far as a neck
//! goes ([`look_point`]); with a weapon out the whole body bends with the aim.
//!
//! **How they look.** Each game sends its player's look from the character creator
//! (race, sex, hair, eyes, face; [`encode_look`]) every `net::LOOK_EVERY`; the others draw
//! that player from the player's own record with it (`ActorWorld::looks`), as this game
//! draws its own body. Until a look comes, a player is drawn as [`Config::base`].
//!
//! **Down, not dead.** A player whose health runs out is down ([`downed`]): the body
//! drops as a ragdoll (here and on the others' screens) and the view stays with it,
//! without the death camera's slow motion (`death_cam::DeathCam::downed_online`) but
//! fading to black, where the downed screen says when and where it respawns
//! (`nvf_play::online::downed`). Nobody revives a player (owner, 2026-12-12,
//! online-server.md §26.111): after the server's wait a downed player comes back at the
//! spawn point the server offers (`life`). A player knocked down in its own game (a
//! blast) gets up there, and its puppet on the others' screens plays the get-up clip
//! from its own ragdoll's pose ([`revive`]).
//!
//! **Dropouts.** A player whose link goes quiet stays where it was last seen, frozen,
//! while the link reconnects (net.rs); only a player who quit or stayed away past
//! `net::GRACE` is removed. A player's token is kept in [`TOKEN_ENV`] and in its home, so
//! the server knows a game started again after a crash for the one that ended: it ends the
//! old one's session at once and the new one logs in as any (online-server.md §26.260).

use crate::actors::ActorWorld;
use crate::attack_anims::{Move, PlayAttack, Power, SwingPick};
use crate::locomotion::Locomotion;
use crate::nav::{show_actor, Who};
use crate::npc_combat::{Fighters, PuppetPose};
use crate::outfits::{Equipment, PuppetEquipment};
use crate::weapons::WeaponHold;
use crate::world::{Streamer, WorldData, WorldRoot};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use fnv_actor::weapon::AnimType;
use fnv_game::chargen::Look;
use fnv_sim::FormId;
use nvf_assets::actor::ActorParts;
use nvf_assets::model::ModelCtx;
use crate::locomotion::Dying;
use crate::residents::{RemotePose, Residents};
use nvf_net::net::{self, attack, flag, npc_flag, Event, Link, NpcState, Place, PlayerId, PlayerState, Session};
use nvf_play::lockpick::{LockOpened, OpenedBy};
use nvf_play::combat::{ActorHit, CombatStats, RelayedHit, RemoteHit};
use nvf_play::lobby::{Joining, LobbyRequest, LobbyState};
use nvf_play::online::minigames::tables::Tables;
use nvf_net::sessions::{Heard, SessionId};
use nvf_play::player::Player;
use nvf_play::sfx::{PlaySound, Sfx};
use nvf_play::{Location, PlayState, RefVisual};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

mod campfires;
mod characters;
pub mod accounts;
mod creation;
mod keys;
mod stash;
pub mod chat;
mod gm;
pub(crate) mod party;
pub mod life;
pub mod zones;
mod standing;
pub mod voice;
pub mod plugins;
mod plugin_sync;
pub mod packages;
pub mod resources;
mod content_http;
mod zip;
mod wagers;
mod terminals;
mod tumbleweeds;
mod replication;
mod leave;
pub mod predict;
mod server;
pub use server::roles;
pub use server::gate;
mod client;
mod wire;
mod state;
pub(crate) use state::Sessions;
use state::{ClientPresentation, ClientReplication, PersistenceQueue, ServerCharacters, ServerChecks, ServerReplication};
pub use wire::{decode_look, encode_look};
pub use server::admin::note_load_order;
use wire::*;
// The server's own modules (`online/server/`) and the player's (`online/client/`), named
// here as before.
pub use server::{admin, building, captures, events, factions, housing, loot, offline_body, quests, respawn, rules, scripting, snapshot, update, vendors};
pub(crate) use server::bank;
pub(crate) use server::lang;
use server::{areas, authority, checks, far_combat, hits, holdings, needs, ownership, passages, sessions};
pub(crate) use areas::private_mb;
pub use client::plugins::{own_languages, take_own_text};
use client::revive;
use client::world::*;
use server::world::*;

/// The port `--join` uses when the address names none (and a code without a port means).
pub const DEFAULT_PORT: u16 = nvf_net::net::DEFAULT_PORT;

/// What this run is in the online game: the server (`--server`, docs/design/online-server.md
/// §3) or a player's game (every other run, which may join a server from the main menu).
/// Set once, before the app is built ([`set_server`]), and never changed: the systems of
/// one role are added by its own plugin part ([`server::add`], [`client::add`]), so none
/// asks it. Also a resource, for a system shared by both that does one thing on each.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Server,
    Player,
}

/// The run's [`Role`] (none set: a player's game).
static ROLE: std::sync::OnceLock<Role> = std::sync::OnceLock::new();

/// This run's [`Role`].
pub fn role() -> Role {
    ROLE.get().copied().unwrap_or(Role::Player)
}

/// Make this run an online server ([`Role::Server`]); before the app is built.
pub fn set_server() {
    if ROLE.set(Role::Server).is_err() {
        warn!("online: the role was set already: {:?}", role());
    }
    // No player of its own (phase G, online-server.md §20): `nvf_play::no_own_player`.
    nvf_play::NO_OWN_PLAYER.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The frame's online work, in this order (after the physics): the phases of stage 5
/// (docs/design/online-server.md §26.47). Each role's systems go in these sets
/// ([`server::add`], [`client::add`], [`add_shared`]); [`configure_phases`] chains them.
///
/// - `Receive`: what came in and what this game sends: the link's events taken
///   (`take_events`: sessions opened and closed, the gate), and on the server its players'
///   messages sorted into each system's queue (`replication::receive`).
/// - `Persisted`: the database thread's answers taken: the operations' writes that came
///   back and the answers waiting for them (`server::ops::ops_server`).
/// - `Commands`: the server's players' commands, each system its own queue: log-ins,
///   characters made, chat, the game master's asks, trades, stakes, containers, drops and
///   pickups, deaths and respawns, the operator's commands.
/// - `Simulate`: the server's world round its players: the NPCs each is sent, the areas run,
///   fights far from the server's own place, the world's respawns and events.
/// - `Commit`: what the frame changed kept: the containers the server made, the world's
///   snapshots.
/// - `Replicate`: the replication stream written (a player's game: the server's applied).
/// - `Follow`: a player's game following the server's world.
/// - `Progress`: the progress and the screens.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OnlineSet {
    Receive,
    Persisted,
    Commands,
    Simulate,
    Commit,
    Replicate,
    Follow,
    Progress,
}

/// The phases in their order, after the physics ([`OnlineSet`]).
pub(crate) fn configure_phases(app: &mut App) {
    use OnlineSet::*;
    app.configure_sets(Update, (Receive, Persisted, Commands, Simulate, Commit, Replicate, Follow, Progress).chain().after(nvf_play::PlaySet::Physics));
}

/// The systems both roles run, in their phases.
pub(crate) fn add_shared(app: &mut App) {
    app.add_systems(Update, (replication::frame_clock, lobby, send, take_events, share_doors, campfires::share_campfires, tables, social_mates).chain().in_set(OnlineSet::Receive))
        .add_systems(Update, replication::replicate.in_set(OnlineSet::Replicate))
        .add_systems(Update, (downed, revive::bodies, progress, knockdown_falls, replication::hud).chain().in_set(OnlineSet::Progress))
        .add_systems(Update, peer_emotes.after(social_mates))
        // No tumbleweeds online (`tumbleweeds`, §26.240): on the server and in each player's
        // game, after the server's changes of this frame.
        .add_systems(Update, tumbleweeds::no_tumbleweeds.after(replication::replicate))
        .add_systems(Last, characters::send_on_leaving.before(leave::host_ends))
        .add_message::<PuppetShot>()
        .add_systems(Update, (stand_ins, draw, peer_lights, pipboy_share, swimmers).chain().after(nvf_play::PlaySet::Sync).before(crate::locomotion::walk_test));
}

/// Whether this game's host is an online server that predicts its players' movement
/// (`net::more_flag::PREDICT`, `predict`).
fn host_predicts(online_state: &OnlineState) -> bool {
    online_state.server_more.is_some_and(|m| m & nvf_net::net::more_flag::PREDICT != 0)
}

/// The physics space an online server holds place `place` in (`here` its own place):
/// 0 for its own, an extra area's for a player's elsewhere, `None` where it has none.
pub(crate) fn space_for(phys: &nvf_play::phys::PhysState, here: Place, place: Place) -> Option<u8> {
    if place == here {
        return Some(0);
    }
    match place {
        Place::Interior(c) => phys.extra_interiors.get(&c).copied(),
        Place::Exterior(w) => phys.extra_worlds.get(&w).map(|e| e.0),
    }
}

/// The server's run of its players' steps (`predict`, §18.2), when it predicts.
fn predict_server(time: Res<Time>, mut online_state: ResMut<OnlineState>, sessions: Res<crate::online::Sessions>, mut phys: Option<ResMut<nvf_play::phys::PhysState>>, loc: Option<Res<Location>>) {
    let (Some(phys), true) = (phys.as_deref_mut(), predict::predicting()) else { return };
    let Some(here) = loc.as_deref().map(place_of) else { return };
    predict::server(&mut online_state, &sessions, phys, time.elapsed_secs(), |phys, place| space_for(phys, here, place));
}

/// A server's stand-ins' bodies in the physics space of the place each one is in, as every
/// other actor's are (`PhysState::add_npc_in`): a shot flies in one space and meets nobody
/// of another, so while they were left in the played one no bullet of an NPC or a trap
/// ever hit a player inside a building (online-server.md §26.308). One whose steps this
/// server runs has it from there (`predict`).
fn stand_in_spaces(online_state: Res<OnlineState>, sessions: Res<crate::online::Sessions>, phys: Option<ResMut<nvf_play::phys::PhysState>>, sim: Option<Res<nvf_play::sim::SimState>>, script: Option<Res<nvf_play::script::ScriptState>>) {
    let (Some(mut phys), Some(sim), Some(rt)) = (phys, sim, script.as_deref().and_then(|s| s.rt.as_ref())) else { return };
    let run_here: Vec<FormId> = online_state.peers.slots().filter(|(id, _)| sessions.session(*id).is_some_and(|s| phys.remote.contains_key(&s.key()))).filter_map(|(_, p)| p.actor).collect();
    for &r in rt.game.online_actors.keys().filter(|r| !run_here.contains(r)) {
        let space = phys.space_of_reference(&sim.world, r);
        if phys.world.actor_space(r.0) != space {
            debug!("online: the body of {r} is in space {space} now");
            phys.world.set_actor_space(r.0, space);
        }
    }
}

/// A player's steps sent and the server's answers taken (`predict`, §18.2). A predicting
/// player's physics runs at the server's rate (`predict::RATE`).
fn predict_client(mut commands: Commands, time: Res<Time>, mut online_state: ResMut<OnlineState>, mut phys: Option<ResMut<nvf_play::phys::PhysState>>, loc: Option<Res<Location>>, forced: Option<Res<nvf_play::phys_rate::ForcedRate>>) {
    let Some(phys) = phys.as_deref_mut() else { return };
    let now = time.elapsed_secs();
    let predicts = host_predicts(&online_state);
    predict::client(&mut online_state, phys, now, predicts, loc.as_deref().map(place_of));
    if online_state.predict.on && forced.is_none() {
        commands.insert_resource(nvf_play::phys_rate::ForcedRate(nvf_play::phys_rate::RateChoice::Fixed(predict::RATE)));
        info!("predict: this game's physics runs at {} steps a second, the server's", predict::RATE);
    }
}

/// Whether this run is an online server ([`Role::Server`]): no player of its own, no
/// window (online-server.md §20, [`server_setup`]). For the code outside the systems
/// (streaming, residents, the window); a system of one role is added by that role only.
pub fn server() -> bool {
    role() == Role::Server
}
/// How far behind the newest state the others are drawn, so there are two to blend.
const DELAY: f32 = 0.1;
/// Between two states of a player, a move longer than this (units) and faster than
/// [`PLAYER_JUMP_SPEED`] (units/s) is a jump (a respawn, a pull-back, a script's move),
/// put there at once and not blended [design: the server's own top speed for a player,
/// `authority::MAX_SPEED`, with room; a step of [`PLAYER_JUMP`] never looks like a jump].
const PLAYER_JUMP: f32 = 256.0;
const PLAYER_JUMP_SPEED: f32 = 2.0 * authority::MAX_SPEED;

/// Whether `a` to `b`, `dt` seconds apart, is a jump ([`PLAYER_JUMP`]).
fn player_jumped(a: &PlayerState, b: &PlayerState, dt: f32) -> bool {
    let gap = (0..3).map(|k| (b.feet[k] - a.feet[k]).powi(2)).sum::<f32>().sqrt();
    gap > PLAYER_JUMP && gap / dt.max(1e-4) > PLAYER_JUMP_SPEED
}
/// A guest draws another player only while it hears it ([`share_interest`] on the
/// server): one whose newest state is older than this (seconds) and not lost has gone
/// out of hearing, and its body goes [design].
const OUT_OF_HEARING: f32 = 2.0;
/// An online server's players hear those within this distance (game units, the same
/// place) [design: as far as a player's shot flies, §26.309: at 9,000, as it was, a player
/// farther off had no body here and could not be hit].
pub(crate) const HEARING: f32 = nvf_play::combat::ONLINE_SHOT_RANGE;
/// How often an online server works out who hears whom (seconds).
const HEARING_EVERY: f32 = 0.5;
/// The puppets' references: plugin index FE, which no FNV load order uses.
const PUPPET_REF: u32 = 0xFE00_C000;

/// Another player than this one and the host's, where only that is known (an NPC's line
/// to it, [`lines_in`]): the last puppet number, which no player's puppet gets ([`Peers::at`]).
const ANOTHER_PLAYER: u32 = PUPPET_REF + 0xFF;
/// The record a player with a look is drawn from: the player's own, as this game draws
/// its own body (`player_body.rs`).
const PLAYER_BASE: u32 = FormId::PLAYER_BASE.0;
/// A guest takes the host's NPCs as being where it is only this long after the host
/// came there (seconds): before, they may be the place it left.
const HOST_SETTLE: f32 = 1.0;
/// Where a shot is heard from, above the shooter's feet (about the gun's height).
const GUN_HEIGHT: f32 = 100.0;
/// A guest takes the host's clock when they differ by more than this (game hours: three
/// game minutes, six real seconds at TimeScale 30).
const CLOCK_SLACK: f32 = 0.05;
/// Env var (a test aid): `1` starts a session with Friendly Fire on.
pub const FRIENDLY_FIRE_ENV: &str = "NVF_ONLINE_FRIENDLY_FIRE";
/// An online server's `--unlock` (main): `keys`, `doors`, `all` or `none`.
pub const UNLOCK_ENV: &str = "NVF_ONLINE_UNLOCK";

/// [`UNLOCK_ENV`] read: which locks open for anyone (none unless set).
fn unlocked_of_env() -> u8 {
    use nvf_net::repl::{UNLOCK_CONTAINERS, UNLOCK_DOORS, UNLOCK_KEY_DOORS};
    match std::env::var(UNLOCK_ENV).as_deref() {
        Ok("keys") => UNLOCK_KEY_DOORS,
        Ok("doors") => UNLOCK_KEY_DOORS | UNLOCK_DOORS,
        Ok("all") => UNLOCK_KEY_DOORS | UNLOCK_DOORS | UNLOCK_CONTAINERS,
        _ => 0,
    }
}

/// The rules `unlocked` ([`OnlineState::unlocked`]) put on a world, both roles.
fn set_unlocked(world: &mut fnv_sim::World<'_>, unlocked: u8) {
    use nvf_net::repl::{UNLOCK_CONTAINERS, UNLOCK_DOORS, UNLOCK_KEY_DOORS};
    world.set_unlocked(unlocked & UNLOCK_DOORS != 0, unlocked & UNLOCK_CONTAINERS != 0);
    world.set_key_doors_open(unlocked & UNLOCK_KEY_DOORS != 0);
}

/// The words for [`OnlineState::unlocked`] in the log.
fn unlocked_name(u: u8) -> String {
    use nvf_net::repl::{UNLOCK_CONTAINERS, UNLOCK_DOORS, UNLOCK_KEY_DOORS};
    let kinds = [(UNLOCK_KEY_DOORS, "doors only a key opens"), (UNLOCK_DOORS, "doors to be picked"), (UNLOCK_CONTAINERS, "containers")];
    let on: Vec<&str> = kinds.into_iter().filter(|(bit, _)| u & bit != 0).map(|(_, name)| name).collect();
    if on.is_empty() { "none".into() } else { on.join(", ") }
}
/// A puppet holds its aim this long after an attack, aimed or not (seconds).
const AIM_AFTER_ATTACK: f32 = 1.5;
/// Where a guest keeps its token while it runs.
pub const TOKEN_ENV: &str = "NVF_ONLINE_TOKEN";
/// ... and in this file in its home, across games started by hand.
const TOKEN_FILE: &str = "online-token.txt";
/// A guest looking for its server gives up after this long without an answer (seconds).
const FIND_FOR: f32 = 20.0;

/// What the command line asked for.
#[derive(Clone)]
pub struct Config {
    pub host: Option<u16>,
    pub join: Option<String>,
    pub name: String,
    /// The NPC (base FormID) the other players are drawn as.
    pub base: u32,
    /// An online server's cap of players (`--max-players`, P4).
    pub max_players: usize,
    /// An online server's most players from one address (`--players-per-address`) and how
    /// long a player may stay logged in to no account (`--login-seconds`, 0: no limit;
    /// online-server.md §26.2).
    pub per_address: usize,
    pub login_seconds: u32,
    /// An online server's queues' limits per player (`--state-queue-kb`, `--ops-queue-kb`,
    /// `--bulk-queue-kb`; online-server.md §26.52).
    pub queues: nvf_net::rel::Limits,
}

pub struct OnlinePlugin(pub Config);

/// On an online puppet's root: the systems that would drive an NPC from the simulation
/// (drawing its weapon in alarm, sneaking) leave it to the network.
#[derive(Component)]
pub struct Puppet;

/// On a guest's NPC that the host draws: as [`Puppet`], the systems that would drive it
/// from this game's simulation leave it to the network.
#[derive(Component)]
pub struct Remote;

/// Another player fired a shot (its puppet's attack with a gun), for the world's actors
/// to hear as they hear the player's (`detection`).
#[derive(Message, Clone, Copy, Debug)]
pub struct PuppetShot {
    pub shooter: FormId,
    pub weapon: FormId,
}

/// How far behind the host's newest NPC states a guest draws them: two rounds.
const NPC_DELAY: f32 = 2.0 / net::NPC_HZ as f32;
/// A guest stops following an NPC the host has not drawn for this long (seconds); it
/// stays where it was last drawn.
const NPC_FORGET: f32 = 3.0;
/// Between two of the host's states of an NPC, a move longer than this (units) and
/// faster than it runs (at most [`NPC_JUMP_SPEED`], units/s) is a script's move, put there at once, not
/// walked [design: no actor of the game runs near 2000 units/s; a sprinting player is
/// a few hundred].
const NPC_JUMP: f32 = 64.0;
const NPC_JUMP_SPEED: f32 = 2000.0;
/// How much faster than its run speed an NPC may move between the host's states before
/// it counts as a jump [design: a run's speed-ups and the states' jitter; the fastest
/// runner seen, a cazador, runs 955 units/s, observed: creature pace logs].
const NPC_RUN_ROOM: f32 = 1.5;
/// States further apart in time than this (seconds) with a move of more than
/// [`NPC_JUMP`] between them: the host did not send it meanwhile (faded out, disabled for
/// the move), so it is put there too. Two rounds of the slowest rate the host sends an
/// actor's pose at (3 Hz, far from the guest: `repl::pose_hz`): at three rounds of
/// [`net::NPC_HZ`] (0.35 s) every pose of a far actor running came after a "gap", and a
/// guest held the Dead Horses still and put them 131-166 units on about every 0.36 s
/// (laptop deadhorse-look 74bac664, item 187 (a)) [observed].
const NPC_GAP: f32 = 2.0 / SLOWEST_POSE_HZ;
/// How long (seconds) a guest carries a moving NPC on past its newest state, waiting for
/// the next: one round of the slowest pose rate [design].
const NPC_CARRY_ON: f32 = 1.0 / SLOWEST_POSE_HZ;
/// The slowest rate (Hz) the host sends an actor's pose to a guest at (`repl::pose_hz`).
const SLOWEST_POSE_HZ: f32 = 3.0;
/// How many of its own rounds behind its newest state a guest draws an NPC whose states
/// come further apart than [`NPC_DELAY`] allows for, up to [`NPC_DELAY_MAX`] seconds: drawn
/// between two states, not held at the newest until the next comes [design].
const NPC_DELAY_ROUNDS: f32 = 1.5;
const NPC_DELAY_MAX: f32 = 0.6;
/// The time (seconds) a guest takes to go over to another delay when an NPC's states come
/// faster or slower (it comes nearer or into view): the drawn copy runs a little slower
/// or faster meanwhile instead of jumping back or on [design].
const NPC_DELAY_EASE: f32 = 1.0;
/// The least time between two of an NPC's states on a guest, in rounds of
/// [`net::NPC_HZ`] [design: under one round, so stamps on time do not drift later than
/// they came; [`NPC_DELAY`] is two rounds, so a spaced state is still blended to].
const NPC_SPACING: f32 = 0.75;
/// The host goes on sending an NPC it stopped drawing this long (seconds), from where its
/// AI has it, longer than a guest's [`NPC_FORGET`] would keep it ([`share_npcs`]).
const NPC_LINGER: f32 = 5.0;
/// For this long after a guest first hears an NPC (seconds), a state with no furniture
/// does not take it off the furniture it is on here (item 204d: a host after a load
/// sends an actor it draws as off for the frame before it seats it) [design].
const NPC_FIRST_HOLD: f32 = 2.0;

/// The furniture a guest has one of the host's NPCs on: the host's (`heard`: furniture
/// and on it), or, when the host says none within [`NPC_FIRST_HOLD`] of its first state
/// (`young`), the one it is on here (`here`) [design, item 204d].
fn furniture_here(heard: Option<(u32, bool)>, young: bool, here: Option<u32>) -> Option<(u32, bool)> {
    heard.or_else(|| here.filter(|_| young).map(|f| (f, true)))
}

/// The furniture the host sends for an NPC it draws: the one it is on (`on`: furniture,
/// seated, getting off), none while it gets off, else the one it is being put on at
/// once (`putting_on`, [`Residents::being_put_on`]) as on it [item 204d].
fn sent_furniture(on: Option<(u32, bool, bool)>, putting_on: Option<u32>) -> (u32, bool) {
    match on {
        Some((_, _, true)) => (0, false),
        Some((f, seated, false)) => (f, seated),
        None => putting_on.map_or((0, false), |f| (f, true)),
    }
}
/// How often every body of the other players is checked for strays (seconds, [`draw`]).
const SWEEP_EVERY: f32 = 1.0;
/// A guest's own actor this near the host (game units, across the floor), which the
/// host's NPCs have not included for [`HIDE_AFTER`] seconds (and the host has been in
/// the place that long), is not in the host's world there ([`not_in_hosts_world`]).
/// Well inside the cells the host draws around it.
const HIDE_REACH: f32 = 3000.0;
const HIDE_AFTER: f32 = 3.0;
/// The exterior cells each way from a player's cell that the server simulates and sends
/// the NPCs of (`server::areas`, `replication::npc_near`): 5 x 5, the cells a player's
/// game draws round it (`--radius` 2, the game's uGridsToLoad=5). A player's own actor
/// in that square the server has not sent is not in the server's world there and is
/// hidden ([`not_in_hosts_world`], online-server.md §26.144).
pub(crate) const AREA_CELLS: i32 = 2;
/// A guest's own references created at run time are numbered from here, above the
/// host's, which it makes under the host's numbers ([`follow_looks`]).
const GUEST_CREATED: u32 = 0xFF80_0000;

impl Plugin for OnlinePlugin {
    fn build(&self, app: &mut App) {
        let c = &self.0;
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let mut online_state = OnlineState::new(c.base, c.name.clone());
        // A dead player's bag is walked through, on the server and in its players' games
        // alike (`life`, §26.101).
        nvf_play::phys::set_walked_through(&[life::BODY.0]);
        // The main menu's run after the server was left neither hosts nor joins, whatever
        // the command line it was started with says (`leave`).
        let ended = env(leave::NO_LOBBY_ENV).is_some();
        std::env::remove_var(leave::NO_LOBBY_ENV);
        // Who each player is and its log-in (`state::Sessions`), a resource of its own.
        let mut sessions = Sessions::default();
        if ended {
            info!("online: the server was left in the run before: not joining again");
        } else if let Some(port) = c.host.filter(|_| server()) {
            online_state.start_hosting(port);
            admin::hosting(port, c.max_players.clamp(1, nvf_net::net::MAX_GUESTS));
            if let Some(link) = &online_state.link {
                link.set_max_guests(c.max_players);
                info!("online: this server takes up to {} players", c.max_players.clamp(1, nvf_net::net::MAX_GUESTS));
                // The guard (online-server.md §26.2): nobody hears a player, nor it anyone,
                // before it logs in; one address's players; the handshakes' limits, the
                // server's own PC's too with the test aid.
                link.set_log_in_gate(true);
                link.set_per_address(c.per_address);
                link.set_limits(c.queues);
                let q = c.queues;
                info!("online: each player's queues: state {} KB, operations {} KB, bulk {} KB", q.state.bytes / 1024, q.ops.bytes / 1024, q.bulk.bytes / 1024);
                let loopback = nvf_play::online_aid("NVF_SERVER_TEST_GUARD_LOOPBACK").is_some();
                link.set_guard(nvf_net::secure::Guard { loopback, ..Default::default() });
                sessions.accounts.set_login_within(c.login_seconds);
                info!(
                    "online: the guard: {} players an address{}, {}",
                    c.per_address.clamp(1, nvf_net::net::MAX_GUESTS),
                    if loopback { ", this PC's too (NVF_SERVER_TEST_GUARD_LOOPBACK, a test aid)" } else { "" },
                    if c.login_seconds == 0 { "no limit on the time to log in".to_string() } else { format!("{} s to log in", c.login_seconds) }
                );
            }
        } else if let Some(join) = c.join.clone() {
            online_state.start_joining(&join);
        }
        app.add_plugins((nvf_play::lobby::LobbyPlugin, nvf_play::online::progress::OnlineProgressPlugin, nvf_play::account_screen::AccountScreenPlugin, nvf_play::special_window::SpecialWindowPlugin, nvf_play::joining::JoiningPlugin, nvf_play::chat::ChatPlugin, nvf_play::gm_window::GmWindowPlugin, nvf_play::script_window::ScriptWindowPlugin))
            .insert_resource(online_state)
            .insert_resource(sessions)
            .init_resource::<PersistenceQueue>()
            .init_resource::<ServerCharacters>()
            .init_resource::<ServerReplication>()
            .init_resource::<ServerChecks>()
            .init_resource::<ClientReplication>()
            .init_resource::<ClientPresentation>()
            .init_resource::<chat::Chats>()
            .init_resource::<gm::Gms>()
            .init_resource::<party::Parties>()
            .init_resource::<zones::Zones>()
            .init_resource::<campfires::Shared>()
            .insert_resource(role());
        // The frame's online work in its phases ([`OnlineSet`]) and the systems both roles run.
        configure_phases(app);
        add_shared(app);
        // What only the server runs, or only a player's game (the role is set before the
        // app is built and never changes).
        match role() {
            Role::Server => server::add(app),
            Role::Player => client::add(app),
        }
    }
}

/// The load-order indices of the official masters (`fnv_game::Game::story_plugins`).
static STORY_PLUGINS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

/// An online server's `--timescale` (online-server.md §11).
static SERVER_TIMESCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();

/// An online server's Hardcore mode and XP multiplier (`--hardcore`, `--xp-multiplier`,
/// online-server.md §26.25, `standing`).
static SERVER_RULES: std::sync::OnceLock<(bool, f64)> = std::sync::OnceLock::new();

/// Note the server's Hardcore mode and XP multiplier (main, at start).
pub fn set_server_rules(hardcore: bool, xp_multiplier: f64) {
    let _ = SERVER_RULES.set((hardcore, xp_multiplier));
}

/// An online server's rules of the settings page (`server.toml` `[settings]`, §26.163):
/// (row key, value), checked by `nvf_play::online::settings::rows_from`.
static SERVER_SETTINGS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();

/// Note the server's rules of the settings page (`server_config`, at start).
pub fn set_server_settings(rows: Vec<(String, String)>) {
    let _ = SERVER_SETTINGS.set(rows);
}

/// The server's rules of the settings page its `server.toml` names (none when not set).
fn server_settings() -> &'static [(String, String)] {
    SERVER_SETTINGS.get().map_or(&[], |v| &v[..])
}

/// Take the server's rules of the settings page into its own game (main, at start): the
/// server plays by them as its players' games do (`nvf_play::online::settings`).
pub fn take_server_settings() {
    nvf_play::online::settings::set_word(Some(nvf_play::online::settings::Word { rows: server_settings().to_vec(), admin: true }));
}

/// The server's Hardcore mode (off when not set).
fn server_hardcore() -> bool {
    SERVER_RULES.get().is_some_and(|r| r.0)
}

/// An online server's `--quick-use-ap` and `--heal-cooldown-seconds` (online-server.md
/// §26.141, `standing`, `characters`).
static QUICK_USE: std::sync::OnceLock<nvf_play::online::quick_use::Rules> = std::sync::OnceLock::new();

/// The Action Points an aid item from a quick slot costs by default (§26.141) [design:
/// ours].
pub const QUICK_USE_AP_DEFAULT: f32 = 15.0;
/// The seconds healing items wait between uses by default (§26.141) [design: ours].
pub const HEAL_COOLDOWN_DEFAULT: f32 = 10.0;

/// Note what a quick slot's aid item costs and how long healing items wait (main, at start).
pub fn set_quick_use_rules(ap: f32, heal_cooldown: f32) {
    let _ = QUICK_USE.set(nvf_play::online::quick_use::Rules { ap, heal_cooldown });
}

/// The server's quick slot and healing rules (the defaults when not set).
fn quick_use_rules() -> nvf_play::online::quick_use::Rules {
    QUICK_USE.get().copied().unwrap_or(nvf_play::online::quick_use::Rules { ap: QUICK_USE_AP_DEFAULT, heal_cooldown: HEAL_COOLDOWN_DEFAULT })
}

/// An online server's `--nametag-range` (online-server.md §26.38, `standing`).
static SERVER_TAG_RANGE: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

/// Note how far the players' name tags are seen on the server (main, at start).
pub fn set_server_tag_range(units: u16) {
    let _ = SERVER_TAG_RANGE.set(units);
}

/// The server's name-tag range (game units; [`NAMETAG_RANGE_DEFAULT`] when not set).
fn server_tag_range() -> u16 {
    SERVER_TAG_RANGE.get().copied().unwrap_or(NAMETAG_RANGE_DEFAULT)
}

/// How far the other players' name tags are seen on a server by default (game units,
/// about 19 m): a third of the 4000 a player's own setting gives by default [design: the
/// owner, 2026-12-06, "much smaller"; §26.38].
pub const NAMETAG_RANGE_DEFAULT: u16 = 1350;

/// The server's XP multiplier (1 when not set).
fn xp_multiplier() -> f64 {
    SERVER_RULES.get().map_or(1.0, |r| r.1)
}

/// An online server's NPC multipliers (`--npc-health`, `--npc-damage`, online-server.md
/// §26.36), as f64 bits: set at start and by the `npc` command, taken into the server's
/// game each frame ([`sync_npc_strength`]).
static NPC_HEALTH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x3FF0_0000_0000_0000);
static NPC_DAMAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x3FF0_0000_0000_0000);

/// The range the NPC multipliers are kept in [design: a tenth to ten times].
pub const NPC_STRENGTH_RANGE: std::ops::RangeInclusive<f64> = 0.1..=10.0;

/// A multiplier kept in [`NPC_STRENGTH_RANGE`] (1 for a number that is none).
pub fn npc_strength_clamp(m: f64) -> f64 {
    if m.is_finite() {
        m.clamp(*NPC_STRENGTH_RANGE.start(), *NPC_STRENGTH_RANGE.end())
    } else {
        1.0
    }
}

/// Set the server's `npc-health` and `npc-damage` (each clamped); `None` keeps one.
pub fn set_npc_strength(health: Option<f64>, damage: Option<f64>) {
    use std::sync::atomic::Ordering;
    if let Some(h) = health {
        NPC_HEALTH.store(npc_strength_clamp(h).to_bits(), Ordering::Relaxed);
    }
    if let Some(d) = damage {
        NPC_DAMAGE.store(npc_strength_clamp(d).to_bits(), Ordering::Relaxed);
    }
}

/// The server's `npc-health` and `npc-damage`.
pub fn npc_strength() -> (f64, f64) {
    use std::sync::atomic::Ordering;
    (f64::from_bits(NPC_HEALTH.load(Ordering::Relaxed)), f64::from_bits(NPC_DAMAGE.load(Ordering::Relaxed)))
}

/// The server's game takes the NPC multipliers set ([`npc_strength`]): `npc-health` by
/// [`fnv_game::Game::set_npc_health_mult`], each NPC keeping its share of health, and
/// `npc-damage` as it is. A change is logged.
fn sync_npc_strength(g: &mut fnv_game::Game) {
    let (health, damage) = npc_strength();
    if g.npc_health_mult != health {
        let was = g.npc_health_mult;
        let scaled = g.set_npc_health_mult(health);
        info!("npc strength: NPCs' health x{was} -> x{health} (each keeps its share of health; {scaled} hurt NPC(s) scaled)");
    }
    if g.npc_damage_mult != damage {
        info!("npc strength: NPCs' damage to players x{} -> x{damage}", g.npc_damage_mult);
        g.npc_damage_mult = damage;
    }
}

/// An online server's `npc-schedule` (online-server.md §26.238): the hour its NPCs' packages
/// are chosen by whatever the clock says, or [`NPC_ROUTINE`]. Set at start and by the
/// `npc schedule` command, taken into the server's game each frame ([`sync_npc_schedule`]).
static NPC_SCHEDULE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(NPC_ROUTINE);

/// [`NPC_SCHEDULE`]: NPCs keep their daily routine, as the original.
const NPC_ROUTINE: u8 = u8::MAX;

/// The hour `npc-schedule = off` holds NPCs at: the working morning, after breakfast and
/// before lunch [design].
const NPC_SCHEDULE_OFF_HOUR: u8 = 10;

/// `npc-schedule`'s value: `on` (`None`), `off` ([`NPC_SCHEDULE_OFF_HOUR`]) or an hour 0-23.
pub fn parse_npc_schedule(value: &str) -> Result<Option<u8>, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "on" | "true" => Ok(None),
        "off" | "false" => Ok(Some(NPC_SCHEDULE_OFF_HOUR)),
        v => v.parse::<u8>().ok().filter(|h| *h < 24).map(Some).ok_or_else(|| format!("{value:?}: on, off or an hour from 0 to 23")),
    }
}

/// Set the server's `npc-schedule`.
pub fn set_npc_schedule(hour: Option<u8>) {
    NPC_SCHEDULE.store(hour.unwrap_or(NPC_ROUTINE), std::sync::atomic::Ordering::Relaxed);
}

/// The server's `npc-schedule`: the hour NPCs are held at, `None` with their routine.
pub fn npc_schedule() -> Option<u8> {
    Some(NPC_SCHEDULE.load(std::sync::atomic::Ordering::Relaxed)).filter(|h| *h != NPC_ROUTINE)
}

/// [`npc_schedule`] in words, for the log and the console.
pub fn npc_schedule_text() -> String {
    npc_schedule().map_or_else(|| "on (NPCs follow the clock)".into(), |h| format!("off (NPCs do what they do at {h}:00 all day, nobody goes to bed or to eat)"))
}

/// The server's game takes the `npc-schedule` set; its NPCs choose by it at their next
/// periodic choice. A change is logged.
fn sync_npc_schedule(g: &mut fnv_game::Game) {
    let hour = npc_schedule().map(f32::from);
    if g.npc_hour != hour {
        g.npc_hour = hour;
        info!("npc schedule: {}", npc_schedule_text());
    }
}

/// Note the server's TimeScale (main, at start).
pub fn set_server_timescale(scale: f32) {
    let _ = SERVER_TIMESCALE.set(scale);
}

/// How often a server with no player of its own says how many times scripts named
/// `player` with no subject (seconds).
const NOBODY_EVERY: f32 = 60.0;

/// Note which of `plugins` (the load order) are the official `masters`: their quests are
/// the server's content, which a player's game does not run (online-server.md §4).
pub fn set_story_plugins(plugins: &[String], masters: &[&str]) {
    let story = plugins.iter().enumerate().filter(|(_, p)| masters.iter().any(|m| m.eq_ignore_ascii_case(p))).map(|(i, _)| i as u8).collect();
    let _ = STORY_PLUGINS.set(story);
}

/// The host's session on `port`. A load restarts the game: the run before may hold the
/// port for a moment.
fn host_session(port: u16) -> Option<Link> {
    for attempt in 0..40 {
        match Session::host(port) {
            // The link is encrypted with this host's kept key (`keys`).
            Ok(mut s) => {
                s.set_identity(keys::identity());
                info!("online: hosting on UDP port {port}; this host's key is {}", nvf_net::secure::fingerprint(&s.public_key()));
                return Some(Link::new(s));
            }
            Err(e) if attempt == 39 => error!("online: cannot host on UDP port {port}: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    None
}

/// A guest's session with the server an address names: an IP, `localhost`, a PC's name
/// or a domain, with or without its port.
fn guest_session(at: &str, name: &str) -> Result<Link, String> {
    let candidates: Vec<SocketAddr> = resolve(at.trim()).into_iter().collect();
    if candidates.is_empty() {
        return Err(format!("Cannot find {:?}: it is not an address this PC can reach.", at.trim()));
    }
    // The token is kept in the home too, so the host knows a game started again by hand
    // (after a crash) and ends its frozen self at once, instead of a second beside it.
    let file = fnv_install::EngineHome::default_root().map(|h| h.join(TOKEN_FILE));
    let parse = |t: &str| u64::from_str_radix(t.trim(), 16).ok();
    let token = std::env::var(TOKEN_ENV)
        .ok()
        .and_then(|t| parse(&t))
        .or_else(|| file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| parse(&t)))
        .unwrap_or_else(net::new_token);
    std::env::set_var(TOKEN_ENV, format!("{token:016x}"));
    if let Some(f) = file {
        if let Err(e) = std::fs::create_dir_all(f.parent().unwrap_or(&f)).and_then(|()| std::fs::write(&f, format!("{token:016x}\n"))) {
            warn!("online: cannot keep the session token in {}: {e}", f.display());
        }
    }
    match Session::join(&candidates, name, token) {
        Ok(mut s) => {
            // A host joined before must have the key it had (`keys`).
            for c in &candidates {
                if let Some(k) = keys::known(*c) {
                    s.pin_host(*c, k);
                }
            }
            info!("online: joining {candidates:?} as {name}");
            Ok(Link::new(s))
        }
        Err(e) => Err(format!("Cannot open a connection: {e}")),
    }
}

fn resolve(at: &str) -> Option<SocketAddr> {
    let with_port = if at.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) { at.to_string() } else { format!("{at}:{DEFAULT_PORT}") };
    with_port.to_socket_addrs().ok()?.find(|a| a.is_ipv4()).or_else(|| with_port.to_socket_addrs().ok()?.next())
}

/// Another player as last heard, for the agent bridge ([`OnlineState::agent_view`]).
pub(crate) struct SeenPlayer {
    pub name: String,
    pub place: Place,
    pub feet: [f32; 3],
    /// Its view (radians; 0 north, clockwise) and its flags (`nvf_net::net::flag`).
    pub yaw: f32,
    pub pitch: f32,
    pub flags: u8,
    /// Its actor in this game's world (a server's stand-in, else its puppet's reference).
    pub actor: Option<FormId>,
}

#[derive(Resource)]
pub(crate) struct OnlineState {
    /// None while no lobby is open or joined.
    link: Option<Link>,
    base: u32,
    name: String,
    peers: Peers,
    /// A player's game: its server's flags (`net::more_flag`: SERVER, PREDICT, NO_TRAVEL),
    /// from the server's own state ([`nvf_net::net::NOBODY`]'s), once heard; and the
    /// server's name. The server is no peer: before §26.60 it was kept as player 0, the
    /// host's player of the peer model, and every list of the others left it out by its
    /// SERVER flag.
    server_more: Option<u8>,
    server_name: String,
    /// This game was a guest and is no longer: it left the lobby, the host ended it, or
    /// the host refused or never answered it. Not for a load's restart: the old run keeps
    /// its link until it ends, the new run joins again.
    left_lobby: bool,
    /// Hosting (an online server): the port.
    port: u16,
    /// Joining: the address looked for, how the search goes, and since when it has looked
    /// (None: not yet timed; set on the first frame).
    join_code: Option<String>,
    joining: Joining,
    finding_since: Option<f32>,
    /// The lobby's Friendly Fire rule (item 122): set by the host, sent to the guests
    /// (`replication`); off, players' hits on each other (and their companions') are
    /// dropped by the host, which passes every such hit on.
    pub(crate) friendly_fire: bool,
    /// Which locks open for anyone (`nvf_net::repl::UNLOCK_DOORS`, `UNLOCK_CONTAINERS`,
    /// `UNLOCK_KEY_DOORS`; an online server's `--unlock`, the host's rules on a guest).
    pub(crate) unlocked: u8,
    /// A player's game: the doors the server lets this player through though their locks
    /// are shut (`nvf_net::repl::House::Doors`: a house it may come into, §26.104; a capture
    /// point's chest open to its faction, §26.300).
    pub(crate) house_doors: Vec<u32>,
    /// References whose every body in the world is taken away on the next frame ([`draw`]:
    /// players who left), and when the bodies were last checked for strays.
    strays: Vec<u32>,
    swept_at: f32,
    /// Doors ([`share_doors`]): each door's open flag as last seen here, the doors this
    /// player used lately (and when), the doors others opened or closed (who, the door,
    /// open) not yet applied; a guest's: the host's doors' list as heard and the flags it
    /// changed here, as they were (a host's: when its list was last made, `ServerReplication`).
    doors_seen: HashMap<u32, bool>,
    door_used: HashMap<u32, f32>,
    doors_in: Vec<(SessionId, u32, bool)>,
    /// Shared progression heard, for [`progress`].
    progress_in: Vec<(SessionId, net::Progress)>,
    /// An online server's shared containers ([`stash`]).
    stash: stash::Stashes,
    /// Hosts whose key changed, told once each (`keys`).
    key_refused: std::collections::BTreeSet<std::net::SocketAddr>,
    /// The server's plugins checked and fetched before the log-in ([`plugin_sync`]).
    plugin_sync: plugin_sync::PluginSync,
    /// The server: the players whose reliable stream started again this frame, for
    /// `server::retell`.
    restarted: Vec<nvf_net::sessions::SessionId>,
    /// Movement predicted and reconciled (`predict`, §18.2).
    predict: predict::Predict,
    /// The server's own terminals (`terminals`, §26.59).
    terminals: terminals::Terminals,
    /// Each session's language, as its log-in said (`server::lang`, §26.59).
    langs: std::collections::BTreeMap<nvf_net::sessions::SessionId, String>,
    /// An online server's conversation views in parts (`nvf_net::parts`): the serial of
    /// the last sent, and the parts heard.
    talk_serial: u32,
    talk_in: nvf_net::parts::Reassembly<SessionId>,
    /// Replication (`replication`, docs/design/online-replication.md), and its newest perf
    /// line for the corner readout.
    repl: replication::Repl,
    /// A guest's: the host ended the lobby (told, or gone too long), not yet acted on
    /// ([`leave::guest_leaves`]).
    ended: bool,
    /// A guest's: why it cannot play on its server, for the main menu's box in place of
    /// [`leave::ENDED_TEXT`] (its plugins: `plugin_sync`, `accounts`).
    ended_why: Option<String>,
    /// A guest's way out is done (the link stopped) and the main menu is on its
    /// way: this game still stands in the host's world until then ([`follow_npcs`]).
    parting: bool,
    /// A server's: it quits to start again (`restart`, online-server.md §26.51): its
    /// players are told to wait for it ([`leave::host_ends`]).
    restarting: bool,
}

/// One of the host's NPCs as a guest has heard it.
#[derive(Default)]
struct NpcTrack {
    samples: VecDeque<(f32, NpcState)>,
    /// How far behind its newest state it is drawn (seconds; 0 until first drawn):
    /// [`eased_delay`].
    delay: f32,
    /// When its first state was heard (seconds of `Time`): a new host's first states
    /// do not take it off its furniture here ([`furniture_here`]).
    first_heard: Option<f32>,
    /// A state of it alive was heard: a death heard after it is one this player was there
    /// for. Dead from its first state on, it died while this player was elsewhere
    /// (online-server.md §26.274).
    seen_alive: bool,
    /// The attack counter played up to (None until the first state).
    played: Option<u8>,
    attacked_at: Option<f32>,
}

/// The host's NPCs whose every state heard and pose drawn a guest logs
/// (`NVF_ONLINE_NPC_TRACE`: hex references, comma-separated), to see how the states of one
/// come in (item 187 (a): the Dead Horses put about 150 units on every 0.36 s on a guest).
fn traced(r: u32) -> bool {
    static LIST: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| std::env::var("NVF_ONLINE_NPC_TRACE").map(|v| v.split(',').filter_map(|s| u32::from_str_radix(s.trim(), 16).ok()).collect()).unwrap_or_default())
        .contains(&r)
}

/// How far behind its newest state a guest draws an NPC this frame (seconds): from
/// `delay`, eased over [`NPC_DELAY_EASE`] towards [`NPC_DELAY_ROUNDS`] of the time between
/// its states (`spacing`), at least [`NPC_DELAY`] and at most [`NPC_DELAY_MAX`].
fn eased_delay(delay: f32, spacing: f32, dt: f32) -> f32 {
    let target = (spacing * NPC_DELAY_ROUNDS).clamp(NPC_DELAY, NPC_DELAY_MAX);
    if delay <= 0.0 {
        return target;
    }
    delay + (target - delay) * (dt / NPC_DELAY_EASE).clamp(0.0, 1.0)
}

impl NpcTrack {
    /// The time between its states as they came (seconds; [`NPC_DELAY`]'s round when
    /// fewer than two).
    fn spacing(&self) -> f32 {
        match (self.samples.front(), self.samples.back()) {
            (Some((a, _)), Some((b, _))) if self.samples.len() > 1 => (b - a) / (self.samples.len() - 1) as f32,
            _ => 1.0 / net::NPC_HZ as f32,
        }
    }

    /// A state heard at `now`. States heard in one frame (one late, the next on time) are
    /// spaced [`NPC_SPACING`] of a round apart, not given the same time: blended over no
    /// time, the second was put on at once, and the Nipton survivor running about 516
    /// units/s on a guest was "put 48-56 units on in one frame" 13 times (laptop ship run
    /// of s187-nipton) [observed].
    fn heard(&mut self, now: f32, n: NpcState) {
        self.first_heard.get_or_insert(now);
        self.seen_alive |= !n.has(npc_flag::DEAD);
        let at = self.samples.back().map_or(now, |&(last, _)| now.max(last + NPC_SPACING / net::NPC_HZ as f32));
        self.samples.push_back((at, n));
        while self.samples.len() > 8 {
            self.samples.pop_front();
        }
    }

    /// Where to draw it at `t`: feet and heading blended between the states either side.
    /// `top`: the fastest it moves walking or running (units/s); a move faster than that
    /// (and longer than [`NPC_JUMP`]) is a jump.
    /// Past its newest state while it was moving: carried on as it went between its last
    /// two states, for at most [`NPC_CARRY_ON`] seconds, rather than held there until the
    /// next comes. When its states come further apart all at once (from 10 Hz to 3 Hz as
    /// it goes far from the guest), its delay is still short and the newest state is
    /// passed: a guest held 0100B824 and put it 22-65 units on about every 0.35 s for a
    /// second or two (laptop deadhorse-look d7992be2, item 187 (a)) [observed].
    fn carried_on(&self, t: f32, top: f32) -> Option<([f32; 3], f32, bool)> {
        let n = self.samples.len();
        let ((ta, a), (tb, b)) = (*self.samples.get(n.checked_sub(2)?)?, *self.samples.back()?);
        let span = tb - ta;
        let gap = (0..3).map(|k| (b.feet[k] - a.feet[k]).powi(2)).sum::<f32>().sqrt();
        if !b.has(npc_flag::MOVING) || a.space != b.space || span <= 1e-3 || span > NPC_GAP || gap / span > top {
            return None;
        }
        let k = (t - tb).clamp(0.0, NPC_CARRY_ON) / span;
        Some((std::array::from_fn(|i| b.feet[i] + (b.feet[i] - a.feet[i]) * k), b.heading, true))
    }

    fn pose(&self, t: f32, top: f32) -> Option<([f32; 3], f32, bool)> {
        let last = self.samples.back()?.1;
        let (a, b, f) = match self.samples.iter().position(|(at, _)| *at > t) {
            None => return Some(self.carried_on(t, top).unwrap_or((last.feet, last.heading, false))),
            Some(0) => return Some((self.samples[0].1.feet, self.samples[0].1.heading, false)),
            Some(i) => {
                let (ta, a) = self.samples[i - 1];
                let (tb, b) = self.samples[i];
                // Put there, not walked there: a script's move between two states
                // (MoveTo, MoveToMarkerWithFade) or a trip into another space is drawn
                // where it ends once its time comes. Blended, Kimball's fade move at the
                // Hoover Dam slid across on a guest at 1069 units/s (item 187).
                let gap = (0..3).map(|k| (b.feet[k] - a.feet[k]).powi(2)).sum::<f32>().sqrt();
                if a.space != b.space || (gap > NPC_JUMP && (gap / (tb - ta).max(1e-4) > top || tb - ta > NPC_GAP)) {
                    return Some(if t < tb { (a.feet, a.heading, false) } else { (b.feet, b.heading, false) });
                }
                (a, b, ((t - ta) / (tb - ta).max(1e-4)).clamp(0.0, 1.0))
            }
        };
        let feet = std::array::from_fn(|k| a.feet[k] + (b.feet[k] - a.feet[k]) * f);
        let turn = (b.heading - a.heading + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        Some((feet, a.heading + turn * f, b.has(npc_flag::MOVING)))
    }
}

impl OnlineState {
    /// A game's online state before it hosts or joins: `base` its own references' base,
    /// `name` its player's (or the server's) name.
    fn new(base: u32, name: String) -> OnlineState {
        OnlineState {
            link: None,
            base,
            name,
            peers: Peers::default(),
            left_lobby: false,
            port: DEFAULT_PORT,
            join_code: None,
            joining: Joining::Idle,
            finding_since: None,
            friendly_fire: std::env::var(FRIENDLY_FIRE_ENV).is_ok_and(|v| v == "1"),
            unlocked: unlocked_of_env(),
            house_doors: Vec::new(),
            strays: Vec::new(),
            swept_at: 0.0,
            doors_seen: HashMap::new(),
            door_used: HashMap::new(),
            doors_in: Vec::new(),
            progress_in: Vec::new(),
            stash: Default::default(),
            key_refused: Default::default(),
            plugin_sync: Default::default(),
            restarted: Vec::new(),
            predict: Default::default(),
            terminals: Default::default(),
            langs: Default::default(),
            talk_serial: 0,
            talk_in: Default::default(),
            repl: Default::default(),
            ended: false,
            ended_why: None,
            server_more: None,
            server_name: String::new(),
            parting: false,
            restarting: false,
        }
    }

    /// The reference player `id`'s puppet is drawn with on this screen (its actor's on
    /// the host, else [`PUPPET_REF`] + its id), for `match_end.rs`.
    pub(crate) fn puppet_reference(&self, id: PlayerId) -> u32 {
        self.peers.get(&id).map_or(PUPPET_REF, |p| p.reference())
    }

    fn start_hosting(&mut self, port: u16) {
        let Some(link) = host_session(port) else {
            error!("online: cannot open UDP port {port} on this PC: is another game using it?");
            return;
        };
        // The guests are told the host's name (`net::Msg::Names`).
        link.set_name(&self.name);
        self.link = Some(link);
        self.port = port;
    }

    /// An online server stops serving (it quits): dropping the link says goodbye to the
    /// guests.
    fn stop_hosting(&mut self, commands: &mut Commands, fighters: &mut Fighters) {
        self.link = None;
        self.forget_peers(commands, fighters);
    }

    fn start_joining(&mut self, at: &str) {
        match guest_session(at, &self.name) {
            Ok(link) => {
                self.link = Some(link);
                self.left_lobby = false;
                self.join_code = Some(at.trim().to_string());
                self.joining = Joining::Finding;
                self.finding_since = None;
            }
            Err(why) => {
                warn!("online: {why}");
                self.joining = Joining::Failed(why);
            }
        }
    }

    fn stop_joining(&mut self, crepl: &mut ClientReplication, commands: &mut Commands, fighters: &mut Fighters) {
        self.left_lobby |= self.is_guest();
        self.link = None;
        self.join_code = None;
        self.joining = Joining::Idle;
        crepl.host_lost = false;
        self.forget_peers(commands, fighters);
    }

    fn forget_peers(&mut self, commands: &mut Commands, fighters: &mut Fighters) {
        for p in std::mem::take(&mut self.peers.0).into_values() {
            fighters.set_puppet(p.puppet_ref(), None);
            if let Some(e) = p.root {
                commands.entity(e).despawn();
            }
            self.strays.extend(p.references());
        }
        self.server_more = None;
    }

    fn is_host(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.is_host())
    }

    pub(crate) fn is_guest(&self) -> bool {
        self.link.as_ref().is_some_and(|l| !l.is_host())
    }

    /// A player's game that has heard its server's first state: the link is up both ways
    /// and the server's rules and world are on their way.
    pub(crate) fn server_heard(&self) -> bool {
        self.is_guest() && self.server_more.is_some()
    }

    /// For the agent bridge (§26.81): the server's name, whether it has been heard, and the
    /// other players as last heard (name, place, feet), the lost ones left out.
    pub(crate) fn agent_view(&self) -> (String, bool, Vec<SeenPlayer>) {
        let others = self
            .peers
            .values()
            .filter(|p| !p.lost)
            .filter_map(|p| p.samples.back().map(|(_, s)| SeenPlayer { name: p.name.clone(), place: s.place, feet: s.feet, yaw: s.yaw, pitch: s.pitch, flags: s.flags, actor: p.actor.or(Some(FormId(p.reference()))) }))
            .collect();
        (self.server_name.clone(), self.server_heard(), others)
    }
}

/// The main menu is up: this game has no player in the world yet.
fn at_main_menu(m: Option<&nvf_play::main_menu::MainMenu>) -> bool {
    m.is_some_and(|m| m.open)
}

/// What the lobby's list reads besides the link: the tables, the game, the share answers.
type LobbyReads<'w> = (Option<Res<'w, Tables>>, Option<Res<'w, nvf_play::script::ScriptState>>, Option<Res<'w, nvf_play::online::progress::OnlineProgress>>);

/// The lobby screens' asks and what the screens show.
#[allow(clippy::too_many_arguments)]
fn lobby(
    mut commands: Commands,
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>,
    mut asks: MessageReader<LobbyRequest>,
    mut state: ResMut<LobbyState>,
    mut fighters: ResMut<Fighters>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    windows: Query<&mut Window, With<PrimaryWindow>>,
    mut titled: Local<Option<String>>,
    (tables, script, _progress): LobbyReads,
    mut told_failure: Local<Option<String>>,
    (mut runs, mut join_run): (MessageWriter<nvf_play::lobby::JoinRun>, Local<bool>),
) {
    let crepl = &mut *crepl;
    let now = time.elapsed_secs();
    let online_state = &mut *online_state;
    let mut say = |n: String| {
        info!("online: {n}");
        if let Some(c) = corner.as_mut() {
            c.push(n.into());
        }
    };
    for ask in asks.read() {
        match ask {
            // A guest leaves its server (dropping the link says goodbye) and plays on alone
            // in its own world.
            LobbyRequest::Leave if online_state.is_guest() => {
                online_state.stop_joining(crepl, &mut commands, &mut fighters);
                say("You left the server".into());
            }
            LobbyRequest::Leave => {}
            LobbyRequest::Find(at) => {
                if online_state.is_host() {
                    continue;
                }
                online_state.stop_joining(crepl, &mut commands, &mut fighters);
                online_state.start_joining(at);
            }
            LobbyRequest::Cancel => {
                if online_state.is_guest() && at_main_menu(main_menu.as_deref()) {
                    online_state.stop_joining(crepl, &mut commands, &mut fighters);
                }
                if matches!(online_state.joining, Joining::Failed(_)) {
                    online_state.joining = Joining::Idle;
                }
            }
        }
    }
    // A guest's search: answered, refused (events, `take_events`), or given up.
    if online_state.joining == Joining::Finding {
        let welcomed = online_state.link.as_ref().is_some_and(|l| l.id().is_some());
        let since = *online_state.finding_since.get_or_insert(now);
        if welcomed {
            online_state.joining = Joining::Found;
        } else if now - since > FIND_FOR {
            online_state.link = None;
            online_state.left_lobby = true;
            online_state.joining = Joining::Failed("No answer from the server: check its address, and that it is running.".into());
        }
    }
    // Found from the main menu: the game starts again in the world, joined to it
    // (`nvf_play::lobby::JoinRun`, `crate::handoff`); this run leaves without a goodbye,
    // so the server keeps its place for the new run (the same token).
    if online_state.joining == Joining::Found && at_main_menu(main_menu.as_deref()) && !*join_run {
        if let (Some(at), Some(link)) = (online_state.join_code.clone(), online_state.link.take()) {
            link.abandon();
            info!("online: the server at {at} answered: the game starts again joined to it");
            runs.write(nvf_play::lobby::JoinRun(at));
            *join_run = true;
        }
    }
    // A join that failed is said on the screen too, not only on the lobby screen (a join
    // from the command line has none), once each reason.
    match &online_state.joining {
        // Told once the HUD's corner is there to say it (a join from the command line fails
        // before the world is up).
        Joining::Failed(why) if told_failure.as_deref() != Some(why.as_str()) => {
            if let Some(c) = corner.as_deref_mut() {
                warn!("online: could not join: {why}");
                c.push(format!("Could not join: {why}").into());
                *told_failure = Some(why.clone());
            }
        }
        Joining::Failed(_) => {}
        _ => *told_failure = None,
    }
    let mut players = Vec::new();
    // This player by its character's name, as the others call it (item 19).
    let me = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| rt.game.player.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| online_state.name.clone());
    if online_state.link.is_some() {
        let sharing = |_: Option<PlayerId>| -> &'static str { "" };
        players.push(format!("{me} (you){}", sharing(None)));
        for (&id, p) in &online_state.peers {
            let n = format!("{}{}", label(id, &p.name), sharing(Some(id)));
            // A player at a minigame table says so (the others' tables, module notes).
            let n = match tables.as_deref().and_then(|t| t.at_table(id)) {
                Some(g) => format!("{n} (at {})", nvf_play::online::minigames::tables::game::word(g)),
                None => n,
            };
            players.push(if p.lost { format!("{n} (reconnecting)") } else { n });
        }
    }
    state.set_if_neq(LobbyState { players, joining: online_state.joining.clone(), guest: online_state.is_guest() });
    // The window's title says what this game is in online play (§26.179).
    let what = match online_state.link.as_ref().map(|l| (l.is_host(), l.id().is_some())) {
        None => "NVForever".to_string(),
        Some((true, _)) => format!("NVForever server (port {})", online_state.port),
        Some((false, joined)) => player_title(joined, &online_state.server_name, &me),
    };
    if titled.as_deref() != Some(what.as_str()) {
        set_title(&what, windows);
        *titled = Some(what);
    }
}

/// The other players as this game knows them (module notes), by their wire's number: on a
/// server its slot (a network address, turned into its session in one place,
/// [`Peers::of`], online-server.md §26.56).
#[derive(Default)]
pub(in crate::online) struct Peers(BTreeMap<PlayerId, Peer>, u8);

impl std::ops::Deref for Peers {
    type Target = BTreeMap<PlayerId, Peer>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Peers {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'a> IntoIterator for &'a Peers {
    type Item = (&'a PlayerId, &'a Peer);
    type IntoIter = std::collections::btree_map::Iter<'a, PlayerId, Peer>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Peers {
    /// Player `id`'s entry, made if it is new: a new one gets the next puppet number free
    /// (round from 1 to 254: one freed is the last given again; the host's player is 0, 255 is
    /// [`ANOTHER_PLAYER`]). Keys:
    /// the server's are its slots, a player's game's the public ids (`net::Event`).
    pub(in crate::online) fn at(&mut self, id: PlayerId) -> &mut Peer {
        if !self.0.contains_key(&id) {
            let puppet = if id == 0 {
                0
            } else {
                let used: std::collections::HashSet<u8> = self.0.values().map(|p| p.puppet).collect();
                let from = self.1;
                let free = (1..=254u8).map(|i| ((u16::from(from) + u16::from(i) - 1) % 254 + 1) as u8).find(|n| !used.contains(n)).unwrap_or(254);
                self.1 = free;
                free
            };
            self.0.insert(id, Peer { puppet, ..Peer::default() });
        }
        self.0.get_mut(&id).expect("just made")
    }

    /// The server: the entry of the player in slot `slot`.
    pub(in crate::online) fn slot(&self, slot: u8) -> Option<&Peer> {
        self.0.get(&PlayerId::from(slot))
    }

    /// The server: [`Peers::slot`], to change.
    pub(in crate::online) fn slot_mut(&mut self, slot: u8) -> Option<&mut Peer> {
        self.0.get_mut(&PlayerId::from(slot))
    }

    /// The server: its players by slot (its keys are slots, [`Peers::at`]).
    pub(in crate::online) fn slots(&self) -> impl Iterator<Item = (u8, &Peer)> + '_ {
        self.0.iter().filter_map(|(&id, p)| Some((u8::try_from(id).ok()?, p)))
    }

    /// The server: session `s`'s entry (its stand-in in its world), once it has one. The
    /// one place a server's session is turned into its entry here.
    pub(in crate::online) fn of(&self, s: nvf_net::sessions::SessionId) -> Option<&Peer> {
        self.slot(s.slot())
    }

    /// The server: session `s`'s stand-in actor ([`Peers::of`]).
    pub(in crate::online) fn stand_in(&self, s: nvf_net::sessions::SessionId) -> Option<FormId> {
        self.of(s).and_then(|p| p.actor)
    }

    /// The server: every open session's stand-in (closing or not, as its stand-in stays
    /// until its end is heard) and its newest state.
    pub(in crate::online) fn stand_ins(&self, sessions: &nvf_net::sessions::Sessions) -> BTreeMap<nvf_net::sessions::SessionId, (Option<FormId>, Option<PlayerState>)> {
        sessions.iter().filter_map(|e| self.of(e.id).map(|p| (e.id, (p.actor, p.samples.back().map(|s| s.1))))).collect()
    }

    /// The server: the players its stream goes to: each live session whose stand-in is
    /// heard (not lost), with its place, feet and yaw as last heard.
    pub(in crate::online) fn guests(&self, sessions: &nvf_net::sessions::Sessions) -> Vec<(nvf_net::sessions::SessionId, Place, [f32; 3], f32)> {
        sessions.iter().filter(|e| e.closing.is_none()).filter_map(|e| self.of(e.id).filter(|p| !p.lost).and_then(|p| p.samples.back()).map(|(_, s)| (e.id, s.place, s.feet, s.yaw))).collect()
    }
}

#[derive(Default)]
struct Peer {
    /// Its puppet's number on this screen ([`PUPPET_REF`] + it; [`Peers::at`]): a player's
    /// public id is too wide for the references kept for puppets.
    puppet: u8,
    name: String,
    /// States as they came (seconds of `Time`, state), oldest first.
    samples: VecDeque<(f32, PlayerState)>,
    lost: bool,
    spawned: bool,
    root: Option<Entity>,
    /// The space the puppet was drawn in.
    drawn_in: Option<Place>,
    failed: bool,
    /// The attack and reload counters played up to (None until the first state: those
    /// before it are not played).
    played: Option<(u16, u16)>,
    /// Its look, once heard: `Some(None)` for the player record's own (no character
    /// creator look).
    look: Option<Option<Look>>,
    /// The head it chose for the others' maps (`nvf_play::online::heads`), empty for the
    /// plain Vault Boy.
    head: String,
    /// On the host: its actor in this world ([`stand_ins`]).
    actor: Option<FormId>,
    /// Down, as last seen ([`downed`]); drawn anew (standing) on the next frame.
    down: bool,
    redraw: bool,
    /// Every body of this player in the world is taken away before it is drawn again
    /// ([`Peer::undraw`]).
    purge: bool,
    /// Knocked down in its own game: its puppet lies since then (seconds of `Time`;
    /// [`knockdown_falls`]).
    fell_at: Option<f32>,
    /// The throw its fallen puppet's ragdoll is still to get (game units a second, game
    /// space), and since when it waits for the ragdoll ([`knockdown_falls`]).
    fall_shove: Option<([f32; 3], f32)>,
    /// Knocked down and up again: its puppet getting up from where the body lay ([`revive`]).
    rising: Option<revive::Rising>,
    /// Its own body was seen knocked down (`flag::LYING`) and its puppet fell here for it
    /// ([`knockdown_falls`]); cleared once the body is up again, so one knockdown is one
    /// fall.
    lying_fell: bool,
    /// Fell here for its own game's knockdown (a blast): where its player's feet were
    /// then, and when; its puppet's ragdoll is thrown the way they go next
    /// ([`knockdown_falls`]).
    fall_from: Option<([f32; 3], f32)>,
}

impl Peer {
    /// The reference its puppet is drawn with: its actor's on the host, else
    /// [`PUPPET_REF`] + its puppet number.
    fn reference(&self) -> u32 {
        self.actor.map_or(self.puppet_ref(), |r| r.0)
    }

    /// Its puppet's reference ([`PUPPET_REF`] + its puppet number).
    fn puppet_ref(&self) -> u32 {
        PUPPET_REF + u32::from(self.puppet)
    }

    /// The references its bodies can have: its puppet's, and its actor's on the host.
    fn references(&self) -> impl Iterator<Item = u32> {
        std::iter::once(self.puppet_ref()).chain(self.actor.map(|r| r.0))
    }

    /// Take its body away, to be drawn anew. Not only the root it knows: a body spawned
    /// in the frames before its root is found (or one left lying when it got up) would
    /// stay behind, frozen where it was; [`draw`] takes every body of its references away
    /// first ([`Peer::purge`]).
    fn undraw(&mut self) {
        self.root = None;
        self.spawned = false;
        self.drawn_in = None;
        self.purge = true;
    }

    /// Whether this game still hears it at `now` (seconds of `Time`): its newest state is
    /// younger than [`OUT_OF_HEARING`], or it is lost (its body is kept, greyed). One not
    /// heard has no body here ([`draw`]) and is not "here" for the name tags, the wheel and
    /// the rest ([`social_mates`]): its newest state is only where it was last heard.
    fn heard(&self, now: f32) -> bool {
        self.lost || self.samples.back().is_none_or(|(t, _)| now - *t < OUT_OF_HEARING)
    }

    /// Forget where its bodies lay: the ragdolls of its references and their resting
    /// poses (`ragdoll::Ragdolls::rest`, kept by reference for a body drawn again). A
    /// puppet's reference is the same for its player's every life, so its next death was
    /// laid where the last one came to rest: the first place it died (§26.86).
    fn forget_bodies(&self, ragdolls: &mut crate::ragdoll::Ragdolls, mut phys: Option<&mut nvf_play::phys::PhysState>) {
        for r in self.references() {
            if let Some(ph) = phys.as_deref_mut() {
                ph.world.remove_ragdoll(r);
            }
            if ragdolls.forget(r) {
                info!("online: {}'s body {r:08X}: where it lay before is forgotten", self.name);
            }
        }
    }

    /// The pose to draw at `t`: blended between the states either side of it.
    fn pose(&self, t: f32) -> Option<(Place, [f32; 3], f32, bool)> {
        let last = self.samples.back()?.1;
        let i = self.samples.iter().position(|(at, _)| *at > t);
        let (a, b, f, dt) = match i {
            None => return Some((last.place, last.feet, last.yaw, false)),
            Some(0) => {
                let s = self.samples[0].1;
                return Some((s.place, s.feet, s.yaw, false));
            }
            Some(i) => {
                let (ta, a) = self.samples[i - 1];
                let (tb, b) = self.samples[i];
                (a, b, ((t - ta) / (tb - ta).max(1e-4)).clamp(0.0, 1.0), tb - ta)
            }
        };
        if a.place != b.place {
            return Some((b.place, b.feet, b.yaw, false));
        }
        // Put there, not walked there: a respawn, a pull-back or a trip in the same
        // worldspace (its states stop behind the loading screen, seconds apart) is drawn
        // where it ends once its time comes. Blended, a respawned player flew from where it
        // died to its spawn point on every screen and on the server (§26.68).
        if player_jumped(&a, &b, dt) {
            return Some(if f < 1.0 { (a.place, a.feet, a.yaw, false) } else { (b.place, b.feet, b.yaw, false) });
        }
        let feet = std::array::from_fn(|k| a.feet[k] + (b.feet[k] - a.feet[k]) * f);
        let turn = (b.yaw - a.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let moved = (0..3).map(|k| (b.feet[k] - a.feet[k]).powi(2)).sum::<f32>() > 0.25;
        Some((b.place, feet, a.yaw + turn * f, moved && !self.lost))
    }
}

/// The minigame tables between this game and the link: who is on, who is near, this
/// player's table view out and its actions for the others' tables (nvf-play
/// `online_tables`).
fn tables(online_state: Res<OnlineState>, sessions: Option<Res<crate::online::Sessions>>, player: Option<Res<Player>>, loc: Option<Res<Location>>, tables: Option<ResMut<Tables>>) {
    let Some(mut tables) = tables else { return };
    let Some(link) = online_state.link.as_ref() else {
        if tables.on {
            *tables = Default::default();
        }
        return;
    };
    tables.on = true;
    // Its public id (§26.57): the others name it so.
    tables.me = link.me();
    tables.host = link.is_host();
    tables.names = online_state.peers.iter().map(|(&id, p)| (id, p.name.clone())).collect();
    // This player's own name too, for lines about a game it plays in (arm wrestling).
    if let Some(me) = tables.me.filter(|_| !online_state.name.is_empty()) {
        tables.names.insert(me, online_state.name.clone());
    }
    // A server's peers go by slot, its tables by public id (§26.181): the names by that id,
    // and nothing kept of a player who is gone.
    if let Some(sessions) = sessions.as_deref().filter(|_| tables.host) {
        tables.names = sessions.iter().filter_map(|e| Some((sessions.public(e.id)?, sessions.name(e.id)?.to_string()))).collect();
        tables.seen.retain(|p, _| sessions.by_public(*p).is_some());
        tables.actions_in.retain(|a| sessions.by_public(a.0).is_some());
    }
    let here = loc.as_deref().map(place_of);
    tables.near = online_state
        .peers
        .iter()
        .filter(|(_, p)| !p.lost)
        .filter_map(|(&id, p)| {
            let s = p.samples.back()?.1;
            let feet = player.as_deref()?.feet;
            let d2 = (0..3).map(|k| (s.feet[k] - feet[k]).powi(2)).sum::<f32>();
            (Some(s.place) == here && d2 < nvf_play::online::minigames::tables::WATCH_RANGE.powi(2)).then_some(id)
        })
        .collect();
    link.set_table(tables.out.clone().map(|(table, game, blob)| net::TableView { table, game, blob }));
    for (table, game, blob) in std::mem::take(&mut tables.actions_out) {
        link.send_table_action(table, game, blob);
    }
}

/// The other players for the interaction wheel (`nvf_play::online::social`): who they are,
/// What the other players here emote, for their puppets (`crate::emote_play`).
fn peer_emotes(online_state: Res<OnlineState>, loc: Option<Res<Location>>, out: Option<ResMut<crate::emote_play::PeerEmotes>>) {
    let Some(mut out) = out else { return };
    let here = loc.as_deref().map(place_of);
    let want: Vec<(u32, nvf_net::net::EmoteState)> = online_state
        .peers
        .values()
        .filter_map(|p| {
            let &(_, s) = p.samples.back()?;
            (!p.lost && Some(s.place) == here && s.emote.id != 0).then_some((p.reference(), s.emote))
        })
        .collect();
    if out.0 != want {
        out.0 = want;
    }
}

/// where, and whether this player is indoors.
fn social_mates(time: Res<Time>, online_state: Res<OnlineState>, loc: Option<Res<Location>>, mut mates: ResMut<nvf_play::online::social::SocialMates>) {
    use nvf_play::online::social::{Mate, SocialMates};
    let now = time.elapsed_secs();
    let want = match (online_state.link.as_ref(), loc.as_deref()) {
        (Some(link), Some(loc)) => {
            let here = place_of(loc);
            SocialMates {
                me: link.me(),
                interior: loc.interior.is_some(),
                mates: online_state
                    .peers
                    .iter()
                    .filter_map(|(&id, p)| {
                        let &(_, s) = p.samples.back()?;
                        // Here only while heard: a player gone out of hearing (a fast travel,
                        // a door) has no body here, and its newest state is where it was last
                        // heard: its name tag hung in the air there (§26.86).
                        Some(Mate { id, name: label(id, &p.name), reference: p.reference(), here: s.place == here && p.heard(now), feet: s.feet, yaw: s.yaw, down: s.has(flag::DOWN), lost: p.lost, weapon: s.weapon, attacks: s.attacks, sights: s.has(flag::SIGHTS), pitch: s.pitch, health: s.health, cloaked: s.more & nvf_net::net::more_flag::CLOAKED != 0, sneaking: s.has(flag::SNEAKING) })
                    })
                    .collect(),
            }
        }
        _ => SocialMates::default(),
    };
    if *mates != want {
        *mates = want;
    }
}

/// The longest a knocked-down player's puppet lies here: it gets up when the player's
/// own body does (`flag::LYING` ends), and is drawn standing if that has not begun by then
/// (seconds) [design: its own knockdown lies about 2.5 s, observed 2026-11-07].
const FALL_MAX: f32 = 8.0;

/// How long a fallen puppet's throw waits for its ragdoll before it is let go (seconds).
const SHOVE_WAIT: f32 = 2.0;

/// A knocked-down player's feet gone this far (game units) in its own game tell which
/// way its body was thrown [design: above the samples' jitter].
const FALL_TELL: f32 = 12.0;
/// How long after the fall that is looked for (seconds) [design: a throw shows within
/// a few samples; a body that has not moved by then fell in place].
const FALL_TELL_WAIT: f32 = 0.6;
/// The throw of a fallen puppet's ragdoll: speed along the way its player's feet went,
/// and up, game units a second [design: "a few feet back", the knockdown's own].
const THROW: (f32, f32) = (320.0, 180.0);

/// The throw for a body at `to` that went there from `from`: that way, and up.
fn throw(to: [f32; 3], from: [f32; 3]) -> [f32; 3] {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let d = dx.hypot(dy);
    let (x, y) = if d > 1e-3 { (dx / d, dy / d) } else { (0.0, 1.0) };
    [x * THROW.0, y * THROW.0, THROW.1]
}

/// Another player knocked down in its own game (`flag::LYING`: a blast): its puppet falls
/// here too, as a downed player's does ([`downed`]), its ragdoll thrown the way its
/// player's body went, and gets up with its own body (`revive::bodies`), at most
/// [`FALL_MAX`] after the fall.
#[allow(clippy::too_many_arguments)]
fn knockdown_falls(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut ragdolls: ResMut<crate::ragdoll::Ragdolls>,
    (mut hits, mut pushes): (MessageWriter<ActorHit>, MessageWriter<nvf_play::combat::ActorPush>),
    mut corpses: Query<(&RefVisual, &mut crate::ragdoll::Corpse, &GlobalTransform)>,
) {
    // Only a client's picture (§26.147): on the server a player's reference is its
    // stand-in, and a knocked-down client marked it dead there, so the server took no
    // hurt on it any more (`characters`) and its death waited until something else
    // emptied its health. The server's stand-ins are `life`'s alone.
    if server() {
        return;
    }
    let now = time.elapsed_secs();
    let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) else { return };
    // Any other player whose own body lies knocked down (`flag::LYING`, its own
    // `player_knockdown`): a blast. Its puppet falls here too, in place, and gets up with
    // its body. Before, a player saw it stand, then jump to where its body had lain once
    // it rose (queue 2026-11-08 item 104).
    for (&id, p) in online_state.peers.iter_mut() {
        let lies = p.samples.back().is_some_and(|(_, s)| s.has(flag::LYING) && !s.has(flag::DOWN));
        if !lies {
            p.lying_fell = false;
            continue;
        }
        if p.lying_fell || p.down || p.fell_at.is_some() || p.rising.is_some() {
            continue;
        }
        p.lying_fell = true;
        let r = p.reference();
        p.fell_at = Some(now);
        p.rising = Some(revive::Rising::Start { since: now });
        g.extra.entry(FormId(r)).or_default().dead = true;
        hits.write(ActorHit { form_id: r, died: true, knocked_out: false, location: -1, crippled: false, part_crippled: false, torso_crippled: false, by: None, share: 1.0, guard_broken: false, weapon: None });
        info!("online: {} is knocked down in its own game: the puppet falls here too", label(id, &p.name));
        p.fall_from = p.samples.back().map(|(_, s)| (s.feet, now));
    }
    // Its own game threw its body, and its feet start to go the throw's way. The puppet's
    // ragdoll is thrown the same way ([`throw`]): before, it fell in place, came to rest far
    // from where its player got up (270 units in a run of 2026-11-09) and the get-up had
    // to make that up.
    for (&id, p) in online_state.peers.iter_mut() {
        let Some((from, since)) = p.fall_from else { continue };
        let Some(&(_, s)) = p.samples.back() else { continue };
        let gone = (s.feet[0] - from[0]).hypot(s.feet[1] - from[1]);
        if gone >= FALL_TELL {
            let shove = throw(s.feet, from);
            p.fall_shove = Some((shove, now));
            p.fall_from = None;
            info!("online: {}'s body goes ({:.0}, {:.0}) in its own game: the puppet is thrown that way", label(id, &p.name), shove[0], shove[1]);
        } else if now - since > FALL_TELL_WAIT || !p.lying_fell {
            p.fall_from = None;
        }
    }
    // The throw: the ragdoll starts with it, or (already in the world) is pushed by it.
    for (&id, p) in online_state.peers.iter_mut() {
        let Some((shove, since)) = p.fall_shove else { continue };
        let r = p.reference();
        match corpses.iter_mut().find(|(v, ..)| v.0 == r) {
            Some((_, mut c, _)) if !c.live => {
                c.velocity = shove;
                p.fall_shove = None;
                info!("online: {}'s ragdoll starts thrown at ({:.0}, {:.0}, {:.0}) units/s", label(id, &p.name), shove[0], shove[1], shove[2]);
            }
            Some((_, _, gt)) => {
                pushes.write(nvf_play::combat::ActorPush { form_id: r, point: nvf_play::space::to_game(gt.translation()), dv: shove });
                p.fall_shove = None;
                info!("online: {}'s ragdoll is pushed by the throw ({:.0}, {:.0}, {:.0}) units/s", label(id, &p.name), shove[0], shove[1], shove[2]);
            }
            None if now - since > SHOVE_WAIT => {
                p.fall_shove = None;
                info!("online: {}'s puppet has no ragdoll: it falls in place", label(id, &p.name));
            }
            None => {}
        }
    }
    // Up: the get-up has begun (or the puppet was drawn standing for want of a body, a
    // pose or a clip, `revive::bodies`); without either by then, it stands up as it did.
    for (&id, p) in online_state.peers.iter_mut() {
        let Some(t) = p.fell_at else { continue };
        let waiting = matches!(p.rising, Some(revive::Rising::Start { .. }));
        if p.down || (waiting && now - t < FALL_MAX) {
            if p.down {
                p.fell_at = None;
                p.fall_shove = None;
            }
            continue;
        }
        p.fell_at = None;
        p.fall_shove = None;
        let r = p.reference();
        g.extra.entry(FormId(r)).or_default().dead = false;
        if waiting {
            info!("online: {}'s get-up did not start: drawn standing", label(id, &p.name));
            p.rising = None;
            if let Some(ph) = phys.as_deref_mut() {
                ph.world.remove_ragdoll(r);
            }
            ragdolls.rest.remove(&r);
            p.redraw = true;
        } else {
            info!("online: {} is up again here after the knockdown, {:.1} s after the fall", label(id, &p.name), now - t);
        }
    }
}

fn label(id: PlayerId, name: &str) -> String {
    match (id, name.is_empty()) {
        (0, true) => "The host".into(),
        (_, true) => format!("Player {}", id + 1),
        _ => name.to_string(),
    }
}

fn place_of(loc: &Location) -> Place {
    loc.interior.map_or(Place::Exterior(loc.world), Place::Interior)
}

/// A player's window's title on a server (§26.179): the server's name and the character's,
/// each once it is known. The player's number on the wire is the server's own business (it
/// is a slot, given again to the next player), so the title never shows it.
fn player_title(joined: bool, server: &str, me: &str) -> String {
    let mut title = String::from("NVForever Online");
    if !joined {
        return title + " (joining)";
    }
    for part in [server.trim(), me.trim()] {
        if !part.is_empty() {
            title.push_str(" - ");
            title.push_str(part);
        }
    }
    title
}

fn set_title(what: &str, mut windows: Query<&mut Window, With<PrimaryWindow>>) {
    for mut w in &mut windows {
        w.title = what.to_string();
    }
}

/// What the player is doing, as the combat and control systems leave it this frame.
#[derive(bevy::ecs::system::SystemParam)]
struct Doing<'w> {
    control: Option<Res<'w, nvf_play::control::PlayerControl>>,
    anim: Option<Res<'w, nvf_play::combat::WeaponAnim>>,
    combat: Option<Res<'w, nvf_play::combat::Combat>>,
    zoom: Option<Res<'w, nvf_play::aim_zoom::AimZoom>>,
    phys: Option<Res<'w, nvf_play::phys::PhysState>>,
    actor_world: Option<Res<'w, ActorWorld>>,
    sim: Option<Res<'w, nvf_play::sim::SimState>>,
    script: Option<Res<'w, nvf_play::script::ScriptState>>,
    flashlight: Option<Res<'w, nvf_play::flashlight::Flashlight>>,
    /// The Pip-Boy up in full or for a glance (`crate::pipboy_check`).
    pipboy: (Option<Res<'w, nvf_play::pipboy::PipBoy>>, Option<Res<'w, nvf_play::pipboy::glance::Glance>>),
    /// The furniture holding the player (`nvf_play::furniture`).
    seat: Option<Res<'w, nvf_play::furniture::PlayerSeat>>,
    knockdown: Option<Res<'w, crate::player_knockdown::PlayerKnockdown>>,
    /// The battle music's test: in combat no one may fast travel to this player.
    cues: Option<Res<'w, nvf_play::music::MusicCues>>,
    /// The head the others see this player as on their maps (`nvf_play::online::heads`).
    head: Option<Res<'w, nvf_play::online::heads::MapHead>>,
    /// The emote this player plays (`crate::emote_play`).
    emote: Option<Res<'w, crate::emote_play::LocalEmote>>,
    /// A slot machine's idle this player plays (`crate::slots_seat`), in the emote's place.
    slot_idle: Option<Res<'w, crate::slots_seat::SlotIdle>>,
    /// The HUD's health, for the bar over this player's head on the others' screens.
    hud: Option<Res<'w, nvf_play::hud::HudView>>,
}

/// The others' Pip-Boys for this game: each puppet's check (`crate::pipboy_check`), where
/// the others are for the glance's map (`nvf_play::pipboy::glance::OnlineMates`), and
/// whether the full Pip-Boy may leave the world running (`nvf_play::menu::LiveMenu`: in a
/// session).
fn pipboy_share(
    online_state: Res<OnlineState>,
    mut checks: ResMut<crate::pipboy_check::PuppetChecks>,
    mut mates: ResMut<nvf_play::pipboy::glance::OnlineMates>,
    mut live: ResMut<nvf_play::menu::LiveMenu>,
    mut vats: ResMut<nvf_play::vats_mode::VatsMode>,
    rt: Option<ResMut<nvf_play::rt_vats::RtVats>>,
    party: Option<Res<nvf_play::online::party::PartyState>>,
) {
    use nvf_play::pipboy::glance::{Check, Mate};
    let in_session = online_state.link.is_some();
    if live.allowed != in_session {
        live.allowed = in_session;
    }
    // In a session V is the real-time lock (`nvf_play::rt_vats`, queue item 196), for the
    // host and every guest [design: the owner 2026-11-12, "it should be based on the real
    // time vats mod but just using the new limb darwing technique instaead of the
    // diamond"]. VATS mode, should the lock's switch be off, keeps the clock running: the
    // clock is everyone's (`nvf_play::vats_mode::VatsMode::shared_clock`).
    let fellows: Vec<u32> = online_state.peers.values().flat_map(|p| p.references()).collect();
    if let Some(mut rt) = rt {
        if rt.fellow_players != fellows {
            rt.fellow_players = fellows.clone();
        }
        if rt.allowed != in_session {
            rt.allowed = in_session;
            info!("vats: {}", if in_session { "an online session: V is real-time VATS (the lock)" } else { "no session: V is VATS mode as the settings page has it" });
        }
    }
    if vats.shared_clock != in_session {
        vats.shared_clock = in_session;
    }
    // The other players' bodies, which VATS does not offer as targets.
    if vats.fellow_players != fellows {
        vats.fellow_players = fellows;
    }
    let mut want = std::collections::HashMap::new();
    let mut seen = Vec::new();
    // An online server's players are not on each other's maps (owner, 2026-12-01), but
    // for this player's party (owner, 2026-12-10; §26.84), which no map's mark is a way
    // to travel to.
    let server = online_state.server_heard();
    let member = |id: PlayerId| party.as_deref().is_some_and(|p| p.is_member(id));
    for (&id, p) in &online_state.peers {
        let Some(&(_, newest)) = p.samples.back() else { continue };
        let check = Check::from_code(newest.pipboy);
        if check != Check::None && !p.lost {
            want.insert(p.reference(), check);
        }
        if !p.lost {
            let (interior, world) = match newest.place {
                Place::Interior(c) => (Some(c), 0),
                Place::Exterior(w) => (None, w),
            };
            let more = |f: u8| newest.more & f != 0;
            seen.push(Mate {
                name: label(id, &p.name),
                interior,
                world,
                feet: newest.feet,
                yaw: newest.yaw,
                reference: p.reference(),
                head: p.head.clone(),
                combat: more(nvf_net::net::more_flag::COMBAT),
                no_travel: server || more(nvf_net::net::more_flag::NO_TRAVEL),
                on_map: !server || member(id),
            });
        }
    }
    // The party's members too far for their own states to reach this game: where the
    // server last said they are.
    if let Some(party) = party.as_deref().filter(|_| server) {
        for m in party.places.iter().filter(|m| party.is_member(m.player) && online_state.peers.iter().all(|(&id, p)| id != m.player || p.lost || p.samples.is_empty())) {
            seen.push(Mate { name: label(m.player, party.name(m.player).unwrap_or("")), interior: m.interior, world: m.world, feet: m.feet, yaw: m.yaw, reference: 0, head: String::new(), combat: false, no_travel: true, on_map: true });
        }
    }
    if checks.0 != want {
        checks.0 = want;
    }
    if mates.0 != seen {
        mates.0 = seen;
    }
}

/// Hand the link this game's newest state (it sends it on its own thread).
#[allow(clippy::too_many_arguments)]
fn send(online_state: Res<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>, player: Option<Res<Player>>, loc: Option<Res<Location>>, state: Option<Res<State<PlayState>>>, main_menu: Option<Res<nvf_play::main_menu::MainMenu>>, doing: Doing, mut was_lying: Local<bool>) {
    let crepl = &mut *crepl;
    let (Some(link), Some(player), Some(loc)) = (online_state.link.as_ref(), player, loc) else { return };
    // At the main menu there is no player yet (the link says it is there all the same).
    if at_main_menu(main_menu.as_deref()) {
        return;
    }
    // Behind a loading screen the place is the one being left (keep the last state sent)
    // until the trip is made: then the server is told at once (`client::syncing::arrive`).
    if state.as_ref().is_some_and(|s| *s.get() == PlayState::Loading) && crepl.arrival.at != Some(place_of(&loc)) {
        return;
    }
    let mut s = PlayerState::at(place_of(&loc), player.feet, player.heading);
    s.pitch = player.pitch;
    let control = doing.control.as_deref();
    let out = control.is_some_and(|c| c.weapon_out);
    let aiming = out && control.is_some_and(|c| c.aiming);
    let mut flags = 0;
    flags |= if out { flag::DRAWN } else { 0 };
    flags |= if aiming { flag::AIMING } else { 0 };
    flags |= if control.is_some_and(|c| c.sneak) { flag::SNEAKING } else { 0 };
    flags |= if doing.phys.as_ref().and_then(|p| p.player.as_ref()).is_some_and(|c| !c.grounded) { flag::AIR } else { 0 };
    let sights = match (doing.combat.as_deref(), doing.anim.as_deref()) {
        (Some(c), Some(a)) => c.player_sights_up(a, aiming),
        _ => false,
    } || doing.zoom.as_ref().is_some_and(|z| z.aimed);
    flags |= if sights && out { flag::SIGHTS } else { 0 };
    flags |= if doing.script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(FormId::PLAYER_REF)) { flag::DOWN } else { 0 };
    flags |= if doing.flashlight.as_ref().is_some_and(|f| f.on) { flag::LIGHT } else { 0 };
    let lying = doing.knockdown.as_ref().is_some_and(|k| k.lying());
    flags |= if lying { flag::LYING } else { 0 };
    if lying != *was_lying {
        *was_lying = lying;
        // The others' copies of this player get up when this ends (`revive::bodies`).
        info!("online: sent: this player's body {}", if lying { "lies" } else { "gets up" });
    }
    s.flags = flags;
    s.health = doing.hud.as_ref().filter(|h| h.health.is_finite()).map_or(nvf_net::net::HEALTH_UNKNOWN, |h| (h.health.clamp(0.0, 1.0) * 100.0).round() as u8);
    if doing.phys.as_ref().and_then(|p| p.player.as_ref()).is_some_and(|c| c.swimming) {
        s.more |= nvf_net::net::more_flag::SWIMMING;
    }
    // Whether the others may fast travel to this player (queue item 134): not in combat,
    // and not in a conversation, a scene holding the movement controls, or with fast
    // travel turned off by a script.
    if doing.cues.as_ref().is_some_and(|c| c.combat) {
        s.more |= nvf_net::net::more_flag::COMBAT;
    }
    let held = doing.script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.player.fast_travel.travel_disabled || rt.game.player.controls_disabled[0]);
    if held || state.as_ref().is_some_and(|s| *s.get() == PlayState::Dialogue) {
        s.more |= nvf_net::net::more_flag::NO_TRAVEL;
    }
    // A menu or a conversation stops this game's physics, in mid-jump too: the server does
    // not take that for hanging in the air (§26.262).
    if state.as_ref().is_some_and(|s| *s.get() != PlayState::Playing) {
        s.more |= nvf_net::net::more_flag::STILL;
    }
    // A Stealth Boy's field on this player (Chameleon 1 or more, `stealth_field`): the
    // others draw it see-through (an online server passes on its own word, §26.37).
    if doing.script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| fnv_game::functions::actor_value_temporary(&rt.game, FormId::PLAYER_REF, fnv_game::detection::CHAMELEON) >= 1.0) {
        s.more |= nvf_net::net::more_flag::CLOAKED;
    }
    if let (Some(pip), Some(glance)) = (doing.pipboy.0.as_deref(), doing.pipboy.1.as_deref()) {
        s.pipboy = nvf_play::pipboy::glance::Check::of(pip, glance).code();
    }
    let worn = match (doing.actor_world.as_deref(), doing.sim.as_deref()) {
        (Some(w), Some(sim)) => Equipment::of(w, Some(&sim.world), FormId::PLAYER_REF.0),
        _ => None,
    };
    let weapon = doing.combat.as_ref().and_then(|c| c.player_weapon()).or(worn.as_ref().and_then(|e| e.weapon));
    s.weapon = weapon.map_or(0, |w| w.0);
    // Its mods, for the others to draw the modded model (§26.41).
    s.weapon_mods = match (weapon, worn.as_ref()) {
        (Some(w), Some(e)) if e.weapon == Some(w) => e.weapon_mods,
        (Some(w), _) => doing.sim.as_deref().and_then(|sim| sim.world.peek(FormId::PLAYER_REF)).and_then(|p| p.inventory.as_ref()).map_or(0, |i| i.mods_in_use(w)),
        (None, _) => 0,
    };
    // The ammunition it loads, which an online server judges its shots by (§26.77).
    s.ammo = doing.combat.as_ref().filter(|c| weapon.is_some() && c.player_weapon() == weapon).and_then(|c| c.player_ammo()).map_or(0, |a| a.0);
    for (slot, w) in s.worn.iter_mut().zip(worn.iter().flat_map(|e| e.worn.iter())) {
        *slot = w.0;
        s.worn_len += 1;
    }
    // Getting off is sent as off: the others' puppet starts its getting-off clip with this
    // player's, not once it has ended (3.4 s late on both screens otherwise; ship13's
    // slots-coop-2p-exit, as armwrestle-c found for NPCs).
    s.furniture = doing.seat.as_deref().filter(|seat| !seat.getting_off).and_then(|seat| seat.on).unwrap_or(0);
    // An emote: the others' puppets play it, facing where the body does (the mouse turns
    // the camera meanwhile, not the body).
    if let Some(e) = doing.emote.as_deref() {
        s.emote = e.state;
        if let Some(h) = e.heading {
            s.yaw = h;
        }
    }
    if let Some(e) = doing.slot_idle.as_deref().map(|x| x.state).filter(|e| e.id != 0) {
        s.emote = e;
    }
    if let Some(a) = doing.anim.as_deref() {
        s.attacks = a.attacks as u16;
        s.reloads = a.reloads as u16;
        s.attack_kind = attack_kind(a.swing.as_deref());
    }
    // A server has no player: its state says only that it is one, and its start place
    // (online-server.md §20); the others draw nothing for it, list it on no map and are
    // brought nowhere by it.
    if server() {
        s = PlayerState::at(s.place, s.feet, s.yaw);
        s.more = nvf_net::net::more_flag::SERVER | nvf_net::net::more_flag::NO_TRAVEL;
        if predict::predicting() {
            s.more |= nvf_net::net::more_flag::PREDICT;
        }
    }
    // Test aid: a forged weapon in hand, for the server's checks of hits (`hits`).
    let wielded = checks::WIELDED.load(std::sync::atomic::Ordering::Relaxed);
    if wielded != 0 && !server() {
        s.weapon = wielded;
    }
    // Test aid: a forged pose, sneaking or power attacks (`hits`, §26.37).
    let pose = checks::FORGED_POSE.load(std::sync::atomic::Ordering::Relaxed);
    if pose != 0 && !server() {
        if pose & 1 != 0 {
            s.flags |= flag::SNEAKING;
        }
        if pose & 2 != 0 {
            s.attacks = checks::FORGED_SWINGS.load(std::sync::atomic::Ordering::Relaxed);
            s.attack_kind = attack::POWER;
        }
    }
    // Test aid: a forged speed, for the server's checks (`authority`).
    if let (false, (_, Some(v))) = (server(), authority::forged()) {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        s.feet[0] += v * START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    }
    // Test aid: a forged rise (units a second, from its first state), for the vertical
    // checks (`authority`, §26.31).
    if let (false, Some(v)) = (server(), authority::forged_rise()) {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        s.feet[2] += v * START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    }
    link.set_state(s);
    // The link sends it again only when it changes (and every LOOK_EVERY).
    let rt = doing.script.as_deref().and_then(|s| s.rt.as_ref());
    let look = rt.and_then(|rt| rt.game.player.look.as_ref());
    // The character's own name (its account's).
    let name = rt.and_then(|rt| rt.game.player.name.as_deref()).unwrap_or_default();
    let head = doing.head.as_deref().map_or("", |h| h.0.as_str());
    link.set_look(encode_look(look, name, head));
}

/// What the newest attack was, from the melee swing's clip stem (`attackleft_b`,
/// `attackforwardpower`; none for a shot).
fn attack_kind(swing: Option<&str>) -> u8 {
    let Some(stem) = swing.map(str::to_ascii_lowercase) else { return attack::SHOT };
    if !stem.contains("power") {
        return attack::SWING;
    }
    if stem.contains("forward") {
        attack::POWER_FORWARD
    } else if stem.contains("back") {
        attack::POWER_BACK
    } else if stem.contains("left") {
        attack::POWER_LEFT
    } else if stem.contains("right") {
        attack::POWER_RIGHT
    } else {
        attack::POWER
    }
}

/// A weapon swung rather than fired (fists when none).
fn is_melee(world: Option<&ActorWorld>, weapon: Option<FormId>) -> bool {
    let Some(w) = weapon else { return true };
    let kind = world.and_then(|wd| wd.actors.weapons.get(&w)).and_then(|w| w.anim_type.as_deref()).and_then(AnimType::from_name);
    matches!(kind, Some(AnimType::HandToHand | AnimType::Melee1 | AnimType::Melee2))
}

/// A player's leaving, in this world: its puppet and look go, and on the server its
/// stand-in, whose character `characters` keeps as the stand-in has it now (read before it
/// goes). The server's sessions release the rest (`sessions::release`).
#[allow(clippy::too_many_arguments)]
fn leave_world(
    commands: &mut Commands,
    online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters,
    fighters: &mut Fighters,
    actor_world: Option<&ActorWorld>,
    tables: Option<&mut Tables>,
    rt: Option<&mut nvf_play::script::Runtime>,
    sim: Option<&mut nvf_play::sim::SimState>,
    (id, session): (PlayerId, nvf_net::sessions::SessionId),
    is_host: bool,
) {
    if let Some(reference) = online_state.peers.get(&id).map(Peer::reference) {
        fighters.set_puppet(reference, None);
        if let Some(w) = actor_world {
            if let Ok(mut looks) = w.looks.lock() {
                looks.remove(&reference);
            }
        }
    }
    // Its table games (a new player in its slot is at none).
    // (A server's tables go by public id, not this slot: `tables` drops a gone player's.)
    if let Some(t) = tables.filter(|_| !is_host) {
        t.seen.remove(&id);
        t.actions_in.retain(|a| a.0 != id);
    }
    if let Some(p) = online_state.peers.remove(&id) {
        // An online server keeps the leaving player's character as its stand-in has it,
        // read before the stand-in goes (`characters`).
        if is_host {
            let copy = match (p.actor, rt, sim) {
                (Some(a), Some(rt), Some(sim)) => characters::copy_of_stand_in(rt, sim, a),
                _ => None,
            };
            chars.characters.left(session, copy);
        }
        if let Some(e) = p.root {
            commands.entity(e).despawn();
        }
        online_state.strays.extend(p.references());
        if is_host {
            info!("online: {} left", label(id, &p.name));
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn take_events(
    mut commands: Commands,
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, mut sessions: ResMut<crate::online::Sessions>,
    (mut crepl, mut pres, mut fighters): (ResMut<crate::online::ClientReplication>, ResMut<crate::online::ClientPresentation>, ResMut<Fighters>),
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    actor_world: Option<Res<ActorWorld>>,
    mut remote_hits: MessageWriter<RemoteHit>,
    (mut sim, mut script, _quest_lines): (Option<ResMut<nvf_play::sim::SimState>>, Option<ResMut<nvf_play::script::ScriptState>>, Option<ResMut<nvf_play::quest_messages::QuestMessages>>),
    (mut opened, real, mut tables, mut anims_out, mut anims_in): (MessageReader<LockOpened>, Res<Time<Real>>, Option<ResMut<Tables>>, MessageReader<crate::consume_anims::SendAnim>, MessageWriter<crate::consume_anims::PeerAnim>),
    (joined, creator, combat): (Option<Res<nvf_play::save::JoinedServer>>, Option<Res<nvf_play::creator::CreatorData>>, Option<Res<nvf_play::combat::Combat>>),
    (mut phys, parts, loc, mut zones, mut fires, mut scripts): (Option<ResMut<nvf_play::phys::PhysState>>, Option<Res<nvf_play::hitvol::ActorParts>>, Option<Res<Location>>, ResMut<zones::Zones>, ResMut<campfires::Shared>, Option<NonSendMut<server::scripting::Scripts>>),
) {
    let crepl = &mut *crepl;
    let pres = &mut *pres;
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    let now = time.elapsed_secs();
    let online_state = &mut *online_state;
    // Held here for the frame's events (put back below): a session's end is released in
    // the middle of them, with the rest of the state (`sessions::release`).
    let Some(held_link) = online_state.link.take() else {
        opened.clear();
        anims_out.clear();
        return;
    };
    let link = &held_link;
    // This player's item animations go to everyone (consume_anims.rs).
    for a in anims_out.read() {
        link.send_anim(a.0.clone());
    }
    // What this player unlocked goes to everyone (module notes).
    for o in opened.read() {
        info!("online: this player {} {:#010X}: everyone's is unlocked", o.how.word(), o.reference);
        link.send_unlock(o.reference, o.how == OpenedBy::Hacked);
    }
    let mut rt = script.as_deref_mut().and_then(|s| s.rt.as_mut());
    let is_host = link.is_host();
    // A player hears nothing of the other players joining, leaving, losing connection or
    // coming back (owner, 2026-12-01); the server logs them.
    let mut notes: Vec<String> = Vec::new();
    let mut refused = false;
    // Players whose lanes ran over past what a fresh state mends (online-server.md
    // §26.52): sent away once the link is back, with the reason; their characters are kept.
    let mut overflowed: Vec<(u8, String)> = Vec::new();
    // An online server takes no action from a player not logged in (`gate`).
    // (The link hosts only on a server, `start_hosting`: `is_host` is the server's.)
    let gated = is_host;
    let wall = std::time::Instant::now();
    if gated {
        // What each system keeps of a player is released when its session closes
        // (`sessions::release`), not by who is here now.
        let spent = std::mem::take(&mut chars.characters.spent_in);
        vet.hits.spent(spent, now);
        sessions.gate.log_guard(link.guard_counts(), wall);
        gate::let_in(link, &mut sessions);
        if let (None, Some(rt), Some(sim)) = (srepl.passages.as_ref(), rt.as_deref(), sim.as_deref()) {
            srepl.passages = Some(passages::Passages::read(sim.refs, rt.game.data));
        }
    }
    let any_move = gated && nvf_play::online_aid("NVF_SERVER_TEST_ANY_MOVE").is_some();
    for e in link.events() {
        // On the server every event is a session's first (`sessions`): a joining opens one,
        // a leaving closes it (its share released below, before the next event), and a
        // message is its slot's live session's, held to that session's phase by the gate.
        let mut closed = None;
        // The session it came from (the server's: the one place a slot is turned into its
        // session, online-server.md §26.56); a player's game: its server.
        let mut from = nvf_net::sessions::SessionId::SERVER;
        if gated {
            match sessions.hear(&e, wall) {
                Heard::NotAPlayers => {}
                Heard::Opened { session, replaced } => {
                    from = session;
                    info!("sessions: {session} opened: connected");
                    if let Some((entry, why)) = replaced {
                        warn!("online: {} is in {}'s slot before its end was heard", session, entry.id);
                        let (rt, sim) = (rt.as_deref_mut(), sim.as_deref_mut());
                        leave_world(&mut commands, online_state, chars, &mut fighters, actor_world.as_deref(), tables.as_deref_mut(), rt, sim, (entry.id.slot().into(), entry.id), true);
                        sessions::release(online_state, vet, srepl, chars, &mut sessions, &mut persist, &entry, &why);
                    }
                }
                Heard::Closed(entry, why) => {
                    from = entry.id;
                    closed = Some((entry, why));
                }
                Heard::Lost(s) | Heard::Back(s) | Heard::From(s) => {
                    let all = &mut *sessions;
                    if !all.gate.admit(&e, s, &all.table, wall) {
                        continue;
                    }
                    from = s;
                }
                Heard::Stale(_) => {
                    sessions.gate.stale(&e, wall);
                    continue;
                }
            }
        }
        match e {
            Event::Welcomed(id) => {
                // A server that started again knows this player no more: it logs in again.
                sessions.accounts.welcomed_again();
                // And asks for its character again (§26.53).
                if !is_host {
                    chars.characters.server_anew();
                }
                online_state.plugin_sync.welcomed();
                // Marked a server's player once its game runs (`nvf_play::save::JoinAsked`).
                if !is_host {
                    commands.insert_resource(nvf_play::save::JoinAsked);
                }
                info!("online: welcomed by the server as player {}", id + 1);
            }
            Event::Refused => {
                notes.push("The server is full".into());
                refused = true;
            }
            Event::Joined { id, name, .. } => {
                let p = online_state.peers.at(id);
                // On the server a player's name is its account's (`accounts`).
                if !name.is_empty() && !is_host {
                    p.name = name;
                }
                if is_host {
                    info!("online: {} joined", label(id, &p.name));
                }
            }
            // The server's own state on a player's game: its flags, never a peer (§26.60).
            Event::State { id: nvf_net::net::NOBODY, state } if !is_host => {
                if online_state.server_more.is_none() {
                    info!("online: the server's first state heard (flags {:#04x})", state.more);
                }
                online_state.server_more = Some(state.more);
            }
            Event::State { id, state } => {
                // A change of place is taken only by a way there (`authority`, §26.6).
                if gated && id != 0 {
                    if chars.characters.place_pending(from) {
                        continue;
                    }
                    let free = any_move || accounts::is_netbot(&sessions, from, link.peer_addr(from.slot()));
                    // A door that leads elsewhere is a way only unlocked here, or with its key
                    // held (`checks`, §26.20).
                    let actor = online_state.peers.stand_in(from);
                    let (k, world) = (&chars.characters, sim.as_deref().map(|s| &s.world));
                    // A house's door is a way for those its owner lets in, whatever its
                    // lock (`housing`, §26.104).
                    // In combat (hurt or struck in the last 10 s) no door is a way (`combat_lock`, §26.223).
                    let fighting = server::combat_lock::fighting(from);
                    let passable = |d: FormId| !fighting && housing::door_rule(d, from).unwrap_or_else(|| world.is_none_or(|w| checks::passable(w, d, |key| characters::held_by(k, actor, w, from, key.0).unwrap_or(0) > 0)));
                    // An admin flying goes where it flies (`authority`, §26.154).
                    let flies = !free && vet.authority.flying(from, roles::fly_speed(&sessions, from).is_some(), now);
                    if flies {
                        vet.authority.fly_place(from, state.place, state.feet, now);
                    }
                    if !free && !flies && !vet.authority.judge_place(srepl.passages.as_ref(), &passable, roles::is_admin(&sessions, from), from, state.place, state.feet, now) {
                        if fighting {
                            debug!("combat lock: {from}'s change of place refused while in combat (a door is no way there)");
                        }
                        continue;
                    }
                    // Its first state where it was sent, once let in: it plays (`sessions`).
                    if sessions.playing(from) {
                        info!("sessions: {from} is in the world: playing");
                    }
                    // The server's watch over its sneaking, attacks and reloads (`hits`, §26.37).
                    vet.hits.observe(from, &state, now);
                }
                let p = online_state.peers.at(id);
                p.samples.push_back((now, state));
                while p.samples.len() > 16 {
                    p.samples.pop_front();
                }
            }
            Event::Lost(id) => {
                let p = online_state.peers.at(id);
                p.lost = true;
                if is_host {
                    info!("online: {} lost connection, waiting for them", label(id, &p.name));
                }
            }
            Event::Back(id) => {
                let p = online_state.peers.at(id);
                p.lost = false;
                if is_host {
                    info!("online: {} reconnected", label(id, &p.name));
                }
            }
            Event::Named { id: nvf_net::net::NOBODY, name } if !is_host => {
                online_state.server_name = name;
            }
            Event::Named { id, name } => {
                info!("online: player {} is {name}", id + 1);
                // The server's word: its account's name (online-server.md §26.10).
                online_state.peers.at(id).name = name;
            }
            Event::Look { id, look } => {
                // The name in a look is the player's own word: not what it is called by.
                let Some((look, _, head)) = decode_look(&look) else {
                    warn!("online: {} sent a look this game cannot read", label(id, &online_state.peers.get(&id).map_or(String::new(), |p| p.name.clone())));
                    continue;
                };
                let reference = online_state.peers.at(id).reference();
                if let Some(w) = actor_world.as_deref() {
                    if let Ok(mut looks) = w.looks.lock() {
                        match &look {
                            Some(l) => {
                                // Another player's face is no younger than an adult either
                                // (an older version's, queue item 110).
                                let mut a = nvf_play::creator::actor_look(l);
                                if let Some(was) = creator.as_deref().and_then(|c| c.0.adult(&mut a)) {
                                    info!("online: player {}'s look read {was:.0} years: drawn at {}", id + 1, fnv_actor::creator::MIN_AGE);
                                }
                                looks.insert(reference, a)
                            }
                            None => looks.remove(&reference),
                        };
                    }
                }
                let p = online_state.peers.at(id);
                if p.head != head {
                    info!("online: {} shows on the map as {}", label(id, &p.name), if head.is_empty() { "the plain Vault Boy" } else { head.as_str() });
                    p.head = head;
                }
                // The link sends the look again now and then: drawn again only when it changed.
                if p.look.as_ref() != Some(&look) {
                    info!("online: {} looks {}", label(id, &p.name), look.as_ref().map_or("as the player record does".to_string(), |l| format!("race {}, {}", l.race, if l.female { "female" } else { "male" })));
                    p.look = Some(look);
                    p.undraw();
                    p.failed = false;
                }
            }
            Event::Left(id) => {
                let (rt, sim) = (rt.as_deref_mut(), sim.as_deref_mut());
                leave_world(&mut commands, online_state, chars, &mut fighters, actor_world.as_deref(), tables.as_deref_mut(), rt, sim, (id, from), is_host);
                // The one way a session's share is let go (`sessions`).
                if let Some((entry, why)) = closed.take() {
                    sessions::release(online_state, vet, srepl, chars, &mut sessions, &mut persist, &entry, &why);
                }
            }
            Event::HostLost => {
                crepl.host_lost = true;
                notes.push("Lost the server: reconnecting".into());
            }
            // The server starts again (§26.51): wait for it, as for one lost, with no box;
            // only GRACE without it ends the game (`HostGone`).
            Event::HostRestarting => {
                crepl.host_lost = true;
                info!("online: the server is starting again: waiting for it (up to {} s)", nvf_net::net::GRACE.as_secs());
                notes.push(fnv_util::words::tr("The server is restarting: waiting for it to come back").into());
            }
            Event::HostBack => {
                crepl.host_lost = false;
                notes.push("Reconnected to the server".into());
            }
            Event::HostKey { addr, key } => {
                let fp = nvf_net::secure::fingerprint(&key);
                if keys::known(addr).is_none() {
                    keys::keep(addr, &key);
                    info!("online: the host at {addr} is {fp} (first join: kept)");
                } else {
                    info!("online: the link with the host at {addr} is encrypted ({fp}, as kept)");
                }
            }
            Event::HostKeyChanged { addr, pinned, heard } if online_state.key_refused.insert(addr) => {
                error!("online: the host at {addr} has another key ({}) than when this game joined it ({}): not joined. If the host was set up again, remove its line from {}", nvf_net::secure::fingerprint(&heard), nvf_net::secure::fingerprint(&pinned), keys::KNOWN_FILE);
                notes.push("The host's key has changed: not joined (see the log)".into());
            }
            Event::HostKeyChanged { .. } => {}
            Event::HostGone => {
                // Never welcomed: the server never answered this build's packets, so it is
                // off, out of reach, or of another build (a build of another protocol, or
                // of the magic before online stage 9, drops them unanswered, §26.58).
                let never = online_state.link.as_ref().is_some_and(|l| l.id().is_none());
                online_state.ended = true;
                if never {
                    warn!("online: the server never answered: it is off, out of reach, or runs another build (this one speaks protocol {})", nvf_net::net::VERSION);
                    notes.push("The server did not answer: it is off, out of reach, or runs another version".into());
                } else {
                    notes.push("The server has stopped".into());
                }
            }
            Event::Npcs(list) => {
                for n in list {
                    let track = crepl.npcs.entry(n.reference).or_default();
                    // A state after a pause in the host's (more than three rounds) that
                    // puts it far on: where a guest's copy is then put at once
                    // ([`NpcTrack::pose`]), to tell what the host did meanwhile.
                    if let Some(&(last, was)) = track.samples.back() {
                        let far = (0..3).map(|k| (n.feet[k] - was.feet[k]).powi(2)).sum::<f32>().sqrt();
                        if now - last > NPC_GAP && far > NPC_JUMP {
                            info!("online: {:08X} heard again after {:.2} s, {far:.0} units from its last state", n.reference, now - last);
                        } else if far > NPC_JUMP && far > NPC_JUMP_SPEED / 2.0 * (now - last).max(1e-3) {
                            // On time but far on: what the host drew it doing (item 187 (a):
                            // the Dead Horses put 153-160 units on a guest, no pause heard).
                            info!("online: {:08X} heard {far:.0} units on from its last state in {:.2} s", n.reference, now - last);
                        }
                    }
                    track.heard(now, n);
                    if traced(n.reference) {
                        let at = track.samples.back().map_or(now, |(at, _)| *at);
                        info!("online trace: {:08X} heard at {now:.3} as {at:.3}: ({:.0}, {:.0}, {:.0}) flags {}", n.reference, n.feet[0], n.feet[1], n.feet[2], n.flags);
                    }
                }
            }
            // A guest's, as its actor's in this world (module notes).
            Event::Hit { id, hit } if is_host => match decode_hit_on(&hit) {
                Some((mut h, player)) => {
                    let by = online_state.peers.slot(id).and_then(|p| p.actor).unwrap_or(FormId::PLAYER_REF);
                    // A guest draws the other players as puppets of its own and names one it
                    // hits by its public id (§26.57): here it is that player's actor [playtest
                    // 119 item 158: a guest's shots hurt no other player, friendly fire on].
                    // One gone (a new player may have its slot) is hit by nobody.
                    if let Some(pid) = player {
                        // A game hosted by a player (not a server) gives no public ids of its
                        // own: its players are named by their slots, its own player is 0.
                        let target = if !server() {
                            match u8::try_from(pid) {
                                Ok(0) => Some(FormId::PLAYER_REF),
                                Ok(slot) if slot != id => online_state.peers.slot(slot).and_then(|p| p.actor),
                                _ => None,
                            }
                        } else {
                            sessions.by_public(pid).filter(|s| *s != from).and_then(|s| online_state.peers.stand_in(s))
                        };
                        match target {
                            Some(t) => h.target = t,
                            None => {
                                info!("online: player {}'s hit on player #{pid} dropped: no such player here", id + 1);
                                continue;
                            }
                        }
                    } else if is_puppet(h.target.0) {
                        info!("online: player {}'s hit on puppet {} dropped: a puppet is its own screen's", id + 1, h.target);
                        continue;
                    }
                    // Friendly Fire off (item 122): a guest's hit on the host or on another
                    // player hurts nobody.
                    // An online server checks the hit first (`authority`): its weapon, damage,
                    // reach and rate.
                    let mut by_rules = false;
                    // On an online server, the operations' path (`server::ops::Act`, §26.45):
                    // its session, the checks below, then applied; the numbers are the rules'.
                    let act = if server() {
                        match persist.ops.begin(sessions.current(id), "hit") {
                            Ok(a) => Some(a),
                            Err(why) => {
                                info!("online: player {}'s hit dropped: {why}", id + 1);
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    let refuse = |ops: &mut server::ops::Ops| {
                        if let Some(a) = act {
                            ops.refuse(a);
                        }
                    };
                    if let Some(session) = act.map(|a| a.session) {
                        let shown = online_state.peers.slot(id).and_then(|p| p.samples.back()).map_or(0, |&(_, s)| s.weapon);
                        // Where the target stood over the last moments (lag compensation):
                        // a player's from its states, an NPC's as the server noted it.
                        let past: Vec<[f32; 3]> = match online_state.peers.values().find(|p| p.actor == Some(h.target)) {
                            Some(p) => p.samples.iter().filter(|(t, _)| now - t <= authority::LAG_BACK).map(|(_, s)| s.feet).collect(),
                            None => vet.authority.past(h.target.0, now),
                        };
                        if let (Some(c), Some(sim)) = (combat.as_deref(), sim.as_deref()) {
                            if !vet.authority.check_hit(c, &sim.world, session, by, shown, &h, &past, now) {
                                refuse(&mut persist.ops);
                                continue;
                            }
                        }
                        // Then by its own rules (`hits`, §26.21): the target in sight, the
                        // ammunition paid, the damage the game's rules give its character.
                        // The server's own netbots are let be.
                        if !accounts::is_netbot(&sessions, session, link.peer_addr(id)) {
                            if let (Some(c), Some(sim), Some(rt)) = (combat.as_deref(), sim.as_deref_mut(), rt.as_deref_mut()) {
                                let history: Vec<(f32, PlayerState)> = online_state.peers.slot(id).map(|p| p.samples.iter().copied().collect()).unwrap_or_default();
                                let space = match (phys.as_deref(), loc.as_deref(), vet.authority.last(session)) {
                                    (Some(phys), Some(loc), Some((place, _))) => space_for(phys, place_of(loc), place),
                                    _ => None,
                                };
                                match hits::judge(&mut vet.hits, &mut chars.characters, c, sim, rt, phys.as_deref_mut(), parts.as_deref(), space, (session, by, &history), &mut h, &past, now) {
                                    Ok(()) => by_rules = true,
                                    Err((kind, why)) => {
                                        let who = chars.characters.name_of(session);
                                        vet.hits.refuse(chars.characters.store(), session, &who, kind, &why, now);
                                        refuse(&mut persist.ops);
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    let on_player = h.target == FormId::PLAYER_REF || online_state.peers.values().any(|p| p.actor == Some(h.target));
                    if on_player && !online_state.friendly_fire {
                        info!("online: player {}'s hit on player {} dropped: friendly fire is off", id + 1, h.target);
                        refuse(&mut persist.ops);
                        continue;
                    }
                    // No player hurts another in a safe zone (`zones`).
                    if let (true, true, Some(sim)) = (on_player, server(), sim.as_deref()) {
                        if zones.zone_of_hit(&sim.world, by, h.target, now).is_some() {
                            refuse(&mut persist.ops);
                            continue;
                        }
                    }
                    // The scripts' `can_damage` hook on a player's hit on a player (§26.63):
                    // refused. Its `damage` hook is asked after the server's armour step on
                    // the stand-in (`stand_ins`, §26.75).
                    if let (true, Some(attacker), Some(sc)) = (on_player, act.map(|a| a.session), scripts.as_deref_mut().filter(|s| s.hooks("can_damage"))) {
                        if let Some(victim) = online_state.peers.stand_ins(&sessions).into_iter().find(|(_, (a, _))| *a == Some(h.target)).map(|(s, _)| s) {
                            let (aw, vw) = (server::scripting::who(online_state, &sessions, attacker), server::scripting::who(online_state, &sessions, victim));
                            if let Some(nvf_lua::Answer::Allow(Err(why))) = sc.hook(&nvf_lua::Hook::CanDamage { attacker: aw.clone(), victim: vw.clone() }) {
                                info!("online: {}'s hit on {} refused by a script: {why}", aw.name, vw.name);
                                refuse(&mut persist.ops);
                                continue;
                            }
                        }
                    }
                    info!("online: player {} ({by}) hit {} for {:.1}", id + 1, h.target, h.dealt);
                    remote_hits.write(RemoteHit { by, hit: h, by_rules });
                    if let Some(a) = act {
                        persist.ops.done(a);
                    }
                }
                None => warn!("online: player {} sent a hit this game cannot read", id + 1),
            },
            // One of the host's actors hit this player there.
            Event::Lines(lines) => pres.host_lines = Some((now, lines)),
            Event::Presence { list: net::LIST_ENABLED, serial, page, pages, refs } => crepl.presence.hear(serial, page, pages, refs),
            Event::Presence { list: net::LIST_OPEN, serial, page, pages, refs } => crepl.doors_heard.hear(serial, page, pages, refs),
            Event::Presence { list: net::LIST_CAMPFIRE, pages, refs, .. } => fires.hear(pages, refs),
            Event::Presence { .. } => {}
            Event::Wear(npcs) => crepl.wear_heard.extend(npcs),
            Event::Campfire { id, reference } => {
                if let Some(s) = sessions.session(id) {
                    fires.asked.push((s, reference));
                }
            }
            Event::Door { reference, open, .. } => online_state.doors_in.push((from, reference, open)),
            Event::Clock(c) => {
                // Not before this game is marked the server's player.
                if let Some(sim) = sim.as_deref_mut().filter(|_| joined.is_some()) {
                    // The server's clock runs at its own TimeScale for everyone, and nobody
                    // waits there (online-server.md §11): this game's runs at it, and a jump
                    // (this player's fast travel) passes no hours.
                    if c.scale > 0.0 && sim.world.time_scale().is_some_and(|s| (s as f32 - c.scale).abs() > 1e-3) && sim.world.set_time_scale(c.scale).is_ok() {
                        info!("online: the server's TimeScale is {}: this game's clock runs at it", c.scale);
                    }
                    take_clock(&mut sim.world, c);
                }
            }
            Event::Unlocked { id, reference, terminal } => {
                if let (Some(rt), Some(sim)) = (rt.as_deref_mut(), sim.as_deref_mut()) {
                    // The server checks it first, and passes on only what it takes and was
                    // still locked here (`checks`, §26.20: a message comes in copies); the
                    // link passes no player's unlock on itself.
                    let mut pass_on = None;
                    if gated {
                        let actor = online_state.peers.slot(id).and_then(|p| p.actor);
                        let who = label(id.into(), &online_state.peers.slot(id).map_or(String::new(), |p| p.name.clone()));
                        match checks::unlock(&chars.characters, actor, sim, rt, from, FormId(reference), terminal) {
                            Err(why) => {
                                let what = format!("{} {reference:#010X}{}: {why}", sim.ref_name(None, reference).unwrap_or("?"), if terminal { " (a terminal)" } else { "" });
                                if let Some(s) = sessions.session(id) {
                                    vet.checks.refuse(chars.characters.store(), &who, s, "unlock", &what, now);
                                }
                                srepl.stream.resend(from, reference);
                                continue;
                            }
                            Ok(how) => {
                                pass_on = Some(how);
                                if !terminal && how == "picked" {
                                    chars.characters.crime(from, characters::Crime::Lock(FormId(reference)));
                                }
                            }
                        }
                    }
                    if unlock(sim, &mut rt.game, FormId(reference), terminal) {
                        if pass_on.is_some() {
                            link.send_unlock(reference, terminal);
                        }
                        info!("online: {} unlocked {reference:#010X}{}{}", label(id.into(), &online_state.peers.slot(id).map_or(String::new(), |p| p.name.clone())), if terminal { " (a terminal)" } else { "" }, pass_on.map_or(String::new(), |h| format!(", checked: {h}")));
                    }
                }
            }
            Event::Table { id: from, table, game, blob } => {
                let Some(t) = tables.as_deref_mut() else { continue };
                // A server hears a table's message from its sender's slot; the tables name
                // every player by its public id (§26.57), as the players' games do and as
                // the server's own answers must (§26.181): the id of the session live there.
                let id = if link.is_host() {
                    match u8::try_from(from).ok().and_then(|slot| sessions.session(slot)).and_then(|s| sessions.public(s)) {
                        Some(public) => public,
                        None => continue,
                    }
                } else {
                    from
                };
                if game & net::TABLE_ACTION != 0 {
                    t.actions_in.push((id, table, game & !net::TABLE_ACTION, blob));
                } else if game == net::TABLE_LEFT {
                    t.seen.remove(&id);
                } else {
                    let new = t.seen.get(&id).is_none_or(|v| v.1 != game);
                    t.seen.insert(id, (table, game, blob, real.elapsed_secs()));
                    if new {
                        info!("online: {} is at {} ({table:#010X})", label(from, &online_state.peers.get(&from).map_or(String::new(), |p| p.name.clone())), nvf_play::online::minigames::tables::game::word(game));
                    }
                }
            }
            Event::Anim { id, cue } => {
                let Some(reference) = online_state.peers.get(&id).map(Peer::reference) else { continue };
                anims_in.write(crate::consume_anims::PeerAnim { reference, cue });
            }
            // For `progress` (crate::online::progress).
            // A character's messages go straight to `characters`' queue (stage 5): the
            // server keeps them in this frame's commit phase, before `progress` runs.
            Event::Progress { what, .. } if for_characters(&what) => chars.characters.heard.push((from, what)),
            Event::Progress { what, .. } => online_state.progress_in.push((from, what)),
            // For `predict` (§18.2).
            Event::Inputs { first, frames, .. } => online_state.predict.heard(from, first, frames),
            Event::MoveAck(ack) => online_state.predict.acks.push(ack),
            // A stream that stopped while its peer was still heard (online-server.md §26.50):
            // the link starts it again (its RelReset follows), here only told.
            Event::Stalled { id } => warn!("online: the reliable stream with {} stopped while it was still heard: started again", if id == 0 { "the server".to_string() } else { label(id.into(), &online_state.peers.slot(id).map(|p| p.name.clone()).unwrap_or_default()) }),
            // A lane that ran over its limit (online-server.md §26.52): the link has sent the
            // state afresh or dropped the item; a player to be sent away is kicked below.
            Event::Overflow { id, lane, items, bytes, action } => {
                let who = if id == 0 { "the server".to_string() } else { label(id.into(), &online_state.peers.slot(id).map(|p| p.name.clone()).unwrap_or_default()) };
                warn!("online: the {} queue to {who} ran over ({items} items, {} KB): {}", lane.name(), bytes / 1024, action.name());
                if action == net::Overflow::Closing && is_host {
                    overflowed.push((id, format!("its connection carries too little: its {} queue did not drain", lane.name())));
                }
            }
            Event::QueueHigh { id, lane, items, bytes } => {
                let who = if id == 0 { "the server".to_string() } else { label(id.into(), &online_state.peers.slot(id).map(|p| p.name.clone()).unwrap_or_default()) };
                warn!("online: the {} queue to {who} is near its limit ({items} items, {} KB)", lane.name(), bytes / 1024);
            }
            // For `replication::replicate`.
            e @ (Event::Reliable { .. } | Event::RelReset { .. } | Event::Actors { .. }) => {
                // A player's stream started anew is told the rules at once (§26.2).
                if let (true, Event::RelReset { id }) = (is_host, &e) {
                    replication::tell_rules(link, *id, online_state.friendly_fire, online_state.unlocked);
                    // And its Hardcore mode and godmode again (`standing`).
                    if let Some(s) = sessions.session(*id) {
                        chars.standing_sent.remove(&s);
                        // And its plugins (`plugin_sync`).
                        online_state.plugin_sync.stream_reset(s);
                        // And the rest it was told (`server::retell`).
                        online_state.restarted.push(s);
                    }
                }
                online_state.repl.inbox.push((from, e))
            }
            Event::Hit { hit, .. } => match decode_hurt(&hit) {
                Some((by, h)) => {
                    if h.location == nvf_play::combat::EFFECT_LOCATION {
                        debug!("online: a hit effect took {:.1} off this player in the host's world", h.dealt);
                    } else {
                        info!("online: {} hit this player for {:.1} in the host's world", by.map_or("something".to_string(), |b| b.to_string()), h.dealt);
                        // Hurt: in combat for 10 s, no doors to other places
                        // (`nvf_play::online::combat_lock`, §26.223). Not on a god: the
                        // server still tells its hits, but holds no combat for it.
                        if h.dealt > 0.0 && !nvf_play::combat::god_mode() {
                            nvf_play::online::combat_lock::engaged("hurt");
                        }
                    }
                    if h.taken {
                        chars.characters.health_excuse(h.dealt);
                    }
                    remote_hits.write(RemoteHit { by: by.unwrap_or(FormId(0)), hit: RelayedHit { target: FormId::PLAYER_REF, ..h }, by_rules: false });
                }
                None => warn!("online: the host sent a hit this game cannot read"),
            },
        }
    }
    // The link sends what is meant for one player only to the session the server knows
    // (`nvf_net::net::Session::set_sessions`).
    if gated {
        link.set_sessions(sessions.view());
    }
    online_state.link = Some(held_link);
    for (id, why) in overflowed {
        if let Some(s) = sessions.session(id) {
            sessions::kick(online_state, &mut sessions, s, &why);
        } else if let Some(l) = online_state.link.as_mut() {
            l.kick(id);
        }
    }
    for n in notes {
        info!("online: {n}");
        if let Some(c) = corner.as_mut() {
            c.push(n.into());
        }
    }
    if refused {
        online_state.link = None;
        online_state.left_lobby = true;
        online_state.joining = Joining::Failed("The server is full.".into());
    }
}

/// Draw each other player where the link last put it, in this game's space only.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw(
    mut commands: Commands,
    (time, srepl): (Res<Time>, Res<crate::online::ServerReplication>),
    mut online_state: ResMut<OnlineState>,
    loc: Option<Res<Location>>,
    actor_world: Option<Res<ActorWorld>>,
    mut ahead: ResMut<crate::readahead::ReadAhead>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    mut parts: ResMut<ActorParts>,
    mut models: ModelCtx,
    root: Query<Entity, With<WorldRoot>>,
    roots: Query<(Entity, &RefVisual, &ChildOf)>,
    mut actors: Query<(&mut Transform, Option<&mut Locomotion>), Without<crate::furniture::OnFurniture>>,
    mut holds: Query<&mut WeaponHold>,
    dressed: Query<Dressed>,
    (mut fighters, mut attacks, main_menu, mut shots): (ResMut<Fighters>, MessageWriter<PlayAttack>, Option<Res<nvf_play::main_menu::MainMenu>>, MessageWriter<PuppetShot>),
    (sfx, listener, mut sounds, lying, seats, arm): (Option<Res<Sfx>>, Option<Res<Player>>, MessageWriter<PlaySound>, Query<(), Or<(With<Dying>, With<crate::ragdoll::Corpse>)>>, Query<(Has<crate::furniture::SitOn>, Has<crate::furniture::OnFurniture>, Has<crate::furniture::GetUp>)>, Option<Res<nvf_play::online::minigames::armwrestle::ArmBodies>>),
) {
    let (Ok(world_root), Some(loc)) = (root.single(), loc) else { return };
    if at_main_menu(main_menu.as_deref()) {
        return;
    }
    let now = time.elapsed_secs();
    // Bodies to take away: of players who left, of players drawn anew, and (once a
    // second) any body of a player that is not its puppet: a stray left behind.
    let sweep = now - online_state.swept_at >= SWEEP_EVERY;
    if sweep {
        online_state.swept_at = now;
    }
    let mut keep: HashMap<u32, Option<Entity>> = online_state.strays.drain(..).map(|r| (r, None)).collect();
    for p in online_state.peers.values_mut() {
        if std::mem::take(&mut p.purge) {
            keep.extend(p.references().map(|r| (r, None)));
        } else if sweep && p.root.is_some() {
            keep.extend(p.references().map(|r| (r, p.root)));
        }
    }
    // Bodies despawned this frame are still in the queries until its end: never taken
    // for a puppet's body again (a body found for one frame, then lost, is drawn anew:
    // a puppet spawned again every frame, never dressed or animated).
    let mut gone = despawn_bodies(&mut commands, &roots, world_root, &keep);
    let here = place_of(&loc);
    let dt = time.delta_secs().min(0.1);
    let mut stats = crate::actors::ActorStats::default();
    let base = online_state.base;
    // An online server draws its players' interiors beside its own place (P8,
    // `world::Streamer::extra_interiors`): the players there have their bodies there too.
    let held: Vec<Place> = if server() { srepl.areas.last.iter().map(|(_, pl, _)| *pl).filter(|pl| *pl != here).collect() } else { Vec::new() };
    for (&id, p) in online_state.peers.iter_mut() {
        if p.failed {
            continue;
        }
        let Some((place, feet, yaw, moving)) = p.pose(now - DELAY) else { continue };
        let Some(&(_, newest)) = p.samples.back() else { continue };
        // Up again after being down: its body was a ragdoll. And whatever the reason, a
        // player who is up is never drawn lying (a body that missed getting up); but for
        // a player knocked down in its own game, while it lies ([`knockdown_falls`]).
        let lies = p.root.is_some_and(|e| lying.contains(e));
        // Getting up after a knockdown ([`revive`]): its body plays the clip where it lay.
        if p.rising.is_some() && p.root.is_some() && !p.redraw {
            continue;
        }
        if std::mem::take(&mut p.redraw) || (lies && !newest.has(flag::DOWN) && p.fell_at.is_none()) {
            if lies {
                info!("online: {} is up: drawn standing", label(id, &p.name));
            }
            p.undraw();
        }
        // The world's entities go with the space they belong to: after a trip (here or
        // there), or once its entity is gone, the puppet is spawned again.
        if p.root.is_some_and(|e| roots.get(e).is_err()) {
            p.root = None;
            p.undraw();
        } else if p.drawn_in.is_some_and(|d| d != place || (d != here && !held.contains(&d))) {
            p.undraw();
        }
        // A player this game no longer hears (P4, gone out of hearing) has no body.
        let in_hearing = server() || p.heard(now);
        let visible = (place == here || held.contains(&place)) && in_hearing;
        // Not here: no body of it here either (one spawned but not yet found as its root
        // would stay frozen where it was).
        if !visible && (p.spawned || p.root.is_some()) {
            p.undraw();
        }
        // Taken away now, before it is spawned again below.
        if std::mem::take(&mut p.purge) {
            gone.extend(despawn_bodies(&mut commands, &roots, world_root, &p.references().map(|r| (r, None)).collect()));
        }
        if p.root.is_some_and(|e| gone.contains(&e)) {
            p.root = None;
        }
        let reference = p.reference();
        let base = if p.look.is_some() { PLAYER_BASE } else { base };
        let who = Who { reference, base, creature: false, scale: 1.0, strafe: true, air: newest.has(flag::AIR), jumped: false, at_once: false };
        let sim_world = sim.as_deref().map(|s| &s.world);
        if let Err(e) = show_actor(&mut commands, world_root, visible, actor_world.as_deref(), sim_world, &mut ahead, &mut stats, &mut parts, &mut models, &roots, &gone, &mut actors, who, (&mut p.spawned, &mut p.root), (feet, yaw), moving, dt) {
            warn!("online: {} cannot be drawn as {base:#010X}: {e}", label(id, &p.name));
            p.failed = true;
        }
        if p.root.is_some_and(|e| gone.contains(&e)) {
            p.root = None;
        }
        if visible && p.spawned {
            p.drawn_in = Some(place);
        }
        let Some(e) = p.root.filter(|_| visible) else {
            fighters.set_puppet(reference, None);
            continue;
        };
        // The furniture holding the player: its puppet gets on, sits or lies there, and
        // gets off, as an NPC does (`crate::furniture`; queue 2026-11-07 item 58: players
        // were seen standing on beds, chairs and couches). Meanwhile the furniture, not
        // the network, places the body (`actors` leaves it out).
        if let Ok((sitting, on, leaving)) = seats.get(e) {
            // At the arm wrestling table: this game's stool of its side, its game's own
            // stool numbered apart (`nvf_play::online::minigames::armwrestle::ArmBodies`).
            match arm.as_deref().map_or(newest.furniture, |a| a.player_furniture(id, newest.furniture)) {
                0 if on && !leaving => {
                    commands.entity(e).insert(crate::furniture::GetUp);
                    info!("online: {} gets off its furniture", label(id, &p.name));
                }
                f if f != 0 && !sitting && !on => {
                    commands.entity(e).insert(crate::furniture::SitOn { furniture: f, stay: None, at_once: false });
                    info!("online: {} uses furniture {f:#010X}", label(id, &p.name));
                }
                _ => {}
            }
        }
        if let Some(weapon) = act(&mut commands, e, reference, p, newest, actor_world.as_deref(), &mut actors, &mut holds, &dressed, &mut fighters, &mut attacks) {
            shots.write(PuppetShot { shooter: FormId(reference), weapon });
            if let Some(s) = shot_sound(sfx.as_deref(), listener.as_deref(), weapon, feet) {
                debug!("online: {} fires {weapon}: sound {}", label(id, &p.name), s.sound);
                sounds.write(s);
            }
        }
    }
}

/// The health a hit effect on a stand-in takes before it is told to the player's game
/// (§26.73) [design].
const EFFECT_DRAIN_STEP: f32 = 1.0;

/// The host: each other player as an actor of this world (module notes), made when it
/// is first seen, put where it is each frame, and enabled only while it is here, in
/// touch and alive; the actors of players who left, or of a game no longer hosted, are
/// deleted. The hits this world's actors land on them go to their games.
#[allow(clippy::too_many_arguments)]
fn stand_ins(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>, sessions: Res<crate::online::Sessions>,
    loc: Option<Res<Location>>,
    actor_world: Option<Res<ActorWorld>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    (mut stats, main_menu, _data_state): (ResMut<CombatStats>, Option<Res<nvf_play::main_menu::MainMenu>>, Option<Res<nvf_play::pipboy::data::DataState>>),
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    mut drained: Local<HashMap<(FormId, FormId), f32>>,
    (mut scripts, play, mut zones): (Option<NonSendMut<server::scripting::Scripts>>, Option<Res<nvf_play::PlayWorld>>, ResMut<zones::Zones>),
) {
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    // An online server takes the armour step of a hit on a player's stand-in itself, by
    // the stand-in's worn armour (its inventory is the server's), and the stand-in's health
    // is the truth: the player's game takes the damage as it is (stage 2, `holdings`).
    if server() {
        if let (Some(c), Some(sim)) = (combat.as_deref(), sim.as_deref_mut()) {
            let mut hits = std::mem::take(&mut stats.online_hits);
            for (by, h) in hits.iter_mut().filter(|(_, h)| !h.taken) {
                // What the hit wears the armour by: its damage before armour (a far fight's,
                // with no armour step, its whole damage), as the game's own hits (§26.38).
                let raw = h.armour.map_or(h.dealt, |a| a.raw).max(0.0);
                let (before, stepped) = (h.dealt, h.armour.is_some());
                h.dealt = nvf_play::combat::armoured_damage(c, script.as_deref_mut(), sim, by.unwrap_or(FormId(0)), h.target, h).max(0.0);
                // The limb's damage goes by the health damage dealt (the game's rule,
                // `Damage::limb_damage`), so it falls with the armour as the health
                // damage does: a player's hit reckoned it on a puppet without armour
                // (§26.39). An NPC's comes about the same.
                if let (true, Some(l)) = (stepped && before > 0.0, h.limb.as_mut()) {
                    let was = l.damage;
                    l.damage *= f64::from(h.dealt / before);
                    if (was - l.damage).abs() > 0.05 {
                        info!("combat: {}'s limb damage on {} through its armour: {was:.1} -> {:.1}", by.map_or_else(|| "something".to_string(), |b| b.to_string()), h.target, l.damage);
                    }
                }
                (h.armour, h.taken) = (Some(fnv_combat::damage::ArmourIn { raw, floor_base: raw, part_mult: 1.0, ..Default::default() }), true);
                // An NPC's or a creature's hit on a player is times the server's
                // `npc-damage`, its limb damage too (§26.36); the player's game takes it
                // as it is sent. Its armour wear stays by the hit's own damage before
                // armour, without the multiplier (owner decision 2026-12-06, §26.39).
                let mult = script.as_deref().and_then(|s| s.rt.as_ref()).map_or(1.0, |rt| rt.game.npc_damage_to(*by, h.target));
                if mult != 1.0 {
                    let before = h.dealt;
                    h.dealt *= mult as f32;
                    if let Some(l) = h.limb.as_mut() {
                        l.damage *= mult;
                    }
                    info!("npc strength: {}'s hit on {} x{mult}: {before:.1} -> {:.1}", by.map_or_else(|| "something".to_string(), |b| b.to_string()), h.target, h.dealt);
                }
                // The scripts' `damage` hook on a player's hit on a player (§26.63): asked
                // with the damage after the target's armour, its answer is what the target
                // takes (§26.75); the limb damage goes with it as with the armour.
                if let Some(sc) = scripts.as_deref_mut().filter(|s| s.hooks("damage")) {
                    let ins = online_state.peers.stand_ins(&sessions);
                    let of = |r: FormId| ins.iter().find(|(_, (a, _))| *a == Some(r)).map(|(s, _)| *s);
                    if let (Some(attacker), Some(victim)) = (by.and_then(of), of(h.target)) {
                        let (aw, vw) = (server::scripting::who(&online_state, &sessions, attacker), server::scripting::who(&online_state, &sessions, victim));
                        if let Some(n) = sc.hook(&nvf_lua::Hook::Damage { attacker: aw.clone(), victim: vw.clone(), amount: f64::from(h.dealt) }).and_then(|a| match a {
                            nvf_lua::Answer::Number(n) if n.is_finite() => Some(n.clamp(0.0, 1.0e6) as f32),
                            _ => None,
                        }) {
                            if n != h.dealt {
                                info!("online: {}'s hit on {}: {:.1} after armour, {n:.1} by a script", aw.name, vw.name, h.dealt);
                                if let Some(l) = h.limb.as_mut() {
                                    l.damage = if h.dealt > 0.0 { l.damage * f64::from(n / h.dealt) } else { 0.0 };
                                }
                                h.dealt = n;
                            }
                        }
                    }
                }
            }
            stats.online_hits = hits;
        }
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    if server() {
        sync_npc_strength(&mut rt.game);
        sync_npc_schedule(&mut rt.game);
    }
    let online_state = &mut *online_state;
    let host = online_state.link.as_ref().is_some_and(|l| l.is_host());
    let kept: HashSet<FormId> = if host { online_state.peers.values().filter_map(|p| p.actor).collect() } else { HashSet::new() };
    for r in rt.game.online_actors.keys().copied().collect::<Vec<_>>() {
        if !kept.contains(&r) {
            let _ = sim.world.set_deleted(r, true);
            rt.game.online_actors.remove(&r);
            rt.game.stand_in_perks.remove(&r);
            rt.game.extra.remove(&r);
            info!("online: {r}, a player's actor, is gone");
        }
    }
    if !host {
        stats.online_hits.clear();
        stats.online_effects.clear();
        return;
    }
    // The hits that wear a player's armour on the server: its stand-in, by the hit's
    // damage before armour (§26.38).
    let mut wears: Vec<(FormId, i32, f32)> = Vec::new();
    if let Some(link) = online_state.link.as_ref() {
        for (by, h) in stats.online_hits.drain(..) {
            let Some((id, _)) = online_state.peers.slots().find(|(_, p)| p.actor == Some(h.target)) else { continue };
            // Friendly Fire off (item 122): a player's hit, or a player's companion's, hurts
            // no other player.
            // Its own mine or charge hurts it all the same (§26.306).
            let own = by == Some(h.target);
            if !online_state.friendly_fire && !own && by.is_some_and(|b| b == FormId::PLAYER_REF || rt.game.is_online_actor(b) || rt.game.is_teammate(b)) {
                info!("online: a hit on player {} by {} dropped: friendly fire is off", id + 1, by.map_or(String::new(), |b| b.to_string()));
                continue;
            }
            // A blast of another player's that went off in the server's own world (a mine, a
            // charge, a car it shot, §26.306) was no hit of its game's, which `take_events`
            // checks: the safe zones and the scripts' `can_damage` hook are asked here.
            if let (true, true, Some(b)) = (server() && !own, h.blast_at.is_some(), by.filter(|b| rt.game.is_online_actor(*b))) {
                if zones.zone_of_hit(&sim.world, b, h.target, time.elapsed_secs()).is_some() {
                    continue;
                }
                if let Some(sc) = scripts.as_deref_mut().filter(|s| s.hooks("can_damage")) {
                    let ins = online_state.peers.stand_ins(&sessions);
                    let of = |r: FormId| ins.iter().find(|(_, (a, _))| *a == Some(r)).map(|(s, _)| *s);
                    if let (Some(attacker), Some(victim)) = (of(b), of(h.target)) {
                        let (aw, vw) = (server::scripting::who(online_state, &sessions, attacker), server::scripting::who(online_state, &sessions, victim));
                        if let Some(nvf_lua::Answer::Allow(Err(why))) = sc.hook(&nvf_lua::Hook::CanDamage { attacker: aw.clone(), victim: vw.clone() }) {
                            info!("online: {}'s blast on {} refused by a script: {why}", aw.name, vw.name);
                            continue;
                        }
                    }
                }
            }
            info!("online: {} hit player {} for {:.1}", by.map_or("something".to_string(), |b| b.to_string()), id + 1, h.dealt);
            // Another player's hit: its player is told what it dealt, for its damage number
            // over the player it hit (`nvf_play::combat_text`, §26.70). The game's hit on a
            // player's stand-in goes this way, not through the game's own hit, so it gives
            // no hit credit of its own.
            if server() {
                let shooter = by.filter(|_| !own).and_then(|b| online_state.peers.slots().find(|(_, p)| p.actor == Some(b)).map(|(to, _)| to));
                let player = sessions.session(id).and_then(|s| chars.characters.public_of(s));
                if let (Some(to), Some(player)) = (shooter, player) {
                    let dealt = h.dealt.max(0.0).round() as u32;
                    // The one who struck is in combat too (`combat_lock`, §26.239).
                    if let Some(s) = sessions.session(to).filter(|s| dealt > 0 && h.taken && !roles::is_god(&sessions, *s)) {
                        server::combat_lock::engaged(s, "struck");
                    }
                    link.send_progress(net::Progress::HitCredit { to, target: h.target.0, weapon: h.weapon.map_or(0, |w| w.0), part: u32::MAX, dealt, critical: h.critical, crippled: false, player });
                }
            }
            if h.taken {
                holdings::hurt_stand_in(&mut rt.game, h.target, h.dealt);
                // Godmode keeps the armour's condition too, as the player's own game does.
                if let Some(a) = h.armour.filter(|_| server() && !sessions.session(id).is_some_and(|s| roles::is_god(&sessions, s))) {
                    wears.push((h.target, h.location, a.raw));
                }
            }
            // A hit that took health: its player is in combat (`combat_lock`, §26.223).
            if server() && h.taken && h.dealt > 0.0 {
                if let Some(s) = sessions.session(id).filter(|s| !roles::is_god(&sessions, *s)) {
                    server::combat_lock::engaged(s, "hurt");
                    // Another player's: who killed it, should it die of it (§26.293).
                    if let Some(foe) = by.filter(|_| !own).and_then(|b| online_state.peers.slots().find(|(_, p)| p.actor == Some(b))).and_then(|(to, _)| sessions.session(to)) {
                        server::combat_lock::struck_by(s, foe);
                    }
                }
            }
            link.send_hit_to(id, encode_hurt(by, &h));
        }
        // The hits' effects (a cazador's poison, a flamer's burning, a weapon's critical
        // effect) go on the stand-in, as on any actor the game hits: its health is the
        // player's (§26.73). Not on a god, nor by a hit friendly fire drops.
        let effects = std::mem::take(&mut stats.online_effects);
        if server() {
            for e in &effects {
                let Some((id, _)) = online_state.peers.slots().find(|(_, p)| p.actor == Some(e.target)) else { continue };
                if !online_state.friendly_fire && e.attacker != Some(e.target) && e.attacker.is_some_and(|b| b == FormId::PLAYER_REF || rt.game.is_online_actor(b) || rt.game.is_teammate(b)) {
                    continue;
                }
                if sessions.session(id).is_some_and(|s| roles::is_god(&sessions, s)) {
                    continue;
                }
                nvf_play::combat::apply_stand_in_effects(rt, sim, &mut stats, e);
            }
            // What those effects took off the stand-ins' health since the last frame goes
            // to their players' games, which take it as it is (`EFFECT_LOCATION`).
            let stand_ins: HashMap<FormId, u8> = online_state.peers.slots().filter_map(|(id, p)| Some((p.actor?, id))).collect();
            let drains = nvf_play::script::with_world(rt, sim, |rt| nvf_play::combat::stand_in_effect_drains(&mut rt.game, &mut stats, |r| stand_ins.contains_key(&r)));
            // Sent a whole point at a time [design: a tick each frame would be a message
            // each frame]; what is left under a point when an effect ends is not sent (the
            // health check, `characters`, mends a larger parting).
            for (target, item, took) in drains {
                let Some(&id) = stand_ins.get(&target) else { continue };
                let due = drained.entry((target, item)).or_default();
                *due += took;
                if *due < EFFECT_DRAIN_STEP {
                    continue;
                }
                let dealt = std::mem::take(due);
                debug!("online: hit effect {} took {dealt:.1} health off player {}", rt.game.data.name(item), id + 1);
                let h = RelayedHit { target, dealt, weapon: Some(item), location: nvf_play::combat::EFFECT_LOCATION, critical: false, limb: None, armour: None, taken: true, blast_at: None };
                link.send_hit_to(id, encode_hurt(None, &h));
            }
            drained.retain(|(t, _), _| stand_ins.contains_key(t));
        }
    }
    if let Some(c) = combat.as_deref() {
        for (target, location, raw) in wears {
            nvf_play::combat::wear_worn_armor(c, sim, &mut stats, target, nvf_play::combat::zone_at(location), raw);
        }
    }
    let Some(loc) = loc.filter(|_| !at_main_menu(main_menu.as_deref())) else { return };
    if let Some(link) = online_state.link.as_ref() {
        if let Ok(c) = sim.world.calendar() {
            link.set_clock(net::ClockView { year: c.year, month: c.month, day: c.day, hour: c.hour, days_passed: c.days_passed, scale: sim.world.time_scale().unwrap_or(0.0) as f32 });
        }
        let players: HashMap<FormId, u8> = online_state.peers.slots().filter_map(|(id, p)| Some((p.actor?, id))).collect();
        link.set_lines(lines_out(&rt.game.speech, |r| players.get(&r).copied()));
        // Who is cloaked, by the server's word: a Stealth Boy's field (Chameleon 1 or
        // more) on the stand-in, put there by the game's rules when its use was told, and
        // gone when the effect ends or the player dies (§26.37). The states passed on say so.
        if server() {
            let cloaked: HashSet<u8> = online_state
                .peers
                .slots()
                .filter(|(_, p)| p.actor.is_some_and(|a| !rt.game.is_dead(a) && fnv_game::functions::actor_value_temporary(&rt.game, a, fnv_game::detection::CHAMELEON) >= 1.0))
                .map(|(id, _)| id)
                .collect();
            if cloaked != chars.cloaked {
                for id in cloaked.symmetric_difference(&chars.cloaked) {
                    let a = online_state.peers.slot(*id).and_then(|p| p.actor);
                    let chameleon = a.map_or(0.0, |a| fnv_game::functions::actor_value_temporary(&rt.game, a, fnv_game::detection::CHAMELEON));
                    info!("stealth: player {} ({}) {} (Chameleon {chameleon:.0} on its stand-in)", id + 1, sessions.session(*id).map(|s| chars.characters.name_of(s)).unwrap_or_default(), if cloaked.contains(id) { "cloaked" } else { "seen again" });
                }
                chars.cloaked = cloaked.clone();
            }
            link.set_cloaked(cloaked);
            // The server's word on each player's state (§26.165, `nvf_net::rules::
            // STATE_FIELDS`): the others see its health as its stand-in has it, and none of
            // the items its state names that the stand-in does not hold (worn, or in hand
            // with its mods and ammunition). The link puts it on each state as it comes;
            // a new item is judged here by the next frame.
            let word: HashMap<u8, nvf_net::rules::ServerWord> = nvf_play::script::with_world(rt, sim, |rt| {
                online_state
                    .peers
                    .slots()
                    .filter_map(|(id, p)| {
                        let (a, s) = (p.actor?, sessions.session(id)?);
                        let (now, full) = rt.game.health_now_and_full(a);
                        let health = (full > 0.0).then(|| (now / full * 100.0).clamp(0.0, 100.0).round() as u8);
                        let denied: Vec<u32> = p
                            .samples
                            .back()
                            .map(|(_, st)| {
                                std::iter::once(st.weapon)
                                    .chain(st.worn().iter().copied())
                                    .filter(|&f| f != 0 && f != characters::FISTS && rt.game.world.forms.item(FormId(f)).is_some_and(|i| !i.non_playable))
                                    .filter(|&f| characters::held_by(&chars.characters, Some(a), &rt.game.world, s, f) == Some(0))
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some((id, nvf_net::rules::ServerWord { health, denied }))
                    })
                    .collect()
            });
            for (id, w) in &word {
                if !w.denied.is_empty() && chars.denied.get(id) != Some(&w.denied) {
                    let list: Vec<String> = w.denied.iter().map(|f| format!("{f:#010X}")).collect();
                    info!("state: player {}'s state names {} its stand-in does not hold: the others do not see it", id + 1, list.join(", "));
                }
            }
            chars.denied = word.iter().filter(|(_, w)| !w.denied.is_empty()).map(|(id, w)| (*id, w.denied.clone())).collect();
            link.set_server_word(word);
            // Whose body stays in the world when its game goes, and for how long
            // (`offline_body`, §26.132): told to the link when it changes.
            let at = time.elapsed_secs();
            let seen: Vec<server::offline_body::Seen> = online_state
                .peers
                .slots()
                .filter_map(|(id, p)| {
                    let (a, e) = (p.actor?, sessions.get(sessions.session(id)?)?);
                    let dead = rt.game.is_dead(a) || chars.life.holds_dead(e.id);
                    let fighting = !dead && (rt.game.awareness.hunted(a) || vet.hits.fought_lately(a, at));
                    // An invisible admin's body does not stay (§26.154): it goes as a dead
                    // one's does, unseen.
                    let dead = dead || roles::is_hidden(&sessions, e.id);
                    Some(server::offline_body::Seen { session: e.id, phase: Some(e.phase), away: e.lost.is_some(), dead, fighting })
                })
                .collect();
            if let Some(bodies) = vet.bodies.round(server::offline_body::settings(), &seen, at, |s| chars.characters.name_of(s)) {
                link.set_bodies(bodies);
            }
        }
        // The host's world's presence, made again when it changed (or now and then: a
        // load makes a new world).
        let now = time.elapsed_secs();
        let serial = sim.world.presence_serial();
        if srepl.presence_made.is_none_or(|(s, at)| s != serial || now - at >= PRESENCE_REMAKE) {
            srepl.presence_made = Some((serial, now));
            // The replication build's change log carries the enabled flags (`replication`).
            let _ = (serial, presence_of);
        }
    }
    let here = place_of(&loc);
    let now = time.elapsed_secs();
    let cell = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.cell);
    let present: Vec<SessionId> = online_state.peers.slots().filter_map(|(id, _)| sessions.session(id)).collect();
    vet.authority.keep(|s| present.contains(&s));
    for (&id, p) in online_state.peers.iter_mut() {
        let (Some((place, feet, yaw, _)), Some(&(heard_at, newest))) = (p.pose(now - DELAY), p.samples.back()) else { continue };
        let r = match p.actor {
            Some(r) => r,
            None => match sim.world.place(FormId(PLAYER_BASE), cell, feet, [0.0, 0.0, yaw], 1) {
                Ok(r) => {
                    rt.game.online_actors.insert(r, p.name.clone());
                    // It wears what its player put on (`World::equipment`: once outfitted, its
                    // equipped items), never the best armour it carries, which is an NPC's
                    // rule: the server's armour step on it went by that (§26.38).
                    if let Ok(s) = sim.world.get(r) {
                        s.outfitted = true;
                    }
                    info!("online: {} is {r} in this world", label(id, &p.name));
                    // Test aid (a server's load test in calm places): its players are
                    // ghosts, which no enemy detects or fights (SetGhost).
                    if server() && nvf_play::online_aid("NVF_SERVER_TEST_UNSEEN").is_some() {
                        rt.game.extra.entry(r).or_default().ghost = true;
                        info!("online: {} is a ghost (NVF_SERVER_TEST_UNSEEN): no enemy detects it", label(id, &p.name));
                    }
                    // Its look and its puppet go under the new reference.
                    if let Some(w) = actor_world.as_deref() {
                        if let Ok(mut looks) = w.looks.lock() {
                            if let Some(l) = looks.remove(&p.puppet_ref()) {
                                looks.insert(r.0, l);
                            }
                        }
                    }
                    p.undraw();
                    p.actor = Some(r);
                    r
                }
                Err(e) => {
                    warn!("online: {} cannot be an actor of this world: {e}", label(id, &p.name));
                    continue;
                }
            },
        };
        // In the guest's own cell, where it is (item 109: a guest away from the host is in
        // the world there, for the AI the host runs in its surroundings, `areas`).
        let own_cell = match place {
            Place::Interior(c) => Some(FormId(c)),
            // Outdoors: the grid cell under its feet (far away in the host's worldspace too).
            // Never the server's start place's cell (online-server.md §20).
            Place::Exterior(w) => sim.world.placed.world_grid.get(&FormId(w)).and_then(|g| g.get(&fnv_world::cell_of(feet[0], feet[1]))).copied().or(if place == here && !server() { cell } else { None }),
        };
        // An online server takes no move faster than a player runs, nor one through a wall
        // of its own collision in the player's area (`authority`, P8): its actor stays
        // where it last was right.
        // A predicting server holds the player where its own run of the player's steps
        // put it (`predict`): no wall in that run's way.
        let held = u8::try_from(id).ok().and_then(|slot| sessions.session(slot)).and_then(|s| predict::held_feet(&online_state.predict, phys.as_deref(), s));
        let feet = held.unwrap_or(feet);
        let walled = server()
            && held.is_none()
            && phys.as_deref_mut().is_some_and(|phys| {
                let space = space_for(phys, here, place);
                match (space, u8::try_from(id).ok().and_then(|slot| sessions.session(slot)).and_then(|s| Some((vet.authority.last(s)?, vet.authority.room(s, now))))) {
                    (Some(space), Some(((was, from), room))) if was == place => authority::through_wall(phys, space, from, feet, room),
                    _ => false,
                }
            });
        // How far above the ground of the server's own collision (`authority`, §26.31).
        let floor = if server() && held.is_none() {
            phys.as_deref_mut().and_then(|phys| space_for(phys, here, place).and_then(|space| authority::floor_below(phys, space, feet)))
        } else {
            None
        };
        // What else holds it (`authority`, §26.262): an edge, someone, its seat.
        let propped = floor.is_some_and(|f| f > authority::GROUND_GAP)
            && phys.as_deref_mut().is_some_and(|phys| space_for(phys, here, place).is_some_and(|space| authority::propped(phys, space, feet, &[r.0, p.reference()], now)));
        let seated = newest.furniture != 0
            && {
                let f = FormId(newest.furniture);
                sim.world.peek(f).map(|s| s.pos).or_else(|| sim.world.placed.get(f).map(|x| x.pos)).is_some_and(|at| (at[0] - feet[0]).hypot(at[1] - feet[1]).hypot(at[2] - feet[2]) <= authority::SEAT_REACH)
            };
        let footing = authority::Footing { floor, propped, seated };
        // Nothing new heard from it: silent, or its game says its player stands still.
        let silent = p.lost || now - heard_at > authority::SILENT;
        let still = newest.more & nvf_net::net::more_flag::STILL != 0;
        // An admin flying (§26.154): every move taken, through walls and up in the air.
        let taken = !server()
            || nvf_play::online_aid("NVF_SERVER_TEST_ANY_MOVE").is_some()
            || u8::try_from(id).ok().and_then(|slot| sessions.session(slot)).is_some_and(|s| {
                if vet.authority.flying(s, roles::fly_speed(&sessions, s).is_some(), now) {
                    vet.authority.fly_move(s, place, feet, now);
                    return true;
                }
                if vet.authority.awaited(s, place, now) {
                    return false;
                }
                // A gate or a ladder within the place (§26.296).
                if let Some(taken) = vet.authority.crossing(s, place, feet, DELAY, now) {
                    return taken;
                }
                if let Some(taken) = (silent || still).then(|| vet.authority.pause(s, place, feet, time.delta_secs(), !silent)).flatten() {
                    return taken;
                }
                vet.authority.check_move(s, place, feet, now, walled, footing)
            });
        if let Ok(s) = sim.world.get(r).map_err(|_| ()).and_then(|s| if taken { Ok(s) } else { Err(()) }) {
            s.pos = feet;
            s.rot = [0.0, 0.0, yaw];
            // A server keeps the cell it had rather than take its start place's (§20).
            s.cell = own_cell.or(if server() { s.cell } else { cell });
            // Where its shots leave from (`hits`, §26.309).
            if let Some(session) = u8::try_from(id).ok().and_then(|slot| sessions.session(slot)).filter(|_| server()) {
                vet.hits.stood(session, place, feet, now);
            }
        }
        let _ = sim.world.set_enabled(r, (place == here || own_cell.is_some()) && !p.lost && !newest.has(flag::DOWN));
        if let Some(n) = rt.game.online_actors.get_mut(&r).filter(|n| **n != p.name && !p.name.is_empty()) {
            n.clone_from(&p.name);
        }
        let x = rt.game.extra.entry(r).or_default();
        x.ai_off = true;
        x.force_sneak = newest.has(flag::SNEAKING);
    }
    // The falls the server saw end (`authority`, §26.31): their damage by the game's
    // rules on the player's stand-in, whether its game tells a hurt or not.
    if server() {
        for (session, height) in vet.authority.falls() {
            let id = session.slot();
            let Some(a) = online_state.peers.slot(id).and_then(|p| p.actor) else { continue };
            let rules = nvf_play::falls::FallRules::from_world(&sim.world);
            let dmg = rules.damage(height) * rt.game.fall_damage_mult(a) as f32;
            let who = chars.characters.name_of(session);
            if dmg <= 0.0 {
                debug!("falls: player {} ({who}) landed from {height:.0} units: no damage", id + 1);
                continue;
            }
            if roles::is_god(&sessions, session) {
                info!("falls: player {} ({who}) landed from {height:.0} units: {dmg:.1} fall damage, none taken (godmode)", id + 1);
                continue;
            }
            let leg = nvf_play::falls::fall_leg((now * 1000.0) as u64 ^ u64::from(id));
            let (health, full, cond, crippled) = nvf_play::script::with_world(rt, sim, |rt| {
                holdings::hurt_stand_in(&mut rt.game, a, dmg);
                let (_, full) = rt.game.health_now_and_full(a);
                let (cond, crippled) = rt.game.damage_limb(a, nvf_play::falls::leg_hit(leg, dmg), full);
                let (health, _) = rt.game.health_now_and_full(a);
                (health, full, cond, crippled)
            });
            chars.characters.fall_credit.insert(session, (dmg, std::time::Instant::now()));
            info!("falls: player {} ({who}) landed from {height:.0} units: {dmg:.1} fall damage on the server, health {health:.0}/{full:.0}, leg {leg} at {cond:.0}{}", id + 1, if crippled { ", crippled" } else { "" });
        }
    }
    // Drowning is the server's (`server::drowning`, §26.187): each player's breath by where
    // the server has its stand-in, in the cell water of its worldspace.
    if let (true, Some(play)) = (server(), play.as_deref()) {
        use server::drowning;
        let wall = std::time::Instant::now();
        vet.breaths.keep(|s| sessions.live(s));
        let players: Vec<(u8, SessionId, FormId, Place, bool)> = online_state.peers.slots().filter_map(|(id, p)| Some((id, sessions.session(id)?, p.actor?, p.samples.back()?.1.place, p.lost))).collect();
        for (id, session, a, place, lost) in players {
            let Some(feet) = sim.world.peek(a).map(|s| s.pos) else { continue };
            if lost || rt.game.is_dead(a) || chars.life.holds_dead(session) || roles::is_god(&sessions, session) {
                vet.breaths.forget(session);
                continue;
            }
            let surface = drowning::surface(play.index, place, feet);
            let under = drowning::under(surface, feet);
            let (rules, breathes) = nvf_play::script::with_world(rt, sim, |rt| (rt.game.breath_rules(a), under && rt.game.breathes_water(a)));
            let (hits, turn) = vet.breaths.step(session, &rules, under, breathes, time.delta_secs());
            let who = chars.characters.name_of(session);
            match turn {
                Some(drowning::Turn::Went { breath }) => info!("drowning: player {} ({who}) under water ({:.0} below the surface), breath {breath:.1} of {:.1} s{}", id, surface.unwrap_or(feet[2]) - feet[2] - nvf_play::player::EYE_HEIGHT, rules.seconds, if breathes { ", breathes water" } else { "" }),
                Some(drowning::Turn::Out) => info!("drowning: player {} ({who}) out of breath: {:.0} health a second on the server", id, rules.damage),
                Some(drowning::Turn::Rose) => info!("drowning: player {} ({who}) above water", id),
                None => {}
            }
            let mut dealt = 0.0;
            for hit in hits {
                // Not what its own game told already; and what the server takes is not
                // taken again when its game tells it (as a fall's, §26.31).
                let own = hit - chars.characters.world_told.take(session, hit, wall);
                if own <= 0.0 {
                    continue;
                }
                nvf_play::script::with_world(rt, sim, |rt| holdings::hurt_stand_in(&mut rt.game, a, own));
                let credit = chars.characters.fall_credit.entry(session).or_insert((0.0, wall));
                *credit = (credit.0.max(0.0) + own, wall);
                dealt += own;
            }
            if dealt > 0.0 {
                let (health, full) = nvf_play::script::with_world(rt, sim, |rt| rt.game.health_now_and_full(a));
                debug!("drowning: player {} ({who}): {dealt:.1} damage on the server, health {health:.0}/{full:.0}", id);
            }
        }
    }
    // A player whose moves the server keeps refusing is put back where it last was right,
    // on its own screen too (`authority`, P8): its game would go on from where the server
    // does not hold it.
    if server() {
        // Nor is what a player says of where it is passed on while that is refused.
        if let Some(link) = online_state.link.as_ref() {
            link.hold(online_state.peers.slots().map(|(id, _)| id).filter(|id| sessions.session(*id).is_some_and(|s| vet.authority.is_astray(s))).collect());
        }
        let back: Vec<_> = vet.authority.pull_backs(now).into_iter().map(|b| (b, "that move was too fast, through a wall or up in the air")).collect();
        let home: Vec<_> = vet.authority.returns(now).into_iter().map(|b| (b, "there is no way there")).collect();
        for ((session, place, feet), why) in back.into_iter().chain(home) {
            let Some(link) = online_state.link.as_ref() else { break };
            let id = session.slot();
            // Not a dead player: its game takes the word that puts it somewhere as its
            // respawn and stood up on a black screen while the server still held it dead
            // (seen live, §26.88: a body lying on other bodies was "in the air"). It is
            // placed when it comes back (`life`).
            if chars.life.holds_dead(session) {
                debug!("authority: player {} is not pulled back ({why}): it is dead", id + 1);
                continue;
            }
            vet.authority.expect(session, place, feet, now);
            let yaw = online_state.peers.slot(id).and_then(|p| p.samples.back()).map_or(0.0, |&(_, s)| s.yaw);
            let (world, interior) = match place {
                Place::Exterior(w) => (w, 0),
                Place::Interior(c) => (0, c),
            };
            warn!("authority: player {} pulled back to where it last moved right: {place:?} ({:.0}, {:.0}, {:.0})", id + 1, feet[0], feet[1], feet[2]);
            link.send_reliable(Some(id), nvf_net::repl::pack_life(&nvf_net::repl::Life::SpawnAt { world, interior, pos: feet, yaw, kit: Vec::new() }));
            link.send_reliable(Some(id), nvf_net::repl::pack_notice(&format!("The server moved you back: {why}.")));
        }
    }
}

/// A shot of `weapon` fired by someone standing at `feet`, heard here: its 3D shoot sound,
/// or its distant one beyond the 3D sound's reach, as `nvf_play::combat` plays an NPC's
/// (a puppet's gun mods are not known: the plain sound).
fn shot_sound(sfx: Option<&Sfx>, listener: Option<&Player>, weapon: FormId, feet: [f32; 3]) -> Option<PlaySound> {
    let sfx = sfx?;
    let shoot = sfx.forms.weapons.get(&weapon)?.shoot_sounds(false);
    let near_max = shoot.near.and_then(|n| sfx.forms.sounds.get(&n)).map_or(0.0, |n| n.max_distance);
    let at = [feet[0], feet[1], feet[2] + GUN_HEIGHT];
    let distance = listener.map_or(0.0, |p| nvf_play::sfx::heard_distance(p.eye(), at));
    let (sound, _) = shoot.heard_at(distance, near_max);
    Some(PlaySound { sound: sound?, at: Some(at) })
}

/// A player's game takes the server's clock when they differ by more than
/// [`CLOCK_SLACK`].
fn take_clock(world: &mut fnv_sim::World, c: net::ClockView) {
    let Ok(own) = world.calendar() else { return };
    // By the date and hour, not GameDaysPassed alone: a script (or the console) can set
    // GameHour without it.
    let same_day = (own.year, own.month, own.day) == (c.year, c.month, c.day);
    let off = if same_day { c.hour - own.hour } else { (c.days_passed - own.days_passed) * 24.0 };
    if same_day && off.abs() <= CLOCK_SLACK && (c.days_passed - own.days_passed).abs() * 24.0 <= CLOCK_SLACK {
        return;
    }
    if off.abs() >= 0.5 {
        info!("online: the host's clock: day {} {:02}:{:02} (this game was {off:+.1} h off)", c.day, c.hour as u32, (c.hour.fract() * 60.0) as u32);
    }
    let cal = fnv_sim::clock::Calendar { year: c.year, month: c.month, day: c.day, hour: c.hour, days_passed: c.days_passed };
    if let Err(e) = world.set_calendar(cal) {
        warn_once!("online: cannot take the server's clock: {e}");
    }
}

/// A host makes its presence list again at least this often (seconds).
const PRESENCE_REMAKE: f32 = 2.0;
/// A reference's enabled flag the replication stream set is the host's newest for this
/// long (seconds): the presence list, made up to [`PRESENCE_REMAKE`] before and paged at
/// `net::PRESENCE_EVERY`, does not change it in that time (item 181).
const STREAM_WINS: f32 = 3.0 * PRESENCE_REMAKE;

/// A guest's view of the host's world's presence (`net::Msg::Presence`), page by page.
#[derive(Default)]
struct HostPresence {
    serial: u32,
    pages: u16,
    got: HashSet<u16>,
    refs: HashSet<u32>,
    /// Flags heard and not yet applied.
    fresh: Vec<(u32, bool)>,
    /// The whole list (every page of one serial), once, for [`undo_own_presence`].
    whole: Option<HashSet<u32>>,
    /// A whole list has come since this was made (the syncing screen waits for one).
    complete: bool,
}

impl HostPresence {
    fn hear(&mut self, serial: u32, page: u16, pages: u16, refs: Vec<(u32, bool)>) {
        if serial != self.serial || pages != self.pages {
            (self.serial, self.pages) = (serial, pages);
            self.got.clear();
            self.refs.clear();
        }
        self.refs.extend(refs.iter().map(|r| r.0));
        self.fresh.extend(refs);
        if self.got.insert(page) && self.got.len() == pages as usize {
            self.complete = true;
            self.whole = Some(self.refs.clone());
        }
    }
}

/// The flag a host's list carries (`net::LIST_ENABLED`, `net::LIST_OPEN`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flag {
    /// A reference's own enabled flag (its enable parent's is resolved apart).
    Enabled,
    /// A door's open flag (a door that opens in place: a load door has none).
    Open,
}

impl Flag {
    /// A placed reference's flag as its plugin gives it; `None` for what takes no part
    /// in the list (the player, references made at run time, unknown ones, load doors).
    fn authored(self, world: &fnv_sim::World, r: FormId) -> Option<bool> {
        if r == FormId::PLAYER_REF || r.0 >= 0xFF00_0000 {
            return None;
        }
        let p = world.placed.get(r)?;
        match self {
            Flag::Enabled => Some(!p.initially_disabled()),
            Flag::Open => p.teleport.is_none().then_some(p.open_by_default),
        }
    }

    fn of(self, st: &fnv_sim::world::RefState) -> bool {
        match self {
            Flag::Enabled => st.enabled(),
            Flag::Open => st.open,
        }
    }

    /// Through the one write path of an object's state (`replication::apply_world`,
    /// online-server.md §26.50); the enabled list leaves the deleted flag as it is.
    fn set(self, world: &mut fnv_sim::World, r: FormId, on: bool) {
        let value = match self {
            Flag::Enabled => {
                let Some(deleted) = world.peek(r).map(|s| s.deleted()).or(world.placed.get(r).map(|_| false)) else { return };
                nvf_net::repl::Value::Enabled { enabled: on, deleted }
            }
            Flag::Open => nvf_net::repl::Value::Open(on),
        };
        replication::apply_world(world, r, &value);
    }
}

/// A host's list (module notes): each placed reference whose `flag` differs from its
/// plugin's, with the flag, in FormID order.
fn presence_of(world: &fnv_sim::World, flag: Flag) -> Vec<(u32, bool)> {
    world.changed().filter(|(r, st)| flag.authored(world, *r).is_some_and(|a| a != flag.of(st))).map(|(r, st)| (r.0, flag.of(st))).collect()
}

/// `refs` and every reference that follows one of them as its enable parent, or follows
/// one of those in turn: what an Enable or Disable of `refs` changes.
/// The parents' children are read once from the game's table (it is the same all run);
/// a test's own table is read each time.
fn with_enable_children(placed: &fnv_sim::refs::RefTable, refs: Vec<FormId>) -> Vec<FormId> {
    fn children_of(placed: &fnv_sim::refs::RefTable) -> HashMap<FormId, Vec<FormId>> {
        let mut children: HashMap<FormId, Vec<FormId>> = HashMap::new();
        for (id, p) in &placed.refs {
            if let Some(ep) = p.enable_parent {
                children.entry(ep.reference).or_default().push(*id);
            }
        }
        children
    }
    static GAME: std::sync::OnceLock<(usize, HashMap<FormId, Vec<FormId>>)> = std::sync::OnceLock::new();
    let key = placed as *const _ as usize;
    let mine;
    let children = match GAME.get_or_init(|| (key, children_of(placed))) {
        (k, c) if *k == key => c,
        _ => {
            mine = children_of(placed);
            &mine
        }
    };
    let mut seen: HashSet<FormId> = refs.iter().copied().collect();
    let mut out = refs.clone();
    let mut todo = refs;
    while let Some(p) = todo.pop() {
        for &c in children.get(&p).map_or(&[][..], |v| v.as_slice()) {
            if seen.insert(c) {
                out.push(c);
                todo.push(c);
            }
        }
    }
    out
}

/// A guest takes the host's flags (`refs`), except for what `skip` holds; what it changes
/// is kept in `was` as it was first. Returns what it changed.
fn follow_presence(world: &mut fnv_sim::World, flag: Flag, refs: &[(u32, bool)], skip: &dyn Fn(FormId) -> bool, was: &mut HashMap<FormId, bool>) -> Vec<FormId> {
    let mut changed = Vec::new();
    for &(r, on) in refs {
        let r = FormId(r);
        if skip(r) || flag.authored(world, r).is_none() {
            continue;
        }
        let Ok(st) = world.get(r) else { continue };
        let now = flag.of(st);
        if now != on {
            was.entry(r).or_insert(now);
            flag.set(world, r, on);
            changed.push(r);
        }
    }
    changed
}

/// A guest with the host's whole list (`host`): what its own game alone changed (not on
/// the list, not in `skip`) takes its plugin's flag again, kept in `was` as it was first.
/// Returns what it changed.
fn undo_own_presence(world: &mut fnv_sim::World, flag: Flag, host: &HashSet<u32>, skip: &dyn Fn(FormId) -> bool, was: &mut HashMap<FormId, bool>) -> Vec<FormId> {
    let own: Vec<(FormId, bool)> = world
        .changed()
        .filter(|(r, _)| !host.contains(&r.0) && !skip(*r))
        .filter_map(|(r, st)| flag.authored(world, r).filter(|a| *a != flag.of(st)).map(|a| (r, a)))
        .collect();
    for &(r, authored) in &own {
        was.entry(r).or_insert(!authored);
        flag.set(world, r, authored);
    }
    own.into_iter().map(|(r, _)| r).collect()
}

/// A host makes its doors' list again this often (seconds); the doors loaded here go at
/// once when they move.
const DOORS_REMAKE: f32 = 0.5;
/// A door this player used is its own this long (seconds): what this game does to it is
/// sent, and the host's list does not undo it before the host has heard.
const DOOR_HELD: f32 = 2.0;

/// A door's open flag here: its state's, or as its plugin places it.
fn door_open(world: &fnv_sim::World, r: FormId) -> Option<bool> {
    world.peek(r).map(|s| s.open).or_else(|| Flag::Open.authored(world, r))
}

/// Doors in online play (module notes): what others opened or closed is done here; a door
/// loaded here that moved goes to everyone (a guest: only one its player used lately); the
/// host makes its list, a guest follows it.
#[allow(clippy::too_many_arguments)]
fn share_doors(
    mut online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>, chars: Res<crate::online::ServerCharacters>,
    time: Res<Time>,
    doors: Option<Res<nvf_play::doors::Doors>>,
    sim: Option<ResMut<nvf_play::sim::SimState>>,
    script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut used: MessageReader<nvf_play::world_sounds::Activated>,
) {
    // The doors a vault door's panel its player used opened or closed in place
    // (`fnv_game::online::trips`, §26.304): that player's doing too.
    let by_panel = script.filter(|s| s.rt.as_ref().is_some_and(|rt| rt.game.is_remote_client)).and_then(|mut s| s.rt.as_mut().map(|rt| rt.game.take_trip_doors())).unwrap_or_default();
    let crepl = &mut *crepl;
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let chars = &*chars;
    let now = time.elapsed_secs();
    let online_state = &mut *online_state;
    let (Some(link), Some(mut sim)) = (online_state.link.as_ref(), sim) else {
        used.clear();
        if online_state.link.is_none() && !online_state.doors_seen.is_empty() {
            online_state.doors_seen.clear();
            online_state.door_used.clear();
            online_state.doors_in.clear();
            crepl.doors_heard = HostPresence::default();
            crepl.doors_was.clear();
            srepl.doors_made = None;
        }
        return;
    };
    let is_host = link.is_host();
    for r in used.read().map(|u| u.reference).chain(by_panel.iter().map(|d| d.0)) {
        online_state.door_used.insert(r, now);
    }
    online_state.door_used.retain(|_, at| now - *at < DOOR_HELD);
    let checked = is_host;
    for (session, r, open) in std::mem::take(&mut online_state.doors_in) {
        let (r, id) = (FormId(r), session.slot());
        // The server checks a player's door first (`checks`, §26.20), and passes on only
        // what it takes; the link passes no player's door on itself.
        if checked && session != SessionId::SERVER {
            let actor = online_state.peers.slot(id).and_then(|p| p.actor);
            let k = &chars.characters;
            let world = &sim.world;
            // A house's door opens for those its owner lets in; its lock stays (§26.104).
            let judged = if housing::door_rule(r, session) == Some(true) { Ok(false) } else { checks::door(world, actor, r, open, |key| characters::held_by(k, actor, world, session, key.0).unwrap_or(0) > 0) };
            match judged {
                Err(why) => {
                    let who = label(id.into(), &online_state.peers.slot(id).map_or(String::new(), |p| p.name.clone()));
                    let what = format!("{} door {r}: {why}", if open { "opened" } else { "closed" });
                    vet.checks.refuse(chars.characters.store(), &who, session, "door", &what, now);
                    srepl.stream.resend(session, r.0);
                    continue;
                }
                Ok(keyed) => {
                    if keyed {
                        let _ = sim.world.unlock(r);
                        info!("checks: player {} opened door {r} with its key, or the rules open it for anyone: unlocked", id + 1);
                    }
                    link.send_door(r.0, open);
                }
            }
        }
        if door_open(&sim.world, r).is_some_and(|was| was != open) {
            if !is_host {
                crepl.doors_was.entry(r).or_insert(!open);
            }
            Flag::Open.set(&mut sim.world, r, open);
            info!("online: {} {} door {:#010X}", if id == 0 { "the host".to_string() } else { label(id.into(), &online_state.peers.slot(id).map_or(String::new(), |p| p.name.clone())) }, if open { "opened" } else { "closed" }, r.0);
        }
        online_state.doors_seen.insert(r.0, open);
    }
    if is_host {
        if srepl.doors_made.is_none_or(|at| now - at >= DOORS_REMAKE) {
            srepl.doors_made = Some(now);
            // The replication build's change log carries the open flags (`replication`).
        }
    } else {
        let used = &online_state.door_used;
        let skip = |r: FormId| used.contains_key(&r.0);
        let fresh = std::mem::take(&mut crepl.doors_heard.fresh);
        let mut n = follow_presence(&mut sim.world, Flag::Open, &fresh, &skip, &mut crepl.doors_was).len();
        if let Some(host) = crepl.doors_heard.whole.take() {
            n += undo_own_presence(&mut sim.world, Flag::Open, &host, &skip, &mut crepl.doors_was).len();
        }
        if n > 0 {
            info!("online: {n} doors opened or closed as in the host's world");
        }
    }
    // The doors loaded here that moved: this game's own doing (what came from the others
    // is noted as seen above, and what the host's list did is not this player's).
    let Some(doors) = doors else { return };
    for id in doors.ids() {
        let Some(open) = door_open(&sim.world, FormId(id)) else { continue };
        let moved = online_state.doors_seen.insert(id, open).is_some_and(|was| was != open);
        if moved && (is_host || online_state.door_used.contains_key(&id)) {
            info!("online: this {} {} door {id:#010X}: everyone's does", if is_host { "host's world" } else { "player" }, if open { "opened" } else { "closed" });
            link.send_door(id, open);
        }
    }
}

/// Whether an actor's feet are a place: a body just drawn is at the origin until it is
/// put where it stands, and a sample of it then would put the guest's copy there (item
/// 201, 2026-11-14: GSPG05/06 revived "standing at (0, 0, 0)" on the guest, the host's
/// gangers enabled that frame) [hypothesis: no actor stands at the exact origin].
fn feet_placed(feet: [f32; 3]) -> bool {
    feet != [0.0; 3]
}

/// A guest in the host's place: each NPC the host draws, enabled here and put in this
/// cell when the server's scripts enabled it or moved it (module notes). Only states heard
/// after `after` and lately: the ones before are the place the host left (the host's NPCs
/// there are forgotten only after [`NPC_FORGET`]). Actors the host's scripts made (`FF`
/// references) are this game's own numbers here: left alone. One dead in this game but
/// alive in the host's stands up again (`Game::resurrect`). Returns those it enabled.
fn place_like_host(world: &mut fnv_sim::World, g: &mut fnv_game::Game, npcs: &HashMap<u32, NpcTrack>, host_disabled: &HashSet<u32>, after: f32, now: f32) -> Vec<FormId> {
    let mut enabled = Vec::new();
    let Some(cell) = world.peek(FormId::PLAYER_REF).and_then(|s| s.cell) else { return enabled };
    let player_space = world.placed.world_of(cell);
    for (&r, t) in npcs {
        let Some(&(at, s)) = t.samples.back() else { continue };
        if at < after || now - at > 1.0 || r >= 0xFF00_0000 || s.has(npc_flag::DEAD) || host_disabled.contains(&r) || !feet_placed(s.feet) {
            continue;
        }
        let id = FormId(r);
        let Ok(st) = world.get(id) else { continue };
        if st.deleted() {
            continue;
        }
        if g.is_dead(id) {
            let was = world.peek(id).map(|st| st.pos);
            info!(
                "online: {} is alive in the host's world: up again here (the host's sample: feet ({:.0}, {:.0}, {:.0}), space {:08X}; here {})",
                g.data.name(id),
                s.feet[0],
                s.feet[1],
                s.feet[2],
                s.space,
                was.map_or_else(|| "no state".to_string(), |p| format!("at ({:.0}, {:.0}, {:.0})", p[0], p[1], p[2]))
            );
            g.online_revive(id);
            // It stands up where the host has it: its place here may be the corpse's own,
            // or none at all (item 201, 2026-11-14: GSPG05/06 0x00104C72/73, dead in the
            // guest's save, revived "standing at (0, 0, 0)"). In this player's space only;
            // another space is left to the rest below.
            let my_space = player_space.map_or(cell.0, |w| w.0);
            if s.space == 0 || s.space == my_space {
                if let Ok(st) = world.get(id) {
                    st.pos = s.feet;
                    st.rot = [0.0, 0.0, s.heading];
                }
            }
        }
        // Shown already, by its own flag or its enable parent's: left as it is. One
        // shown through its enable parent keeps its own flag as the host's does (the
        // parent's change brings it): setting the flag here made every digest find it
        // unlike the host's, which disabled it again and the next sample enabled it
        // (Bitter Springs raid, laptop 2026-11-09: VBSVexillariusREF and the wave-3
        // mongrels and legionaries, children of VBS raid markers, "sent again" every
        // 6-9 s).
        let shown = world.is_enabled(id).unwrap_or(false);
        let by_parent = world.placed.get(id).is_some_and(|p| p.enable_parent.is_some());
        let enable = !shown && !by_parent;
        let Ok(st_cell) = world.get(id).map(|st| st.cell) else { continue };
        // Where the host has it (`NpcState::space`, protocol 129): another interior than
        // this player's is that interior; this player's space (or none told) is the cell
        // here at its feet. One in another worldspace is left to the drawing
        // (`residents::Core::follow`). Putting every one of them in this player's cell
        // fought the drawing every frame: Easy Pete, gone into the Prospector Saloon on
        // the host, was put back in the street and taken in again 120 times a second
        // while the guest stood outside (desktop vspace run, 2026-11-10).
        let my_space = player_space.map_or(cell.0, |w| w.0);
        let target = if s.space == 0 || s.space == my_space {
            world.placed.exterior_cell_at(cell, s.feet).unwrap_or(cell)
        } else if world.placed.world_grid.contains_key(&FormId(s.space)) {
            if enable {
                let _ = world.set_enabled(id, true);
                enabled.push(id);
                info!("online: {id} enabled as in the host's world");
            }
            continue;
        } else {
            FormId(s.space)
        };
        // Elsewhere: another interior, or another worldspace, than where it belongs.
        let elsewhere = st_cell.is_none_or(|c| c != target && ((s.space != 0 && s.space != my_space) || player_space.is_none() || world.placed.world_of(c) != player_space));
        if elsewhere {
            let to = target;
            if let Ok(st) = world.get(id) {
                st.cell = Some(to);
                st.pos = s.feet;
                st.rot = [0.0, 0.0, s.heading];
            }
            g.teleported.insert(id);
        }
        if enable {
            let _ = world.set_enabled(id, true);
            enabled.push(id);
        }
        if enable || elsewhere {
            info!("online: {id} {} as in the host's world", match (enable, elsewhere) { (true, true) => "enabled and brought here", (true, false) => "enabled", _ => "brought here" });
        }
    }
    enabled
}

/// Despawn the bodies (actor roots under the world root) of the references in `keep`,
/// except the one each keeps; the bodies despawned.
fn despawn_bodies(commands: &mut Commands, roots: &Query<(Entity, &RefVisual, &ChildOf)>, world_root: Entity, keep: &HashMap<u32, Option<Entity>>) -> HashSet<Entity> {
    let mut gone = HashSet::new();
    if keep.is_empty() {
        return gone;
    }
    for (e, v, parent) in roots {
        if parent.parent() != world_root {
            continue;
        }
        if let Some(k) = keep.get(&v.0).filter(|k| **k != Some(e)) {
            info!("online: a body of {:08X} taken away{}", v.0, if k.is_some() { " (a stray: not its puppet)" } else { "" });
            commands.entity(e).try_despawn();
            gone.insert(e);
        }
    }
    gone
}

/// A guest's own actors drawn near `host`'s feet that the host's NPCs (`heard`) do not
/// include: not in the host's world there (module notes). Near is in the square of
/// exterior cells `near` names each way from the cell at `host`'s feet (the square the
/// server sends a player the NPCs of, [`AREA_CELLS`]), or the whole place. The other
/// players' puppets are not actors of either world.
fn not_in_hosts_world(drawn: &[(u32, [f32; 3])], heard: &HashSet<u32>, host: [f32; 3], near: Near) -> HashSet<u32> {
    let centre = fnv_world::cell_of(host[0], host[1]);
    let within = |feet: &[f32; 3]| match near {
        Near::Cells(n) => {
            let c = fnv_world::cell_of(feet[0], feet[1]);
            (c.0 - centre.0).abs() <= n && (c.1 - centre.1).abs() <= n
        }
        Near::Whole => true,
    };
    drawn.iter().filter(|(r, feet)| !is_puppet(*r) && !heard.contains(r) && within(feet)).map(|(r, _)| *r).collect()
}

/// How far round a player [`not_in_hosts_world`] looks.
#[derive(Clone, Copy, Debug)]
enum Near {
    /// In the square of exterior cells this many each way from the player's cell.
    Cells(i32),
    /// The whole place (an interior the server sends whole).
    Whole,
}

/// The host's lines as they go to the guests: its player as [`net::LineView::HOST`], a
/// guest's actor (`player`) as that guest; a line by an actor the host's scripts made
/// (a reference no other game has) is not sent, nor a listener of that kind.
fn lines_out(speech: &[fnv_game::game::Speech], player: impl Fn(FormId) -> Option<u8>) -> Vec<net::LineView> {
    let map = |r: FormId| match (r, player(r)) {
        (FormId::PLAYER_REF, _) => Some(net::LineView::HOST),
        (_, Some(id)) => Some(net::LineView::guest(id)),
        (r, None) if r.0 >= 0xFF00_0000 => None,
        (r, None) => Some(r.0),
    };
    use net::LineView as L;
    speech
        .iter()
        .filter(|s| !s.remote)
        // A player's voice (its set's lines and its own grunts) goes to the others by the
        // voice table (`nvf_play::party_quips`), from the speaker's own game, once: a line
        // here with a player as speaker (the host's, or a guest's stand-in here) would be
        // heard twice or from the wrong body (item 106).
        .filter(|s| s.speaker != FormId::PLAYER_REF && player(s.speaker).is_none())
        .filter_map(|s| {
            let speaker = map(s.speaker).filter(|r| !is_puppet(*r))?;
            let mut flags = 0;
            for (on, f) in [(s.say_to, L::SAY_TO), (s.greeting, L::GREETING), (s.hello, L::HELLO), (s.force_subtitles, L::FORCE_SUBTITLES), (s.two_d, L::TWO_D)] {
                flags |= if on { f } else { 0 };
            }
            Some(L { speaker, target: s.target.and_then(map).unwrap_or(0), topic: s.topic.0, info: s.info.0, remaining: s.remaining as f32, flags, conversation: s.conversation.unwrap_or(0).min(u16::MAX as u32) as u16 })
        })
        .take(net::LINES_MAX)
        .collect()
}

/// The host's lines as a guest says them, `ago` seconds after they came: each with the
/// time it has left (those over are gone), this player (`me`, its slot) for its own, the
/// host's puppet for the host's player, and [`ANOTHER_PLAYER`] for another player's: the
/// lines name players by the server's slots, which a guest does not know of the others
/// (§26.57).
fn lines_in(lines: &[net::LineView], ago: f32, me: Option<u8>) -> Vec<fnv_game::game::Speech> {
    use net::LineView as L;
    let map = |r: u32| match r {
        _ if me.is_some_and(|m| r == L::guest(m)) => FormId::PLAYER_REF,
        _ if r > L::HOST && is_puppet(r) => FormId(ANOTHER_PLAYER),
        _ => FormId(r),
    };
    lines
        .iter()
        .filter(|l| l.remaining - ago > 0.0)
        .map(|l| fnv_game::game::Speech {
            speaker: map(l.speaker),
            target: (l.target != 0).then(|| map(l.target)),
            topic: FormId(l.topic),
            info: FormId(l.info),
            remaining: (l.remaining - ago) as f64,
            say_to: l.has(L::SAY_TO),
            greeting: l.has(L::GREETING),
            farewell: false,
            conversation: (l.conversation != 0).then_some(l.conversation as u32),
            earlier_topics: Vec::new(),
            hello: l.has(L::HELLO),
            look: fnv_game::game::LineLook::Both,
            response: 0,
            force_subtitles: l.has(L::FORCE_SUBTITLES),
            two_d: l.has(L::TWO_D),
            end_ran: false,
            remote: true,
            leads_on: false,
            through: None,
        })
        .collect()
}

/// Each other player's flashlight, on their puppet where its eyes are (`flashlight.rs`),
/// while it is on and the player is in this place.
/// The other players swimming in their own games: their bodies here swim too
/// (`swimming.rs`, item 121).
fn swimmers(online_state: Res<OnlineState>, mut swim: ResMut<crate::swimming::Swimmers>, mut was: Local<HashMap<PlayerId, bool>>) {
    let mut now = std::collections::HashSet::new();
    for (&id, p) in online_state.peers.iter() {
        let swims = !p.lost && p.samples.back().is_some_and(|(_, s)| s.more & nvf_net::net::more_flag::SWIMMING != 0);
        if swims {
            now.extend(p.references());
        }
        if was.insert(id, swims).unwrap_or(false) != swims {
            info!("online: {} {} in its own game", label(id, &p.name), if swims { "swims" } else { "is out of the water" });
        }
    }
    if swim.0 != now {
        swim.0 = now;
    }
}

fn peer_lights(mut commands: Commands, time: Res<Time>, online_state: Res<OnlineState>, loc: Option<Res<Location>>, mut lights: Query<&mut Transform>, mut lit: Local<HashMap<PlayerId, Entity>>) {
    let here = loc.as_deref().map(place_of);
    let now = time.elapsed_secs();
    let mut want = HashMap::new();
    for (&id, p) in &online_state.peers {
        let (Some((place, feet, yaw, _)), Some(&(_, s))) = (p.pose(now - DELAY), p.samples.back()) else { continue };
        if Some(place) != here || p.lost || !s.has(flag::LIGHT) || s.has(flag::DOWN) {
            continue;
        }
        let eye = [feet[0], feet[1], feet[2] + if s.has(flag::SNEAKING) { nvf_play::player::EYE_HEIGHT * 0.7 } else { nvf_play::player::EYE_HEIGHT }];
        want.insert(id, crate::flashlight::placement(eye, yaw, s.pitch));
    }
    lit.retain(|id, e| {
        let keep = want.contains_key(id);
        if !keep {
            commands.entity(*e).despawn();
        }
        keep
    });
    for (id, place) in want {
        match lit.get(&id).copied() {
            Some(e) => {
                if let Ok(mut t) = lights.get_mut(e) {
                    *t = place;
                }
            }
            None => {
                debug!("online: player {}'s flashlight is on", id + 1);
                let e = commands.spawn((Name::new(format!("Flashlight of player {}", id + 1)), crate::flashlight::remote_spot(), place)).id();
                lit.insert(id, e);
            }
        }
    }
}

/// Down and respawned (module notes): this player down, and the others' puppets lying
/// down while they are. Nobody revives a player (§26.111).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn downed(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut pres: ResMut<crate::online::ClientPresentation>, mut chars: ResMut<crate::online::ServerCharacters>,
    (mut script, mut ragdolls, mut phys): (Option<ResMut<nvf_play::script::ScriptState>>, ResMut<crate::ragdoll::Ragdolls>, Option<ResMut<nvf_play::phys::PhysState>>),
    mut hits: MessageWriter<ActorHit>,
    mut cam: Option<ResMut<crate::death_cam::DeathCam>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    mut screen: ResMut<nvf_play::online::downed::DownedScreen>,
) {
    let pres = &mut *pres;
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let is_online = online_state.link.is_some();
    if let Some(c) = cam.as_deref_mut().filter(|c| c.downed_online != is_online) {
        c.downed_online = is_online;
    }
    // What the downed screen says this frame (set below while this player is down).
    let mut shown: Option<nvf_play::online::downed::Downed> = None;
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        if screen.0 != shown {
            screen.0 = shown;
        }
        return;
    };
    // The online perks can be taken with another player in the session
    // (`fnv_game::online::perks`).
    rt.game.online_session = is_online && !online_state.peers.is_empty();
    if !is_online || at_main_menu(main_menu.as_deref()) {
        pres.downed_at = None;
        if screen.0.is_some() {
            screen.0 = None;
        }
        return;
    }
    let now = time.elapsed_secs();
    downed_body(online_state, pres, chars, &mut rt.game, &mut hits, (&mut ragdolls, phys.as_deref_mut()), &mut shown, now);
    if screen.0 != shown {
        screen.0 = shown;
    }
}

/// [`downed`]'s work once the game runs in a session.
#[allow(clippy::too_many_arguments)]
fn downed_body(
    online_state: &mut OnlineState, pres: &mut crate::online::ClientPresentation, chars: &mut crate::online::ServerCharacters,
    g: &mut fnv_game::Game<'static>,
    hits: &mut MessageWriter<ActorHit>,
    (ragdolls, mut phys): (&mut crate::ragdoll::Ragdolls, Option<&mut nvf_play::phys::PhysState>),
    shown: &mut Option<nvf_play::online::downed::Downed>,
    now: f32,
) {
    // The server (§26.147): a player's reference there is its stand-in, whose death and
    // respawn are the server's word alone (`life`): the client's "down" is only noted
    // (`server::far_combat` leaves a downed player alone), never put on the stand-in.
    // Before, the co-op days' rule below marked a stand-in dead (and alive again) as its
    // client said: the server then took no hurt on it (`characters`), so a player killed
    // in its own game waited on "Respawning" until something else emptied its health
    // (28 s and 82 s in the owner's game of 2026-12-15).
    if server() {
        for p in online_state.peers.values_mut() {
            if let Some(&(_, s)) = p.samples.back() {
                p.down = s.has(flag::DOWN);
            }
        }
        return;
    }
    // The others' puppets: down, they lie down as the dead do; up, they are drawn anew.
    // Their falls and returns are no note on the screen (owner, 2026-12-01).
    for (&id, p) in online_state.peers.iter_mut() {
        let Some(&(_, s)) = p.samples.back() else { continue };
        let down = s.has(flag::DOWN);
        // A player up is never dead here, whatever happened while it was down; except
        // while it lies knocked down in its own game ([`knockdown_falls`] stands it up).
        if !down && !p.down && p.fell_at.is_none() && g.is_dead(FormId(p.reference())) {
            g.extra.entry(FormId(p.reference())).or_default().dead = false;
        }
        if down == p.down {
            continue;
        }
        p.down = down;
        let r = p.reference();
        g.extra.entry(FormId(r)).or_default().dead = down;
        if down {
            // Its body falls where its puppet stands now, not where an earlier life's body
            // came to rest ([`Peer::forget_bodies`]); but one lying knocked down here
            // ([`knockdown_falls`]) dies as it lies.
            if p.fell_at.is_none() {
                p.forget_bodies(ragdolls, phys.as_deref_mut());
            }
            hits.write(ActorHit { form_id: r, died: true, knocked_out: false, location: -1, crippled: false, part_crippled: false, torso_crippled: false, by: None, share: 1.0, guard_broken: false, weapon: None });
            info!("online: {} is down", label(id, &p.name));
        } else {
            // Up again is a respawn (nobody is revived, §26.111): it is drawn anew
            // standing where it came back; a get-up laid over where it died slid it
            // across to there (§26.68).
            p.rising = None;
            p.redraw = true;
            p.forget_bodies(ragdolls, phys.as_deref_mut());
            info!("online: {} came back elsewhere: drawn anew standing there", label(id, &p.name));
            info!("online: {} is back up", label(id, &p.name));
        }
    }
    // This player: dead, its things are left in its body and it comes back at a spawn
    // point after the server's wait (`life`).
    if !g.is_dead(FormId::PLAYER_REF) {
        pres.downed_at = None;
        pres.told_respawn = false;
        return;
    }
    // Brought back and getting up behind the loading screen: still dead for a frame or
    // a few, but no new death (before, its downed screen counted "Respawn in N" again
    // for those frames, batch 13's and 14's logs).
    if chars.life.getting_up() {
        *shown = Some(nvf_play::online::downed::Downed::Online { seconds: 0, point: chars.life.point() });
        return;
    }
    let since = *pres.downed_at.get_or_insert_with(|| {
        info!("online: you died: what you carried is left where you fell; in {} seconds you respawn", chars.life.wait());
        now
    });
    // The server's wait (`respawn-seconds`), told with the body; when it is over the
    // server brings this player back itself: nothing to press (§26.114).
    let (point, wait) = (chars.life.point(), chars.life.wait());
    let seconds = if now - since < wait { (wait - (now - since)).ceil().max(1.0) as u32 } else { 0 };
    if seconds == 0 && !pres.told_respawn {
        pres.told_respawn = true;
        info!("online: the wait is over: the server brings you back{}", point.as_ref().map_or(String::new(), |p| format!(" at {p}")));
    }
    *shown = Some(nvf_play::online::downed::Downed::Online { seconds, point });
}

/// Shared progression between the link and `nvf_play::online::progress` (quest rewards, a
/// save by anyone saving everyone, everyone down loading the last shared save): this
/// game's role, whether every player is down (the host's view), what was heard and what
/// to send.
fn progress(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, sessions: Res<crate::online::Sessions>, mut p: ResMut<nvf_play::online::progress::OnlineProgress>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut scripts: Option<NonSendMut<server::scripting::Scripts>>) {
    let chars = &mut *chars;
    use nvf_play::online::progress::Role;
    let online_state = &mut *online_state;
    let role = match online_state.link.as_ref() {
        None => Role::Solo,
        Some(l) if l.is_host() => Role::Host,
        Some(_) => Role::Guest,
    };
    p.role = role;
    for (id, what) in online_state.progress_in.drain(..) {
        // An online server's characters ([`characters`]; the server's copy and its
        // changes, stage 1 of the server's authority, are not sent yet).
        if for_characters(&what) {
            chars.characters.heard.push((id, what));
            continue;
        }
        // A conversation view, in parts (`nvf_net::parts`): taken whole.
        if let net::Progress::TalkView { to, serial, index, total, bytes } = what {
            if total == 0 {
                p.inbox.push((id.slot(), nvf_play::online::progress::Shared::TalkView { to, view: Vec::new() }));
            } else if let Some(view) = online_state.talk_in.take(id, serial, index, total, bytes) {
                p.inbox.push((id.slot(), nvf_play::online::progress::Shared::TalkView { to, view }));
            }
            continue;
        }
        // What the server's script takes from this player is the server's move, not the
        // player's own use (`holdings`).
        if let net::Progress::PlayerChange { to, item, count, .. } = what {
            if count < 0 && item != 0 && online_state.link.as_ref().and_then(|l| l.id()) == Some(to) {
                chars.characters.excuse(item, -count);
            }
        }
        p.inbox.push((id.slot(), shared_of(what)));
    }
    // Joint progression (`nvf_play::online::progress`): this player's id and, on the host,
    // each player's actor in this world.
    p.my_id = online_state.link.as_ref().and_then(|l| l.id());
    p.peer_actors = online_state.peers.slots().filter_map(|(id, q)| q.actor.map(|a| (id, a))).collect();
    // Who is here, who is heard from now, and their names (the host's catch-up for a
    // player that drops and comes back, `nvf_play::online::progress::Returns`).
    p.present = online_state.peers.slots().map(|(id, _)| id).collect();
    p.connected = online_state.peers.slots().filter(|(_, q)| !q.lost).map(|(id, _)| id).collect();
    // Kept after a player leaves: its drop is told by its name, not "Player 2".
    let names: Vec<(u8, String)> = online_state.peers.slots().map(|(id, q)| (id, label(id.into(), &q.name))).collect();
    p.peer_names.extend(names);
    let out = std::mem::take(&mut p.outbox);
    let Some(link) = online_state.link.as_ref() else { return };
    for what in out {
        // A conversation view goes in parts (`nvf_net::parts`).
        if let nvf_play::online::progress::Shared::TalkView { to, view } = what {
            online_state.talk_serial = online_state.talk_serial.wrapping_add(1);
            let serial = online_state.talk_serial;
            if view.is_empty() {
                link.send_progress(net::Progress::TalkView { to, serial, index: 0, total: 0, bytes: Vec::new() });
            } else {
                let parts = nvf_net::parts::pack(&view);
                let total = parts.len() as u16;
                for (index, bytes) in parts.into_iter().enumerate() {
                    link.send_progress(net::Progress::TalkView { to, serial, index: index as u16, total, bytes });
                }
            }
            continue;
        }
        // The scripts' `xp_reward` hook and `kill` event (§26.63): the XP a kill or an
        // event's reward gives may be changed (the character and the player's screen get
        // the same number).
        let mut what = what;
        // The one who struck an NPC and took health off it is in combat too
        // (`combat_lock`, §26.239).
        if let (true, nvf_play::online::progress::Shared::HitCredit { to, dealt, .. }) = (server(), &what) {
            if let Some(s) = sessions.current(*to).filter(|s| *dealt > 0 && !roles::is_god(&sessions, *s)) {
                server::combat_lock::engaged(s, "struck");
            }
        }
        if server() {
            match &mut what {
                nvf_play::online::progress::Shared::KillCredit { to, xp, killer, target, target_base, .. } => {
                    if let Some(s) = sessions.current(*to) {
                        if let Some(sc) = scripts.as_deref_mut() {
                            *xp = server::scripting::xp_hook(sc, server::scripting::who(online_state, &sessions, s), *xp, "kill");
                        }
                        if *killer {
                            server::scripting::kill(Some(s), *target, *target_base);
                            server::factions::killed(s);
                        }
                    }
                }
                nvf_play::online::progress::Shared::OnlineReward { to, xp, .. } => {
                    if let (Some(s), Some(sc)) = (sessions.current(*to), scripts.as_deref_mut()) {
                        *xp = server::scripting::xp_hook(sc, server::scripting::who(online_state, &sessions, s), *xp, "reward");
                    }
                }
                _ => {}
            }
        }
        // The XP and karma the server's events give are on the player's character there
        // (`characters`, stage 3).
        if server() {
            match &what {
                nvf_play::online::progress::Shared::KillCredit { to, xp, karma, .. } => {
                    if let Some(to) = sessions.current(*to) {
                        chars.characters.earned(to, f64::from(*xp), f64::from(*karma));
                    }
                }
                nvf_play::online::progress::Shared::OnlineReward { to, xp, .. } => {
                    if let Some(to) = sessions.current(*to) {
                        chars.characters.earned(to, f64::from(*xp), 0.0);
                    }
                }
                nvf_play::online::progress::Shared::PlayerChange { to, xp, karma, .. } => {
                    if let Some(to) = sessions.current(*to) {
                        chars.characters.earned(to, f64::from(*xp), f64::from(*karma));
                    }
                }
                _ => {}
            }
        }
        // An event's reward is the server's move: on the player's character, one operation
        // (`server::ops`), kept at once.
        if let (true, nvf_play::online::progress::Shared::OnlineReward { to, caps, item, count, .. }, Some(sim)) = (server(), &what, sim.as_deref_mut()) {
            let items = [(nvf_play::menu::model::CAPS.0, (*caps).min(i32::MAX as u32) as i32), (*item, (*count).min(i32::MAX as u32) as i32)];
            if let Some(session) = sessions.session(*to) {
                let actors = server::ops::Live::actors_of(&online_state.peers, &sessions);
                server::ops::give_player(&mut persist.ops, &mut chars.characters, actors, &mut sim.world, (session, true), "reward", &items);
            }
        }
        link.send_progress(net_of(what));
    }
}

/// A [`net::Progress`] that is a character's (its parts, syncs, intents, checks, gains,
/// level-ups): `characters`' to take ([`characters::keep_characters`]), not the shared
/// progression's.
fn for_characters(what: &net::Progress) -> bool {
    matches!(what, net::Progress::CharacterPart { .. } | net::Progress::CharSync { .. } | net::Progress::CharDelta { .. } | net::Progress::Intents { .. } | net::Progress::InvCheck { .. } | net::Progress::Gain { .. } | net::Progress::Hurt { .. } | net::Progress::LevelUp { .. } | net::Progress::Special { .. })
}

/// A heard [`net::Progress`] as `nvf_play::online::progress` takes it.
fn shared_of(what: net::Progress) -> nvf_play::online::progress::Shared {
    use nvf_play::online::progress::Shared;
    match what {
        net::Progress::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy } => Shared::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy },
        net::Progress::HitCredit { to, target, weapon, part, dealt, critical, crippled, player } => Shared::HitCredit { to, target, weapon, part, dealt, critical, crippled, player },
        net::Progress::OnlineReward { to, quest, xp, caps, item, count } => Shared::OnlineReward { to, quest, xp, caps, item, count },
        net::Progress::TalkStart { npc } => Shared::TalkStart { npc },
        net::Progress::TalkChoose { index } => Shared::TalkChoose { index },
        net::Progress::TalkLeave => Shared::TalkLeave,
        net::Progress::TalkSkip { lines, response } => Shared::TalkSkip { lines, response },
        net::Progress::PlayerChange { to, xp, karma, item, count } => Shared::PlayerChange { to, xp, karma, item, count },
        net::Progress::CharacterPart { .. } | net::Progress::CharSync { .. } | net::Progress::CharDelta { .. } | net::Progress::Intents { .. } | net::Progress::InvCheck { .. } | net::Progress::Gain { .. } | net::Progress::Hurt { .. } | net::Progress::LevelUp { .. } | net::Progress::Special { .. } => unreachable!("taken by online::characters"),
        net::Progress::TalkView { .. } => unreachable!("taken in parts by `progress`"),
    }
}

/// A [`Shared`] to send.
fn net_of(what: nvf_play::online::progress::Shared) -> net::Progress {
    use nvf_play::online::progress::Shared;
    match what {
        Shared::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy } => net::Progress::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy },
        Shared::HitCredit { to, target, weapon, part, dealt, critical, crippled, player } => net::Progress::HitCredit { to, target, weapon, part, dealt, critical, crippled, player },
        Shared::OnlineReward { to, quest, xp, caps, item, count } => net::Progress::OnlineReward { to, quest, xp, caps, item, count },
        Shared::TalkStart { npc } => net::Progress::TalkStart { npc },
        Shared::TalkChoose { index } => net::Progress::TalkChoose { index },
        Shared::TalkLeave => net::Progress::TalkLeave,
        Shared::TalkSkip { lines, response } => net::Progress::TalkSkip { lines, response },
        Shared::TalkView { .. } => unreachable!("sent in parts by `progress`"),
        Shared::PlayerChange { to, xp, karma, item, count } => net::Progress::PlayerChange { to, xp, karma, item, count },
    }
}

/// Where a reference is in this game's world, as [`net::NpcState::space`] tells it: its
/// interior cell, or the worldspace of its exterior cell; 0 when it has no cell.
fn space_of_ref(world: &fnv_sim::World, r: FormId) -> u32 {
    let cell = world.peek(r).and_then(|s| s.cell).or_else(|| world.placed.get(r).and_then(|p| p.cell));
    cell.map_or(0, |c| world.placed.world_of(c).map_or(c.0, |w| w.0))
}

/// Whether `reference` is one of the other players' puppets (never one of the world's).
fn is_puppet(reference: u32) -> bool {
    reference & 0xFFFF_FF00 == PUPPET_REF
}

/// Unlock what another player unlocked: a terminal is hacked, a door or container's lock
/// open. Whether it was still locked here.
fn unlock(sim: &mut nvf_play::sim::SimState, g: &mut fnv_game::Game, r: FormId, terminal: bool) -> bool {
    use fnv_game::terminal::Access;
    if terminal {
        return g.terminals.access.insert(r, Access::Hacked) != Some(Access::Hacked);
    }
    let locked = sim.world.get(r).ok().and_then(|s| s.lock.as_ref()).is_some_and(|l| l.locked);
    // Through the one write path of an object's state (online-server.md §26.50).
    replication::apply_world(&mut sim.world, r, &nvf_net::repl::Value::Lock { has: true, locked: false, level: 0 });
    locked
}

/// What `act` reads of a puppet: what it wears, whether it is marked a puppet and cloaked,
/// and where its head is told to look.
type Dressed = (Option<&'static PuppetEquipment>, Has<Puppet>, Has<crate::stealth_field::ForceCloak>, Option<&'static crate::head_look::LookOverride>);

/// How far ahead of a puppet's eyes the point its head looks at is (game units): far
/// enough that the place between two states does not turn the head.
const LOOK_AHEAD: f32 = 4096.0;

/// The point a player's view looks at, for its puppet's head (`head_look::LookAt::Point`):
/// straight ahead of its eyes along its heading and pitch.
fn look_point(s: &PlayerState) -> [f32; 3] {
    let (sy, cy) = s.yaw.sin_cos();
    let (sp, cp) = s.pitch.sin_cos();
    let eye = nvf_play::player::EYE_HEIGHT * if s.has(flag::SNEAKING) { 0.7 } else { 1.0 };
    [s.feet[0] + LOOK_AHEAD * sy * cp, s.feet[1] + LOOK_AHEAD * cy * cp, s.feet[2] + eye + LOOK_AHEAD * sp]
}

/// Make a drawn puppet do what its player's newest state says (module notes). A new
/// attack with a gun gives the gun, for the shot to be heard.
#[allow(clippy::too_many_arguments)]
fn act(
    commands: &mut Commands,
    e: Entity,
    reference: u32,
    p: &mut Peer,
    s: PlayerState,
    world: Option<&ActorWorld>,
    actors: &mut Query<(&mut Transform, Option<&mut Locomotion>), Without<crate::furniture::OnFurniture>>,
    holds: &mut Query<&mut WeaponHold>,
    dressed: &Query<Dressed>,
    fighters: &mut Fighters,
    attacks: &mut MessageWriter<PlayAttack>,
) -> Option<FormId> {
    let weapon = (s.weapon != 0).then_some(FormId(s.weapon));
    // The weapon's mods as its player's game says (§26.41): its modded model.
    let gear = Equipment { worn: s.worn().iter().map(|&w| FormId(w)).collect(), weapon, weapon_mods: if weapon.is_some() { s.weapon_mods } else { 0 } };
    if let Ok((worn, marked, cloaked, looks)) = dressed.get(e) {
        if !marked {
            commands.entity(e).insert(Puppet);
        }
        // Its head is the other player's: it looks where that player's view does, up and
        // down too (`look_point`, §26.112), never at whoever is near; down or lying on
        // the ground it is left to its animation.
        let look = (!s.has(flag::DOWN) && !s.has(flag::LYING)).then(|| crate::head_look::LookOverride(crate::head_look::LookAt::Point(look_point(&s))));
        match look {
            Some(at) if looks != Some(&at) => {
                commands.entity(e).remove::<crate::head_look::NoHeadLook>().insert(at);
            }
            None if !marked || looks.is_some() => {
                commands.entity(e).remove::<crate::head_look::LookOverride>().insert(crate::head_look::NoHeadLook);
            }
            _ => {}
        }
        // A Stealth Boy's field on it (§26.37): drawn see-through (`stealth_field`) while
        // its state says so, plain again once it does not.
        let cloak = s.more & nvf_net::net::more_flag::CLOAKED != 0 && !s.has(flag::DOWN);
        if cloak != cloaked {
            info!("online: player {reference:#010X} {}", if cloak { "cloaked: drawn see-through" } else { "no longer cloaked" });
            if cloak {
                commands.entity(e).insert(crate::stealth_field::ForceCloak);
            } else {
                commands.entity(e).remove::<crate::stealth_field::ForceCloak>();
            }
        }
        if worn.is_none_or(|w| w.0 != gear) {
            commands.entity(e).insert(PuppetEquipment(gear));
        }
    }
    let drawn = s.has(flag::DRAWN);
    let sneaking = s.has(flag::SNEAKING);
    if let Ok(mut hold) = holds.get_mut(e) {
        if hold.drawn != drawn {
            hold.drawn = drawn;
        }
    }
    if let Ok((_, Some(mut lo))) = actors.get_mut(e) {
        lo.set_sneaking(sneaking);
    }
    // New attacks and reloads: one each for whatever the counters went up by.
    let (attacked, reloaded) = match p.played {
        Some((a, r)) => (s.attacks != a, s.reloads != r),
        None => (false, false),
    };
    p.played = Some((s.attacks, s.reloads));
    // A player with a weapon out holds its aim, as that player's own body does in third
    // person (`player_body`): the aim's up and down forms bend the body with the view's
    // pitch whether Aim is held or not (§26.112). Before, a puppet aimed only while its
    // player held Aim or had just attacked, and stood level the rest of the time.
    let fighting = drawn;
    let sights = s.has(flag::SIGHTS);
    // The attack clips play only on an actor with an aim (attack_anims::start).
    fighters.set_puppet(reference, fighting.then_some(PuppetPose { pitch: s.pitch, weapon, sights, crouched: sneaking }));
    if !fighting {
        return None;
    }
    let melee = is_melee(world, weapon);
    if attacked {
        let power = match s.attack_kind {
            attack::POWER => Some(Power::Normal),
            attack::POWER_FORWARD => Some(Power::Forward),
            attack::POWER_BACK => Some(Power::Back),
            attack::POWER_LEFT => Some(Power::Left),
            attack::POWER_RIGHT => Some(Power::Right),
            _ => None,
        };
        let swing = (melee && power.is_none()).then(SwingPick::default);
        attacks.write(PlayAttack { actor: reference, weapon, melee, sights: sights && !melee, kind: Move::Attack, power: power.filter(|_| melee), swing });
    }
    if reloaded && !melee {
        attacks.write(PlayAttack { actor: reference, weapon, melee: false, sights: false, kind: Move::Reload, power: None, swing: None });
    }
    weapon.filter(|_| attacked && !melee)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §26.179: a player's window is named by its server and its character, never by the
    /// player's number on the wire.
    #[test]
    fn a_players_window_is_named_by_its_server_and_character() {
        assert_eq!(player_title(false, "Mojave", "Pavel"), "NVForever Online (joining)");
        assert_eq!(player_title(true, "", ""), "NVForever Online");
        assert_eq!(player_title(true, " Mojave ", ""), "NVForever Online - Mojave");
        assert_eq!(player_title(true, "Mojave", "Pavel"), "NVForever Online - Mojave - Pavel");
    }

    /// §26.112: the point a puppet's head looks at is ahead of its player's eyes along the
    /// heading, and above or below them by the view's pitch.
    #[test]
    fn a_puppets_head_looks_along_its_players_view() {
        let mut s = PlayerState::at(Place::Interior(1), [100.0, 200.0, 50.0], std::f32::consts::FRAC_PI_2);
        let eye = 50.0 + nvf_play::player::EYE_HEIGHT;
        let level = look_point(&s);
        assert!((level[0] - (100.0 + LOOK_AHEAD)).abs() < 0.5 && (level[1] - 200.0).abs() < 0.5 && (level[2] - eye).abs() < 0.01, "{level:?}");
        s.pitch = 0.5;
        let up = look_point(&s);
        assert!((up[2] - (eye + LOOK_AHEAD * 0.5f32.sin())).abs() < 0.5 && up[0] < level[0], "{up:?}");
        s.pitch = -0.5;
        assert!(look_point(&s)[2] < eye - 1000.0);
        s.flags = flag::SNEAKING;
        s.pitch = 0.0;
        assert!(look_point(&s)[2] < eye);
    }

    /// Stage 5 (§26.47): a player's command heard while the server's world (or its scripts)
    /// is loading waits in its queue for it, rather than being taken and dropped: a take
    /// from a container, a barter, a respawn's ask and a drop. Before, the stash's, the
    /// trades' and the lives' systems took their queue first and then found no world.
    #[test]
    fn a_command_heard_while_the_world_loads_waits_for_it() {
        use bevy::ecs::system::RunSystemOnce;
        use nvf_net::repl;
        let mut st = OnlineState::new(0, "server".into());
        st.link = Some(Link::new(Session::host(0).expect("a UDP port of this PC")));
        st.repl.stash_in.push((SessionId::new(1, 1), repl::Stash::Take { serial: 1, container: 0xFF00_0100, item: 0x0F, count: 3 }));
        st.repl.trade_in.push((SessionId::new(1, 1), repl::Trade::Craft { serial: 2, recipe: 0x0001_0000, times: 1, uses: vec![(0x0F, 1)], makes: vec![(0x0001_5169, 1)] }));
        st.repl.life_in.push((SessionId::new(1, 1), repl::Life::Respawn { choice: 0 }));
        let mut world = World::new();
        world.insert_resource(st);
        world.insert_resource(Sessions::default());
        world.insert_resource(PersistenceQueue::default());
        world.insert_resource(ServerCharacters::default());
        world.insert_resource(ServerChecks::default());
        let mut srepl = ServerReplication::default();
        srepl.stream.loose_in.push((SessionId::new(1, 1), repl::Loose::Took { serial: 3, reference: 0xFF00_0200 }));
        world.insert_resource(srepl);
        // The stash's asks who a faction's safe opens to.
        world.insert_resource(server::factions::Factions::default());
        world.insert_resource(Time::<()>::default());
        // No `SimState` and no scripts: the world is loading.
        world.run_system_once(server::stash::share_containers_server).expect("the stash's system runs");
        world.run_system_once(server::trade::trades_server).expect("the trades' system runs");
        world.run_system_once(server::life::lives_server).expect("the lives' system runs");
        world.run_system_once(server::replication::loose_server).expect("the drops' system runs");
        let r = &world.resource::<OnlineState>().repl;
        let loose = world.resource::<ServerReplication>().stream.loose_in.len();
        assert_eq!((r.stash_in.len(), r.trade_in.len(), r.life_in.len(), loose), (1, 1, 1, 1), "every command still waits");
    }

    /// Stage 5 (§26.47): the server's systems and a player's game's, each with the phases and
    /// the systems both run, build as a schedule of their own: no cycle in the phases' order,
    /// no system in two phases, no order said against a phase that contradicts it.
    #[test]
    fn each_roles_schedule_builds_in_its_phases() {
        for (role, add) in [("server", server::add as fn(&mut App)), ("player", client::add as fn(&mut App))] {
            let mut app = App::new();
            configure_phases(&mut app);
            add_shared(&mut app);
            add(&mut app);
            let world = app.world_mut();
            // Taken out: building it may look the world's schedules up, which a debug build
            // of the engine refuses while they are in use.
            let mut update = world.resource_mut::<bevy::ecs::schedule::Schedules>().remove(Update).expect("the Update schedule");
            let built = update.initialize(world).map(|_| ());
            assert!(built.is_ok(), "the {role}'s schedule: {built:?}");
        }
    }

    /// An online server's players hear those near them in the same place, and nobody in
    /// another place (P4).
    #[test]
    fn players_hear_those_near_them_in_their_place() {
        let strip = Place::Exterior(0x0013_B308);
        let mojave = Place::Exterior(0xDA726);
        let saloon = Place::Interior(0x0001_0000);
        let players = [(1, mojave, [0.0, 0.0, 0.0]), (2, mojave, [5000.0, 0.0, 0.0]), (3, mojave, [20000.0, 0.0, 0.0]), (4, strip, [0.0, 0.0, 0.0]), (5, saloon, [0.0, 0.0, 0.0])];
        let h = hearing(&players);
        assert_eq!(h[&1], vec![2]);
        assert_eq!(h[&2], vec![1]);
        assert!(h[&3].is_empty(), "too far");
        assert!(h[&4].is_empty() && h[&5].is_empty(), "alone in their places");
    }

    /// s182: a joining guest's own quests are held from the host's welcome until it is
    /// flagged a guest (Dead Money's MQ00 moved it out of the bunker on that first frame);
    /// a plain game, or one already a guest (the flag's own hold), or one whose link is
    /// gone, holds nothing here.
    #[test]
    fn a_joining_guest_runs_no_world_logic_before_the_guest_flag() {
        use super::holds_joining_world;
        assert!(holds_joining_world(true, false, true), "welcomed, not yet flagged a guest");
        assert!(!holds_joining_world(false, false, true), "not welcomed yet");
        assert!(!holds_joining_world(true, true, true), "flagged a guest once: follow_npcs holds it");
        assert!(!holds_joining_world(true, false, false), "the link is gone or a host's");
    }

    /// Item 204d: a host sends an actor it draws but is still putting on its cross at
    /// once as on it, not as off; one getting off is sent as off at once, as before.
    #[test]
    fn a_host_sends_one_being_put_on_as_on() {
        let cross = 0x0013_75D8;
        assert_eq!(sent_furniture(None, Some(cross)), (cross, true));
        assert_eq!(sent_furniture(None, None), (0, false));
        assert_eq!(sent_furniture(Some((cross, true, false)), None), (cross, true));
        assert_eq!(sent_furniture(Some((cross, false, false)), None), (cross, false));
        assert_eq!(sent_furniture(Some((cross, true, true)), Some(cross)), (0, false));
    }

    /// Item 204d: a new host's first states with no furniture leave a guest's actor on
    /// the furniture it is on here; once that hold is over, or with the host's furniture,
    /// the host's word goes.
    #[test]
    fn a_new_hosts_first_states_keep_a_guest_on_its_furniture() {
        let cross = 0x0013_75D8;
        assert_eq!(furniture_here(None, true, Some(cross)), Some((cross, true)));
        assert_eq!(furniture_here(None, false, Some(cross)), None);
        assert_eq!(furniture_here(None, true, None), None);
        assert_eq!(furniture_here(Some((0x0010_6192, false)), true, Some(cross)), Some((0x0010_6192, false)));
    }

    fn speech(speaker: u32, target: Option<u32>, remaining: f64) -> fnv_game::game::Speech {
        let mut s = lines_in(&[net::LineView { speaker, target: 0, topic: 0x10, info: 0x11, remaining: 1.0, flags: 0, conversation: 0 }], 0.0, None).remove(0);
        s.target = target.map(FormId);
        s.remaining = remaining;
        s.remote = false;
        s
    }

    /// A script's move of one of the host's NPCs is drawn as a jump at its time, not a
    /// slide; a walk is blended (item 187: Kimball's MoveToMarkerWithFade slid on a
    /// guest at 1069 units/s).
    /// Two of an NPC's states heard in one frame (one came late) are blended over time,
    /// not put on at once: the Nipton survivor running about 516 units/s snapped 48-56
    /// units on a guest (laptop ship run of s187-nipton).
    #[test]
    fn npc_states_heard_in_one_frame_are_blended_not_snapped() {
        let state = |x: f32| net::NpcState { reference: 0x0013_49B6, feet: [x, 0.0, 0.0], heading: 0.0, pitch: 0.0, flags: 0, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space: 7, health: nvf_net::net::HEALTH_UNKNOWN };
        let mut t = NpcTrack::default();
        t.heard(0.0, state(0.0));
        // The next round's state is late: it comes with the one after, in one frame.
        t.heard(0.2, state(52.0));
        t.heard(0.2, state(104.0));
        assert!(t.samples[2].0 > t.samples[1].0, "spaced: {:?}", t.samples.iter().map(|s| s.0).collect::<Vec<_>>());
        // Drawn frame by frame (60 fps) across them, no frame's step is longer than the run's.
        let mut last = t.pose(0.0, 516.0 * NPC_RUN_ROOM).unwrap().0[0];
        let mut at = 0.0;
        while at < 0.4 {
            at += 1.0 / 60.0;
            let x = t.pose(at, 516.0 * NPC_RUN_ROOM).unwrap().0[0];
            assert!(x - last < 48.0, "put {} units on at {at}", x - last);
            last = x;
        }
        assert_eq!(last, 104.0);
        // States on time keep the times they came at.
        let mut ok = NpcTrack::default();
        for k in 0..4 {
            ok.heard(k as f32 * 0.1, state(k as f32 * 52.0));
        }
        assert!(ok.samples.iter().enumerate().all(|(k, s)| (s.0 - k as f32 * 0.1).abs() < 1e-6));
    }

    /// A Dead Horse running about 430 units/s far from the guest, its poses sent at 3 Hz
    /// (every 6 or 7 ticks of 0.05 s): drawn frame by frame, it runs on every frame and
    /// is never held still and put 131-166 units on (laptop deadhorse-look 74bac664).
    #[test]
    fn a_far_npc_sent_at_three_hz_runs_smoothly() {
        let state = |x: f32| net::NpcState { reference: 0x0100_B824, feet: [x, 0.0, 0.0], heading: 0.0, pitch: 0.0, flags: npc_flag::MOVING, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space: 7, health: nvf_net::net::HEALTH_UNKNOWN };
        let run = 430.0;
        let top = run * NPC_RUN_ROOM;
        let mut t = NpcTrack::default();
        let (mut now, mut next_sent, mut ticks) = (0.0f32, 0.0f32, 0u32);
        let mut last: Option<f32> = None;
        while now < 6.0 {
            if now >= next_sent {
                // As `replication` pushes a pose: stamped when it came.
                t.samples.push_back((now, state(now * run)));
                while t.samples.len() > 8 {
                    t.samples.pop_front();
                }
                ticks += 1;
                next_sent += if ticks % 2 == 0 { 0.30 } else { 0.35 };
            }
            t.delay = eased_delay(t.delay, t.spacing(), 1.0 / 60.0);
            let x = t.pose(now - t.delay, top).unwrap().0[0];
            if let (Some(l), true) = (last, now > 1.5) {
                let step = x - l;
                assert!(step < 48.0, "put {step:.0} units on at {now:.2} s (delay {:.2})", t.delay);
                assert!(step > 0.0, "held still at {now:.2} s (delay {:.2})", t.delay);
            }
            last = Some(x);
            now += 1.0 / 60.0;
        }
        // Its delay settled at one and a half of its rounds.
        assert!((t.delay - 0.325 * NPC_DELAY_ROUNDS).abs() < 0.05, "delay {}", t.delay);
    }

    /// Running on as it goes far from the guest: its poses come at 10 Hz, then at 3 Hz.
    /// Drawn frame by frame, no frame puts it more than a few frames' run on, and it is
    /// not held still (laptop deadhorse-look d7992be2: 22-65 unit steps every 0.35 s).
    #[test]
    fn an_npc_whose_poses_slow_down_runs_on_smoothly() {
        let state = |x: f32| net::NpcState { reference: 0x0100_B824, feet: [x, 0.0, 0.0], heading: 0.0, pitch: 0.0, flags: npc_flag::MOVING, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space: 7, health: nvf_net::net::HEALTH_UNKNOWN };
        let run = 430.0;
        let mut t = NpcTrack::default();
        let (mut now, mut next_sent) = (0.0f32, 0.0f32);
        let mut last: Option<f32> = None;
        let mut biggest = 0.0f32;
        while now < 8.0 {
            if now >= next_sent {
                t.samples.push_back((now, state(now * run)));
                while t.samples.len() > 8 {
                    t.samples.pop_front();
                }
                next_sent += if now < 3.0 { 0.1 } else { 0.35 };
            }
            t.delay = eased_delay(t.delay, t.spacing(), 1.0 / 60.0);
            let x = t.pose(now - t.delay, run * NPC_RUN_ROOM).unwrap().0[0];
            if let (Some(l), true) = (last, now > 0.5) {
                biggest = biggest.max((x - l).abs());
                assert!(x - l > -1.0, "went back {:.0} units at {now:.2} s", l - x);
            }
            last = Some(x);
            now += 1.0 / 60.0;
        }
        // A frame's run is 7 units; a correction when a pose comes stays far under the
        // 48 units a frame that count as a placement.
        assert!(biggest < 24.0, "largest step {biggest:.0}");
    }

    #[test]
    fn the_delay_eases_to_its_rounds_within_bounds() {
        // First drawn: at once.
        assert_eq!(eased_delay(0.0, 0.1, 1.0 / 60.0), NPC_DELAY);
        assert_eq!(eased_delay(0.0, 2.0, 1.0 / 60.0), NPC_DELAY_MAX);
        // From 10 Hz to 3 Hz: a sixtieth of the way in a frame, all of it in a second.
        let d = eased_delay(NPC_DELAY, 0.35, 1.0 / 60.0);
        assert!(d > NPC_DELAY && d < NPC_DELAY + 0.01, "{d}");
        assert!((eased_delay(NPC_DELAY, 0.35, NPC_DELAY_EASE) - 0.525).abs() < 1e-4);
        // The far actor's 3 Hz rounds are no gap.
        const { assert!(NPC_GAP > 0.35 * 1.5) };
    }

    #[test]
    fn an_npc_moved_by_a_script_jumps_and_a_walking_one_is_blended() {
        let state = |x: f32, space: u32| net::NpcState { reference: 0x0012_FCD2, feet: [x, 0.0, 0.0], heading: 0.0, pitch: 0.0, flags: 0, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space, health: nvf_net::net::HEALTH_UNKNOWN };
        let track = |a: (f32, f32, u32), b: (f32, f32, u32)| NpcTrack { samples: [(a.0, state(a.1, a.2)), (b.0, state(b.1, b.2))].into(), ..NpcTrack::default() };
        // A walk: 30 units in a round, half way at half the time.
        let walk = track((0.0, 0.0, 7), (0.1, 30.0, 7));
        assert!((walk.pose(0.05, NPC_JUMP_SPEED).unwrap().0[0] - 15.0).abs() < 0.01);
        // A move of 1000 units in a round: where it was, then where it went.
        let moved = track((0.0, 0.0, 7), (0.1, 1000.0, 7));
        assert_eq!(moved.pose(0.05, NPC_JUMP_SPEED).unwrap().0[0], 0.0);
        // Not sent for a while (faded out) and 1000 units on: no slide either.
        let faded = track((0.0, 0.0, 7), (2.0, 1000.0, 7));
        assert_eq!(faded.pose(1.0, NPC_JUMP_SPEED).unwrap().0[0], 0.0);
        // 140 units in a round (1400 units/s) by one that runs 450: a jump; by one
        // that runs 955 (a cazador): its run, blended.
        let enabled = track((0.0, 0.0, 7), (0.1, 140.0, 7));
        assert_eq!(enabled.pose(0.05, 450.0 * NPC_RUN_ROOM).unwrap().0[0], 0.0);
        assert!((enabled.pose(0.05, 955.0 * NPC_RUN_ROOM).unwrap().0[0] - 70.0).abs() < 0.01);
        // Into another space: no blend across.
        let door = track((0.0, 0.0, 7), (0.1, 10.0, 8));
        assert_eq!(door.pose(0.05, NPC_JUMP_SPEED).unwrap().0[0], 0.0);
    }

    /// The host's lines reach a guest as the host says them: its player is the host's
    /// puppet there, a guest's actor that guest's player (or its puppet on another
    /// guest); a line by an actor the host's scripts made is not sent; the time left
    /// counts down from when they came.
    #[test]
    fn the_hosts_lines_reach_a_guest_with_its_people() {
        let stand_in = FormId(0xFF00_0812);
        let mut scene = speech(0x0010_4C3A, Some(0x0010_4C1D), 4.0);
        scene.conversation = Some(3);
        scene.say_to = true;
        let hello = speech(0x0010_4C3A, Some(FormId::PLAYER_REF.0), 2.0);
        let to_guest = speech(0x0010_4C1D, Some(stand_in.0), 1.0);
        let made = speech(0xFF00_0900, None, 5.0);
        let mut own_remote = speech(0x0010_4C1D, None, 5.0);
        own_remote.remote = true;
        let out = lines_out(&[scene.clone(), hello, to_guest, made, own_remote], |r| (r == stand_in).then_some(1));
        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!((out[1].target, out[2].target), (net::LineView::HOST, net::LineView::guest(1)));
        // On guest 1, half a second later.
        let heard = lines_in(&out, 0.5, Some(1));
        assert_eq!(heard.len(), 3);
        assert!(heard.iter().all(|s| s.remote));
        assert_eq!((heard[0].speaker, heard[0].target, heard[0].conversation, heard[0].say_to), (scene.speaker, scene.target, Some(3), true));
        assert!((heard[0].remaining - 3.5).abs() < 1e-6);
        assert_eq!(heard[1].target, Some(FormId(PUPPET_REF)));
        assert_eq!(heard[2].target, Some(FormId::PLAYER_REF));
        // On guest 2, the line to guest 1 is to another player; past its end, gone.
        let other = lines_in(&out, 0.5, Some(2));
        assert_eq!(other[2].target, Some(FormId(ANOTHER_PLAYER)));
        assert_eq!(lines_in(&out, 1.5, Some(2)).len(), 2);
        assert!(lines_in(&out, 4.5, Some(2)).is_empty());
        // A player's voice goes by the voice table, not here: the host's own lines and its
        // stand-in for a guest are not sent as speakers (item 106).
        let host_grunt = speech(FormId::PLAYER_REF.0, None, 1.0);
        let stand_in_line = speech(stand_in.0, None, 1.0);
        assert!(lines_out(&[host_grunt, stand_in_line], |r| (r == stand_in).then_some(1)).is_empty());
    }

    fn placed(id: u32, disabled: bool) -> fnv_sim::refs::PlacedRef {
        fnv_sim::refs::PlacedRef {
            id: FormId(id), sig: *b"REFR", edid: None, base: FormId(0x1F), cell: None, stored_in: None, plugin: 0,
            flags: if disabled { fnv_sim::refs::FLAG_INITIALLY_DISABLED } else { 0 },
            in_persistent_group: false, pos: [0.0; 3], rot: [0.0; 3], scale: None, count: None, ammo: None,
            health: None, owner: None, ignored_by_sandbox: false, lock: None, teleport: None, enable_parent: None, linked: None,
            patrol_idle: None, patrol_topic: None, merchant_container: None, marker_reputation: None,
            open_by_default: false, primitive: None, activate_parents: Vec::new(), parent_activate_only: false,
            prompt: None, radiation: None, radius: None, encounter_zone: None, level_modifier: None, map_marker: None, radio: None,
        }
    }

    /// The host's world's presence reaches a guest's (module notes): the host's own flags
    /// that differ from the plugins' (Sunny's bottles, enabled by their disabled parent
    /// marker; a crate it disabled) are taken; once the whole list is in, what only the
    /// guest's game changed (its own done quest's sign) takes the plugins' flag again,
    /// except what is skipped (the NPCs the host draws); leaving puts it all back.
    #[test]
    fn the_hosts_world_presence_wins_on_a_guest() {
        const BOTTLE: u32 = 0x0010_A202;
        const PARENT: u32 = 0x0016_8A92;
        const CRATE: u32 = 0x0010_0001;
        const SIGN: u32 = 0x0010_0002;
        const GECKO: u32 = 0x0010_0003;
        let mut table = fnv_sim::RefTable::default();
        let mut bottle = placed(BOTTLE, false);
        bottle.enable_parent = Some(fnv_sim::refs::EnableParent { reference: FormId(PARENT), opposite: false, pop_in: false });
        for p in [bottle, placed(PARENT, true), placed(CRATE, false), placed(SIGN, true), placed(GECKO, true)] {
            table.refs.insert(p.id, p);
        }
        let forms = fnv_sim::FormStore::default();
        let mut host = fnv_sim::World::new(&forms, &table, Default::default());
        host.set_enabled(FormId(PARENT), true).unwrap();
        host.set_enabled(FormId(CRATE), false).unwrap();
        let _ = host.get(FormId(BOTTLE)).unwrap();
        let list = presence_of(&host, Flag::Enabled);
        assert_eq!(list, vec![(CRATE, false), (PARENT, true)]);

        let mut guest = fnv_sim::World::new(&forms, &table, Default::default());
        guest.set_enabled(FormId(SIGN), true).unwrap();
        guest.set_enabled(FormId(GECKO), true).unwrap();
        assert!(!guest.is_enabled(FormId(BOTTLE)).unwrap());
        let mut heard = HostPresence::default();
        heard.hear(1, 0, 1, list);
        let skip = |r: FormId| r == FormId(GECKO);
        let mut was = HashMap::new();
        let flipped = follow_presence(&mut guest, Flag::Enabled, &std::mem::take(&mut heard.fresh), &skip, &mut was);
        assert_eq!(flipped.len(), 2);
        assert!(guest.is_enabled(FormId(BOTTLE)).unwrap(), "the bottles come with their parent");
        // Their collision is asked for too (owner playtest 2026-11-22: a guest's shots
        // went through bottles drawn with no body).
        let mut told = with_enable_children(&table, flipped);
        told.sort();
        assert_eq!(told, vec![FormId(CRATE), FormId(BOTTLE), FormId(PARENT)]);
        assert!(!guest.is_enabled(FormId(CRATE)).unwrap());
        assert_eq!(undo_own_presence(&mut guest, Flag::Enabled, &heard.whole.take().unwrap(), &skip, &mut was).len(), 1);
        assert!(!guest.is_enabled(FormId(SIGN)).unwrap());
        assert!(guest.is_enabled(FormId(GECKO)).unwrap(), "skipped");
        // Leaving online: as it was.
        for (r, on) in was.drain() {
            guest.set_enabled(r, on).unwrap();
        }
        assert!(guest.is_enabled(FormId(SIGN)).unwrap() && guest.is_enabled(FormId(CRATE)).unwrap() && !guest.is_enabled(FormId(BOTTLE)).unwrap());
    }

    /// Queue item 201, the owner's case: a guest whose own game finished Ghost Town
    /// Gunfight (the Powder Gangers killed, and disabled as the plugin places them) joins
    /// a host mid-quest. The ganger the host has alive and drawn here is up again and
    /// enabled on the guest; one dead on the host is left to the deaths (dead here too);
    /// one the host disabled is not brought back.
    #[test]
    fn a_guests_own_dead_gangers_are_alive_as_in_the_hosts_world() {
        const CELL: u32 = 0x0010_C000;
        const ALIVE: u32 = 0x0010_4C70;
        const KILLED: u32 = 0x0010_4C72;
        const GONE: u32 = 0x0010_4C73;
        const UNPLACED: u32 = 0x0010_4C75;
        let mut table = fnv_sim::RefTable::default();
        for (id, disabled) in [(FormId::PLAYER_REF.0, false), (ALIVE, true), (KILLED, true), (GONE, true), (UNPLACED, true)] {
            let mut p = placed(id, disabled);
            p.cell = Some(FormId(CELL));
            table.refs.insert(p.id, p);
        }
        let forms = fnv_sim::FormStore::default();
        let mut world = fnv_sim::World::new(&forms, &table, Default::default());
        let _ = world.get(FormId::PLAYER_REF).unwrap();
        let empty = crate::outfits::tests::empty_world_data();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
        let json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let functions = fnv_script::FunctionTable::load(&path).unwrap();
        let no_refs: &'static fnv_sim::RefTable = Box::leak(Box::default());
        let no_forms: &'static fnv_sim::FormStore = Box::leak(Box::default());
        let data: &'static fnv_game::GameData = Box::leak(Box::new(fnv_game::GameData::build(empty.lo, empty.schema, functions, &json, no_refs)));
        let mut g = fnv_game::Game::new(data, fnv_sim::World::new(no_forms, no_refs, Default::default()), Default::default());
        // The guest's own game: every ganger killed.
        for r in [ALIVE, KILLED, GONE, UNPLACED] {
            g.extra.entry(FormId(r)).or_default().dead = true;
        }
        let sample = |r: u32, flags: u8| net::NpcState { reference: r, feet: [10.0, 20.0, 30.0], heading: 0.0, pitch: 0.0, flags, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: true, space: 0, health: nvf_net::net::HEALTH_UNKNOWN };
        let mut npcs = HashMap::new();
        for (r, flags) in [(ALIVE, 0), (KILLED, npc_flag::DEAD), (GONE, 0)] {
            let mut t = NpcTrack::default();
            t.samples.push_back((10.0, sample(r, flags)));
            npcs.insert(r, t);
        }
        // One the host drew this frame, its body not put where it stands yet: at the origin.
        let mut t = NpcTrack::default();
        t.samples.push_back((10.0, net::NpcState { feet: [0.0; 3], ..sample(UNPLACED, 0) }));
        npcs.insert(UNPLACED, t);
        let host_disabled = HashSet::from([GONE]);
        let enabled = place_like_host(&mut world, &mut g, &npcs, &host_disabled, 5.0, 10.2);
        assert_eq!(enabled, vec![FormId(ALIVE)]);
        assert!(world.is_enabled(FormId(ALIVE)).unwrap() && !g.is_dead(FormId(ALIVE)), "alive and drawn as in the host's world");
        assert!(!world.is_enabled(FormId(KILLED)).unwrap() && g.is_dead(FormId(KILLED)), "dead on the host: left to the deaths");
        assert!(!world.is_enabled(FormId(GONE)).unwrap(), "the host disabled it");
        assert!(!world.is_enabled(FormId(UNPLACED)).unwrap() && g.is_dead(FormId(UNPLACED)), "a sample at the origin is no place: left for the next");
        // Revived where the host has it, not where the corpse (or nothing) put it here.
        assert_eq!(world.peek(FormId(ALIVE)).map(|s| s.pos), Some([10.0, 20.0, 30.0]), "stands up at the host's feet");
    }

    /// The host's doors reach a guest's: a door the host opened opens, one only the
    /// guest's game opened closes again, except the one its player just used; a load door
    /// takes no part.
    #[test]
    fn the_hosts_doors_win_on_a_guest() {
        const OPENED: u32 = 0x0010_0D01;
        const OWN: u32 = 0x0010_0D02;
        const USED: u32 = 0x0010_0D03;
        const LOAD: u32 = 0x0010_0D04;
        let mut table = fnv_sim::RefTable::default();
        let mut load = placed(LOAD, false);
        load.teleport = Some(fnv_sim::refs::Teleport { door: FormId(0x0010_0D05), pos: [0.0; 3], rot: [0.0; 3], no_alarm: false });
        for p in [placed(OPENED, false), placed(OWN, false), placed(USED, false), load] {
            table.refs.insert(p.id, p);
        }
        let forms = fnv_sim::FormStore::default();
        let mut host = fnv_sim::World::new(&forms, &table, Default::default());
        host.get(FormId(OPENED)).unwrap().open = true;
        host.get(FormId(LOAD)).unwrap().open = true;
        let list = presence_of(&host, Flag::Open);
        assert_eq!(list, vec![(OPENED, true)]);

        let mut guest = fnv_sim::World::new(&forms, &table, Default::default());
        guest.get(FormId(OWN)).unwrap().open = true;
        guest.get(FormId(USED)).unwrap().open = true;
        let mut heard = HostPresence::default();
        heard.hear(1, 0, 1, list);
        let skip = |r: FormId| r == FormId(USED);
        let mut was = HashMap::new();
        assert_eq!(follow_presence(&mut guest, Flag::Open, &std::mem::take(&mut heard.fresh), &skip, &mut was).len(), 1);
        assert_eq!(undo_own_presence(&mut guest, Flag::Open, &heard.whole.take().unwrap(), &skip, &mut was).len(), 1);
        let open = |r: u32| door_open(&guest, FormId(r)).unwrap();
        assert!(open(OPENED) && !open(OWN) && open(USED));
        assert_eq!(door_open(&guest, FormId(LOAD)), None, "a load door");
    }

    /// A guest has the host's whole list only once every page of one serial came; a new
    /// serial starts again.
    #[test]
    fn the_whole_presence_list_is_every_page_of_one_serial() {
        let mut p = HostPresence::default();
        p.hear(4, 0, 2, vec![(1, true)]);
        assert!(p.whole.is_none());
        p.hear(5, 1, 2, vec![(2, true)]);
        assert!(p.whole.is_none(), "another serial");
        p.hear(5, 0, 2, vec![(3, false)]);
        assert_eq!(p.whole.take(), Some(HashSet::from([2, 3])));
        assert_eq!(p.fresh.len(), 3);
    }

    /// A guest hides its own actors near the host that the host's world does not draw;
    /// not the host's NPCs, not those far off, not the other players' puppets.
    #[test]
    fn what_the_host_does_not_have_near_it_is_hidden() {
        let host = [1000.0, 1000.0, 50.0];
        let drawn = [
            (0x0010_4C3A, [1100.0, 900.0, 0.0]),
            (0x0010_4C1D, [1200.0, 1000.0, 0.0]),
            (0x0010_5000, [9000.0, 1000.0, 0.0]),
            (PUPPET_REF, [1000.0, 1000.0, 50.0]),
            (0xFF00_0123, [1000.0, 1500.0, 0.0]),
        ];
        let heard: HashSet<u32> = [0x0010_4C3A].into();
        let hidden = not_in_hosts_world(&drawn, &heard, host, Near::Cells(1));
        assert_eq!(hidden, [0x0010_4C1D, 0xFF00_0123].into());
    }

    /// Online (§26.144): every actor of a player's own in the square of cells the server
    /// sends it the NPCs of is hidden when the server did not send it, not only those
    /// within 3,000 units: one 9,000 units off was drawn where this game had it, a
    /// copy the server's world did not have there, and went when the player came near.
    #[test]
    fn what_the_server_does_not_send_in_its_square_is_hidden() {
        // The player in cell (0, 0); the square runs over cells -2..=2.
        let me = [100.0, 100.0, 0.0];
        let drawn = [
            (0x0010_4C3A, [9000.0, 0.0, 0.0]),      // cell (2, 0), sent: kept
            (0x0010_4C1D, [9000.0, 9000.0, 0.0]),   // cell (2, 2), not sent: hidden
            (0x0010_4C1E, [-8000.0, 500.0, 0.0]),   // cell (-2, 0), not sent: hidden
            (0x0010_4C1F, [12_400.0, 0.0, 0.0]),    // cell (3, 0): outside the square
            (PUPPET_REF, [200.0, 100.0, 0.0]),
        ];
        let heard: HashSet<u32> = [0x0010_4C3A].into();
        assert_eq!(not_in_hosts_world(&drawn, &heard, me, Near::Cells(AREA_CELLS)), [0x0010_4C1D, 0x0010_4C1E].into());
        // A whole interior: everything not sent.
        assert_eq!(not_in_hosts_world(&drawn, &heard, me, Near::Whole), [0x0010_4C1D, 0x0010_4C1E, 0x0010_4C1F].into());
    }

    #[test]
    fn a_hit_round_trips_and_fits_a_packet() {
        let limb = fnv_game::combat::LimbHit { condition: 27, health_percent: 15.5, damage: 33.25, points: true };
        use fnv_combat::damage::{Affine, ArmourIn};
        let armour = ArmourIn {
            raw: 40.5,
            floor_base: 23.0,
            part_mult: 2.0,
            dt_mod: Affine { mul: 1.0, add: -15.0 },
            dr_mod: Affine { mul: 2.0, add: 0.0 },
            dt_ignored: 10.0,
            ignores_armour: false,
            resisted: true,
            miss: false,
        };
        for h in [
            RelayedHit { target: FormId(0x0010_4C3A), dealt: 12.5, weapon: Some(FormId(0x0E3778)), location: 2, critical: true, limb: Some(limb), armour: Some(armour), taken: false, blast_at: None },
            RelayedHit { target: FormId(7), dealt: 0.0, weapon: None, location: -1, critical: false, limb: None, armour: None, taken: false, blast_at: Some([120.5, -3.25, 4096.0]) },
            RelayedHit { target: FormId(7), dealt: 9.25, weapon: Some(FormId(0x0E3778)), location: 1, critical: false, limb: None, armour: None, taken: true, blast_at: None },
        ] {
            let b = encode_hit(&h);
            assert!(b.len() <= net::HIT_MAX);
            let back = decode_hit(&b).unwrap();
            assert_eq!(format!("{back:?}"), format!("{h:?}"));
            // And as it goes to a guest, with who dealt it.
            for by in [Some(FormId(0x0015_A797)), None] {
                let b = encode_hurt(by, &h);
                assert!(b.len() <= net::HIT_MAX);
                let (who, back) = decode_hurt(&b).unwrap();
                assert_eq!((who, format!("{back:?}")), (by, format!("{h:?}")));
            }
        }
        assert!(decode_hit(&[1, 2, 3]).is_none());
        assert!(decode_hurt(&[1, 2]).is_none());
    }

    #[test]
    fn a_look_round_trips_and_fits_a_packet() {
        let l = Look {
            race: FormId(0x19),
            female: true,
            hair: Some(FormId(0x0004_2A1B)),
            hair_color: Some([120, 80, 40]),
            eyes: None,
            head_parts: vec![FormId(0x1234)],
            fggs: (0..50).map(|i| i as f32 * 0.1).collect(),
            fgga: vec![-0.5; 30],
            fgts: (0..50).map(|i| -(i as f32)).collect(),
        };
        let name = "Ñ".repeat(40);
        let head = r"interface\icons\message icons\glow_message_vaultboy_ninja.dds";
        let b = encode_look(Some(&l), &name, head);
        assert!(b.len() <= net::LOOK_MAX, "{} bytes", b.len());
        // Cut to whole characters within NAME_MAX bytes.
        assert_eq!(decode_look(&b), Some((Some(l.clone()), "Ñ".repeat(NAME_MAX / 2), head.to_string())));
        assert_eq!(decode_look(&encode_look(None, "", "")), Some((None, String::new(), String::new())));
        assert_eq!(decode_look(&encode_look(None, "Cass", "")), Some((None, "Cass".into(), String::new())));
        // A look from a game that sends no name.
        assert_eq!(decode_look(&look_only(Some(&l))), Some((Some(l), String::new(), String::new())));
        assert_eq!(decode_look(&b[..b.len() - 1]), None);
        assert_eq!(decode_look(&[9]), None);
    }
}
