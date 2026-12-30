//! The online wire: one UDP socket, a host (an online server) and up to its cap of guests
//! (its players: [`Session::set_max_guests`], at most [`MAX_GUESTS`]).
//!
//! **Interest (online-server.md P4).** The host passes a guest's state, look and
//! animations on only to the guests the game says hear it ([`Session::set_interest`]: the
//! players near it); every guest hears the host. The host's list of names
//! ([`Msg::Names`], in pages of [`NAMES_PAGE`]) is the roster: a guest keeps every player
//! on it as present, so one it does not hear is not taken for lost.
//!
//! The host is the hub: each game sends its own player's [`PlayerState`] to the host
//! [`SEND_HZ`] times a second, and the host passes every guest's state on to the other
//! guests along with its own (peer 0). Nothing here knows about Bevy.
//!
//! **Dropouts are not disconnects.** A peer that goes quiet for [`LOST_AFTER`] is only
//! *lost*: its slot, id and player stay, and it is dropped only after [`GRACE`]. A guest
//! that stops hearing the host keeps sending Hello with its session token, and the host
//! gives a known token its old id back, from whatever address it now comes from (a
//! Wi-Fi blip, a router that changed the port). Neither side sends the other's reliable
//! items (`crate::rel`) while it is lost: they wait, and go once it is heard again
//! (online-server.md §26.317). Only a deliberate Bye drops a peer at once,
//! or its game started again: a Hello that follows no stream (`epoch` 0) from another
//! address than a guest's that had spoken is a new game with the old one's token (a crash,
//! a stopped process), and what the old one was in the middle of went with it. The old one
//! is over as by its goodbye and the new one is a new guest (online-server.md §26.260).
//!
//! **The host runs the world.** The host's NPCs are the only ones that think: it sends
//! each one it draws ([`NpcState`]) [`NPC_HZ`] times a second, and the guests draw
//! theirs there. A guest's hits on NPCs go to the host ([`Session::send_hit`]), which
//! applies them in its world; what they do (a fight, a death) comes back in the states.
//! The NPCs' hits on a guest go the other way ([`Session::send_hit_to`]). The host's
//! game clock ([`ClockView`], [`CLOCK_EVERY`]: one time of day in every game), and an unlocked
//! door or terminal goes to everyone ([`Session::send_unlock`]), and so does a door one
//! opens or closes ([`Session::send_door`]): a guest's to the host alone, which checks it
//! and sends on what it takes (online-server.md §26.20); the host's world's presence and its doors'
//! open flags go to the guests as lists ([`Msg::Presence`]). An animation a player plays
//! for an item (eating, a stimpak, skinning) goes to everyone through the host
//! ([`Session::send_anim`], [`AnimCue`]); an older game drops the kind it does not know.
//! The lines the host's NPCs are saying (a scene between two of them, a Say, a hello) go
//! to the guests ([`LineView`], every [`LINES_EVERY`] and at once when they change), who
//! hear them and see their subtitles as the host does.
//! Shared progression goes the same way ([`Session::send_progress`], [`Progress`]): kill
//! and hit credit, and an online server's rewards, conversations and characters.
//!
//! **Minigame tables.** A player at a table (blackjack, roulette, slots, darts, five
//! finger fillet) sends what it shows ([`Session::set_table`], a view: the newest wins,
//! again every [`TABLE_EVERY`]) so the others can watch, and a table another player owns
//! (a shared blackjack dealer, a darts match) takes actions from the others
//! ([`Session::send_table_action`]: three copies, each taken once). The host passes both
//! on. The blobs are the game side's (nvf-play `online_tables`).
//!
//! **Loading screens are not dropouts either.** [`Link`] runs the socket on its own
//! thread, so heartbeats keep going while the game's frame is stalled loading a cell; the
//! game only hands it its newest state and takes the events.
//!
//! Packets are little-endian: the magic `NVFO`, the protocol version (two bytes), a kind byte, then
//! the kind's fields. A packet that does not parse is dropped.
//!
//! **Encrypted.** Every packet goes sealed after a Noise handshake with its peer
//! (`crate::secure`, online-server.md §17.1): a guest asks each address it would say Hello
//! to, the host answers with its long-lived key ([`Session::set_identity`]), which the
//! guest checks against the one it pinned ([`Session::pin_host`], [`Event::HostKey`],
//! [`Event::HostKeyChanged`]). Nothing is taken in the clear but the handshake.
//!
//! **The guard** (online-server.md §26.2). A host's handshakes are limited and a link no
//! player is heard on is forgotten (`crate::secure`, [`Session::set_guard`]); one address
//! has at most [`Session::set_per_address`] players (the server's own PC, loopback, any
//! number unless the guard says otherwise), more are told the game is full. With
//! [`Session::set_log_in_gate`] a host takes a player in only once it is let in
//! ([`Session::admit`]: an online server's, once logged in to an account): until then
//! nobody hears its state, look or animations, it hears nobody's, it is on nobody's list
//! of names, and what it would pass on to the others (a door, an unlock, a table game, a
//! progress passed on, an animation) is dropped here; its state, steps, hits,
//! progress for the host alone (its character's parts) and reliable
//! items still reach the game, whose gate decides (nvforever `online::server::gate`).

use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::net::{SocketAddr, UdpSocket};

use crate::rel::{Frame, Lane, Lanes, Limits, Pushed};
use crate::repl::{ActorPose, Fall};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The packets' magic ("NVForever Online", since online stage 9, online-server.md §26.58).
pub const MAGIC: [u8; 4] = *b"NVFO";
/// The magic of the builds before stage 9, only to tell their packets apart (and count them,
/// [`GuardCounts::other_builds`]); never sent.
pub const OLD_MAGIC: [u8; 4] = *b"NVCO";
/// The replication test build (docs/design/online-replication.md) speaks its own protocol:
/// 100 above the normal online build's, so the two never join each other. 130 (0.7.1, one bump
/// for both): `Effect::Sync` (effect code 8, the syncing screen) and the change log's
/// `repl::Value::Pose` (comp 9, a dead actor's resting ragdoll pose), which 129 cannot read.
/// 132 (ship24.2): the lobby takes 6 players (`MAX_GUESTS` 5), so a 131 game (4 players) and
/// a 132 game never join each other. 133 (shared progression): `Progress` tags 6-10 (the
/// join answer, stage offers and results, kill and hit credit; kill credit carries the
/// guest's infamy), which a 132 game cannot read. 134 (split screen): `Msg::Level` (kind 26,
/// the host's level and XP, for split screen's XP catch-up) and `Msg::Relayed` (kind 27, a
/// game behind a guest). 134 also named shared progression's `Progress` tag 11
/// (`Progress::For`, a returning player's catch-up) on its own branch, so the two met at 135.
/// 133 was also the online flashlight branch's number on its own, and 136 the ship that carried
/// it. 137 (the 0.8.1 online ship, 2026-11-23): split screen and shared progression without
/// the online flashlight's light state, so neither a flashlight game nor 136 joins it. Message
/// kinds in use: 1-27, 30, 31, each once; `Progress` tags 0-15, 17-19. 138 (online server, phase P1
/// of docs/design/online-server.md): [`more_flag::SERVER`], the server's state, which a
/// 137 game would draw. 139 (online server P3): `Progress` tag 12, [`Progress::OnlineReward`].
/// 140 (online server P5b): `Progress` tags 13-16, the server's conversations
/// ([`Progress::TalkStart`] … [`Progress::TalkView`]). 141: tag 17,
/// [`Progress::PlayerChange`]. 142: tag 18, [`Progress::CharacterPart`]. 143: a talk view in
/// parts (tag 19 for 16), and the host's messages for one player sent to it alone
/// ([`Progress::for_one`]). 144: story online removed (online-server.md §19): message kinds
/// 11 (the host's quest), 24 (its scene) and 25 (its story), `Progress` tags 0-8 and 11
/// are no longer sent or read: kinds in use 1-10, 12-23, 26, 27, 30, 31; tags 9, 10,
/// 12-15, 17-19. 145 (online server P7, shared containers): reliable item kind 6,
/// `crate::repl::Stash`. 146 (P7, death and spawn points): reliable item kind 7,
/// `crate::repl::Life`. 147 (P7, time): [`ClockView::scale`], the host's TimeScale. 148:
/// `Stash::Refused`'s reason, `Life::Body`'s spawn points and `Life::Respawn`'s choice.
/// 149 (A1, the encrypted link): every packet after a Noise handshake sealed
/// (`crate::secure`, online-server.md §17.1); a game of 148 hears nothing of a 149 one.
/// 150 (A1, accounts): reliable item kind 8, `crate::repl::Account`. 151: its new
/// character's sheet and the server's answer (§17.3). 152 (P6, safe zones): reliable item
/// kind 9, a notice for a player's screen (`crate::repl::pack_notice`). 153 (P6, PvP
/// armour): a hit carries the attacker's side of its armour step, for the target's game.
/// 154 (online test fixes): the rules carry which locks open for anyone (`--unlock`); a
/// player's state its health (the bar over its head). 155: an NPC's state its health too.
/// 156 (player-hosted online and split screen removed, 2026-11-29): Hello carries no lobby
/// key, and message kind 27 (a game behind a guest) is no longer sent or read.
/// 157 (P4, more players): the names go in pages ([`NAMES_PAGE`]) and keep the players
/// on them present; up to [`MAX_GUESTS`] guests. 158 (§18.2, prediction): message kinds
/// 11 (a player's movement steps, [`InputFrame`]) and 24 (the server's answer,
/// [`MoveAck`]). 159: [`MoveAck`] names the place its run was in, so a player that has
/// gone through a door since is not put back at the other place's coordinates.
/// 160 (server authority, stage 0, 2026-12-01): the version is two bytes
/// (little-endian; 255 was near); [`Progress::CharSync`] (tag 20) and
/// [`Progress::CharDelta`] (tag 21), the server's character, read and written but not yet
/// sent (online-server.md §25). 161 (server authority, stage 1): [`Progress::Intents`]
/// (tag 22) and [`Progress::InvCheck`] (tag 23); [`Progress::CharDelta`]'s counts are
/// the server's (absolute). 162: [`Progress::Gain`] (tag 24), a harvest asked of the
/// server. 163 (stage 2, health): [`Progress::Hurt`] (tag 25); a hit to a player may say
/// its armour step was taken by the server (`taken`, nvforever `online::encode_hit`).
/// 164 (stage 3, progression): [`Progress::LevelUp`] (tag 26) and [`Progress::Special`]
/// (tag 27); a [`Progress::CharSync`] carries the character with the items.
/// 165 (online's last pieces removed, 2026-12-01): message kind 26 (the host's player's
/// level and XP) and the replication effect 2 (a script's move of the host's player,
/// which took the guests along) are no longer sent or read: a server has no player.
/// 166 (the guard, online-server.md §26.2): a host answers a handshake's first message
/// with a cookie (`crate::secure::kind::COOKIE`) before it keeps anything, and the first
/// message comes again with it; a 165 game never gets past the cookie.
/// 167 (arriving in a place, online-server.md 26.4): `Effect::Sync` carries the place and
/// feet, and the host lists its NPCs there (`Effect::Here`) before it answers.
/// 168 (online-server.md 26.6): the plugins a game loads before its log-in
/// (`repl::Account::PluginsPart`), what a player staked and won or sold and bought
/// (`repl::Wager`), and a pocket picked by the server's rolls (`repl::Stash::Steal`).
/// 169 (online-server.md 26.14, plugins sync): the server's plugins with their sizes and
/// SHA-256 before the log-in (`repl::Account::ManifestPart`), a game's list with its
/// hashes (`PluginsPart`), and the server's plugins handed out (`FileAsk`, `FileChunk`).
/// 170 (26.15): the game's masters compared by fingerprint, language plugins marked.
/// 171 (26.24): the game's own archives compared by fingerprint (the manifest's `archives`,
/// and a game's report of its plugins and archives in `PluginsPart`).
/// 172 (26.25): a player told the server's Hardcore mode and its own godmode
/// (`repl::Effect::Standing`).
/// 173 (26.26): the game master tools (`repl::Gm`).
/// 174: 171 + 172 + 173 merged.
/// 175 (26.35): merchants' goods and prices from the server (`repl::Trade::Open`,
/// `Trade::Prices`).
/// 176 (26.37): an explosion's hit carries where it went off (`RelayedHit::blast_at`), a
/// player's state says it is cloaked ([`more_flag::CLOAKED`], the server's word) and an
/// intent tells a weapon's mods ([`intent::MODS`]).
/// 177 (26.38): a hit whose armour step the server took carries its damage before armour,
/// which the player's armour wears by.
/// 178 (26.41): a player's state carries its weapon's mods (`PlayerState::weapon_mods`), a
/// dropped item tells its unit's mods and condition (`repl::Loose::Dropped`) and a shared
/// item its own (`repl::Value::Item`).
/// 179 (26.46): a container's take and put (`repl::Stash::Take`, `Stash::Put`), a drop and a
/// pickup (`repl::Loose::Dropped`, `Loose::Took`) carry the command's own number, so a
/// copy heard again is answered as the first and not made again.
/// 180 (26.50, stage 6): Hello and Welcome carry the reliable stream's generation
/// (`Msg::Hello::epoch`, `Msg::Welcome::epoch`): a repeated handshake changes nothing; a
/// snapshot has a start and an end that counts its changes (`repl::Effect::SyncStart`,
/// `repl::Effect::Sync::count`).
/// 181 (26.51): a host that starts again says so (`Msg::Restarting`): its guests wait for
/// it and join it again instead of leaving.
/// 182 (26.52, stage 7): a reliable packet names its lane (`Msg::Rel::lane`, `crate::rel::Lane`):
/// state, operations and bulk are three streams, so a backlog of one holds no other back.
/// 183 (26.57, player ids step B): the players are named by their characters' public ids
/// ([`PlayerId`], four bytes) wherever one player is named to another (state, look, names,
/// goodbye, revive, table, animation, progress passed on; a stake's players, a hit on a
/// player, the interaction wheel's), never by the link's slot, which a new player gets
/// once the last one is gone. The names carry the receiver's own (`Msg::Names::you`).
/// 184 (26.58, online stage 9): the magic is `NVFO` ([`MAGIC`]); no message changed. A 183
/// game's packets (`NVCO`) are dropped and counted, and it hears nothing of a 184 one.
/// 185 (26.59, the bank's stage B1): an online server's own terminals (`repl::Term`,
/// reliable item kind `repl::kind::TERM`): the server names them, the player's game draws
/// the server's pages and sends back the row chosen.
/// 186 (26.63, Lua on the server): a script's windows (`repl::Window`, reliable item kind
/// `repl::kind::WINDOW`).
/// 187 (26.65): the server tells each player the contents of the containers and bodies
/// near it, and their changes (`repl::Stash::Glance`).
/// 188 (26.70): a hit credit names the player it hit (`Progress::HitCredit::player`), for
/// the damage numbers over the other players.
/// 189 (26.77): a player's state names the ammunition its weapon loads
/// ([`PlayerState::ammo`]), which an online server judges its shots by.
/// 190 (26.84, parties): the server's parties (`repl::Party`, reliable item kind
/// `repl::kind::PARTY`); a ping goes to the server for the sender's party, no longer to
/// every player as a table action.
/// 191 (26.103): `repl::Life::Body` says how long its player waits to come back (`wait`,
/// the server's `respawn-seconds`).
/// 192 (26.104, the players' houses): the doors the server lets a player through though
/// their locks are shut (`repl::House`, reliable item kind `repl::kind::HOUSE`).
/// 193 (26.105, bankers): the server opens a banker's screen and a vault's menu on a
/// player's game (`repl::Term::Show`, `repl::Term::OpenContainer`).
/// 194 (26.111): nobody revives a player: `Msg::Revive` (kind 14) is gone.
/// 195 (26.119, a house's panel): a house as a player reads it at its door, and its
/// purchase there (`repl::House::Card`, `repl::House::Buy`).
/// 196 (26.123, the players' factions): the factions' window asked for and each player's
/// faction told (`repl::Faction`, kind 18).
/// 197 (26.129, a faction's chat): the chat's third channel, `repl::chat_channel::FACTION`
/// (the bytes are as they were: a game of 196 would write such a line over a head).
/// 198 (26.131, building in a house with a preview): the catalogue of what is built, and
/// a thing built or taken away where the player aims (`repl::House::Catalog`, `Place`,
/// `Remove`).
/// 199 (26.136, the placing mode's look): each thing's category in the catalogue, and the
/// houses' cells a player builds in (`repl::House::Mine`).
/// 200 (26.141, quick slots and healing items): a use from a quick slot is told
/// (`intent::QUICK`), and each player is told what one costs and the healing items' wait
/// (`repl::Effect::QuickUse`).
/// 201 (26.145, voice): a player's voice, 20 ms an Opus frame, to the server and from it
/// to the players in its voice range (`Msg::Voice`, kind 32); the server's voice rule
/// (`repl::Effect::Voice`).
/// 202 (26.154, an admin's fly and invisibility): the server tells an admin its modes
/// (`repl::Effect::Admin`).
/// 203 (26.158, the arena): a `repl::Life::Body` of container 0 leaves no body: its player
/// keeps what it carries (a script's respawn rule); a game of 202 would empty its own.
/// 204 (26.160, an arena's kit put on): the server asks a player's game to equip items
/// (`repl::Effect::Equip`).
/// 205 (26.163, the settings page online): the server sends a player its rules of the
/// settings page (`repl::Effect::SettingsFrom`, `repl::Effect::Setting`).
/// 206 (26.177, the server deals blackjack): a table's blobs of blackjack changed
/// (`BlackjackAction::Sit` carries the bet limits; the server's table is an action).
/// 207 (26.199, repairs made by the server): a player's repair is told
/// (`intent::REPAIR` after `intent::REPAIR_PART`, `REPAIR_KIT` or `REPAIR_VENDOR`); a
/// server of 206 would drop the whole message of intents.
/// 208 (26.200, an item's condition goes with it): a barter's and a container move's
/// units are named (`repl::Trade::Units`, `repl::Stash::Units` from a client), and a
/// container's view tells its units' condition and mods (`repl::Stash::Units` from the
/// server).
/// 209 (26.212, travel points): the server names its travel points (`repl::Term::Points`)
/// and a player asks for a trip between two (`repl::Term::Travel`); a game of 208 would
/// drop both.
/// 210 (26.214, long windows): a script's or a faction's window longer than one item goes
/// in parts (`repl::pack_window_items`); a game of 209 would show nothing.
/// 211 (26.221, a container's view after the player's own moves): the server tells which
/// of the player's takes and puts a container's view already has (`repl::Stash::Seen`);
/// a game of 210 would drop it and tell its own moves as another player's again.
/// 212 (26.246, a doctor's care on the server): a player tells the care a doctor gave it
/// (`intent::CARE` after `intent::CARE_BY`); a server of 211 would drop the whole message of
/// intents.
/// 213 (26.268, a line of a server's conversation cut short): a player's click is told
/// (`Progress::TalkSkip`); a server of 212 would drop it.
/// 214 (batch 43). 26.276, dialogue of the server's own: the view of a server's conversation
/// carries the words of the lines no plugin holds, and the server names the NPCs that say them
/// (`repl::Term::Talkers`). 26.277, places of the server's quests: a quest of the Pip-Boy's
/// list carries the places it leads to (`repl::JournalEntry::marks`). 26.280, the level of an
/// NPC of the editor's own: whether an actor is dead goes with the level a script gave it
/// (`repl::Value::Life`). 26.284, limbs and wrecks for who comes later: an actor's gone body
/// parts and a thing's destruction stage are components of the stream (`repl::Value::Limbs`,
/// `repl::Value::Damage`), a stage reached is told (`repl::Effect::Broke`). A game of 213
/// would misread these or drop the rest of the message with them.
/// 215 (26.293, the capture points): a window may have pages and a map with marks
/// (`repl::WindowView::tabs`, `map`), and a player is told of the capture it stands in
/// (`repl::Faction::Capture`). A game of 214 would drop every window.
/// 216 (26.303, a quest's goal to use a thing): a player's game tells what its player
/// activated by hand (`repl::Term::Used`); a server of 215 would drop it, and no such goal
/// would ever be met.
/// 217 (26.305, one fall for every game): bodies as they fall, the server's NPCs' and the
/// players' own (`Msg::Falls`, kind 33). A game before it would drop them and go on with
/// falls of its own.
/// 218 (26.306, mines and traps): mines, charges, traps and gas clouds are the server's: a
/// player's game tells the ones it lays, its detonator, its hand on a rigged thing and its
/// shots at gas (`repl::Effect::MineLaid`, `Detonate`, `RigTouched`, `GasHit`), and is told
/// the fuses, the trap's words and the harm (`MineLit`, `RigSays`, `Harmed`). A side of 217
/// would drop them.
/// 219 (26.311, bodies gone to ash): an actor's body turned to ash or goo, and the pile
/// that is searched in its stead, are a component of the stream (`repl::Value::Ash`). A
/// game of 218 would drop the changes beside it.
pub const VERSION: u16 = 219;
/// A game's state sent for this long with none newer is its last again: it is behind a
/// loading screen, or stalled ([`more_flag::STILL`]) [design: longer than a slow frame].
const STATE_OLD: Duration = Duration::from_millis(500);

/// A player whose state lane runs over again within this of the last time is sent away.
const OVER_AGAIN: Duration = Duration::from_secs(60);
/// A player to be sent away for running over that the game has not kicked is sent away
/// by the link after this.
const DOOMED_FOR: Duration = Duration::from_secs(5);
/// Packets read in one tick at most (a flood of them waits on the wire, which drops what
/// it cannot hold).
pub const RECEIVE_BUDGET: usize = 2048;
/// Events not yet taken past which a tick reads nothing (a game whose frames stall).
pub const EVENTS_HELD: usize = 20_000;

mod codec;
#[doc(hidden)]
pub mod fuzz;
mod msg;
mod transport;
pub mod wire;
#[cfg(test)]
mod tests;

use codec::{decode, encode, Msg};
pub use msg::*;
use transport::Transport;
pub use wire::{Noise, PipeCounts, SimNet, SimPort};

/// What a game keeps of the animations it sent and heard.
#[derive(Default)]
struct AnimWire {
    seq: u16,
    /// (player, seq) of the newest heard, so the copies count once.
    heard: VecDeque<(PlayerId, u16)>,
}

impl AnimWire {
    /// Whether (`id`, `seq`) is new; noted. `id`: the sender's slot on the host, its public
    /// id on a guest.
    fn first(&mut self, id: PlayerId, seq: u16) -> bool {
        if self.heard.contains(&(id, seq)) {
            return false;
        }
        if self.heard.len() == HITS_KEPT {
            self.heard.pop_front();
        }
        self.heard.push_back((id, seq));
        true
    }

    /// Forgets what player `id` sent: a game that starts again counts from 1, so its
    /// first messages would be taken as copies of its last run's (shared-progression
    /// desktop duo, 2026-11-21: a returning guest's share answer, seq 1, was dropped).
    fn forget(&mut self, id: PlayerId) {
        self.heard.retain(|(i, _)| *i != id);
    }
}

/// What [`Session::traffic`] reports for one player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub id: u8,
    pub sent: u64,
    pub heard: u64,
    pub pending: usize,
    pub resent: u64,
}

/// Whether two numbers of the host's stream are the same or a few apart (a stream the
/// host named next, or one late on the way); far apart is a new host's.
fn near_epoch(a: u16, b: u16) -> bool {
    a == b || (1..=EPOCHS_LATE).contains(&a.wrapping_sub(b)) || (1..=EPOCHS_LATE).contains(&b.wrapping_sub(a))
}

/// A peer as one side sees it.
struct Peer {
    id: u8,
    /// The host's record of a guest: its address and token. Unused for a guest's peers.
    addr: Option<SocketAddr>,
    token: u64,
    last_heard: Instant,
    last_seq: Option<u32>,
    lost: bool,
    look: Option<Vec<u8>>,
    /// Its name: the host's record of a guest's (its Hello), a guest's of another player's
    /// (the host's [`Msg::Names`]).
    name: String,
    /// The host: [`Session::name_guest`] named it; a Hello does not.
    named: bool,
    /// The ids of a guest's newest hits (host only).
    hits: VecDeque<u16>,
    /// The host's reliable streams with this guest (its lanes, `crate::rel`), and their
    /// number (host only).
    rel: Lanes,
    /// When a lane of it last ran over its limit; whether it is to be sent away for it
    /// (and since when), and the lanes now past three quarters of their limit (told once).
    over_at: Option<Instant>,
    /// When its stream to it was last seen stopped (a second time within [`OVER_AGAIN`]
    /// sends it away: its link carries too little to play on).
    stalled_at: Option<Instant>,
    doomed: Option<Instant>,
    high: [bool; 3],
    epoch: u16,
    /// Whether a frame of the guest's came on this stream (`epoch`): until one does, a
    /// Hello naming another is one that crossed this stream's Welcome on the way.
    spoken: bool,
    /// Whether it ever said something on a stream of its own (`spoken` starts again with
    /// each stream): its game is past the greeting, and has something to lose.
    talked: bool,
    /// The host's number for this player among all it took (`crate::sessions`): kept
    /// through a dropout, never given again.
    generation: u32,
    /// Its public id ([`PlayerId`]): the host's from its game's sessions once its character
    /// is loaded (0 before: it is named to nobody), a guest's the key it knows the player
    /// by (`id` is 0 there).
    pid: PlayerId,
    /// The host: it said goodbye and its body stays in the world ([`Session::set_bodies`]):
    /// it is heard no more (`addr` is none) and no Hello is its own; `was` is the
    /// address it left from.
    left: bool,
    was: Option<SocketAddr>,
    /// The host: the newest state heard of it, and how many states of it were passed on to
    /// the others (their number for them: a body's are repeated, [`Session::show_bodies`],
    /// and a player back from a dropout goes on after those).
    state: Option<PlayerState>,
    relayed: u32,
    /// When its body was last shown to the others, and when its look was.
    shown: Option<Instant>,
    look_shown: Option<Instant>,
}

impl Peer {
    fn new(id: u8, now: Instant) -> Self {
        Self { pid: 0, id, addr: None, token: 0, last_heard: now, last_seq: None, lost: false, look: None, name: String::new(), named: false, hits: VecDeque::new(), rel: Lanes::new(), over_at: None, stalled_at: None, doomed: None, high: [false; 3], epoch: 0, spoken: false, talked: false, generation: 0, left: false, was: None, state: None, relayed: 0, shown: None, look_shown: None }
    }

    /// Keep `look`; whether it is new.
    fn take_look(&mut self, look: Vec<u8>) -> bool {
        if self.look.as_ref() == Some(&look) {
            return false;
        }
        self.look = Some(look);
        true
    }
}

enum Role {
    Host,
    Guest {
        /// Where the host may be (the addresses its name resolves to); Hello goes to each
        /// until the host answers, from whatever address it has, and that one is `host`.
        candidates: Vec<SocketAddr>,
        host: Option<SocketAddr>,
        token: u64,
        name: String,
        id: Option<u8>,
        last_heard: Instant,
        last_hello: Option<Instant>,
        host_lost: bool,
        /// The host asked who this is (it knows this guest by another address): say
        /// Hello again.
        asked: bool,
        gone: bool,
    },
}

/// One of the host's paged lists ([`Msg::Presence`]): the list, its serial and the next
/// page to send.
#[derive(Default)]
struct Paged {
    refs: Vec<(u32, bool)>,
    serial: u32,
    page: usize,
}

/// One side of the link, ticked by [`Link`]'s thread (or by hand in tests).
pub struct Session {
    /// The socket, the encryption and the bytes counted (`transport`).
    net: Transport,
    role: Role,
    /// The host's guests, or the other peers a guest has heard of (the host among them).
    peers: Vec<Peer>,
    state: Option<PlayerState>,
    /// When [`Session::state`] was first sent.
    state_at: Option<Instant>,
    seq: u32,
    last_send: Option<Instant>,
    look: Option<Vec<u8>>,
    last_look: Option<Instant>,
    /// A host's NPCs to send, the last time they went and the round's number.
    npcs: Vec<NpcState>,
    last_npcs: Option<Instant>,
    npc_seq: u32,
    /// A guest's newest round of NPCs heard, and its next hit's id.
    heard_npcs: Option<u32>,
    hit_seq: u16,
    /// The ids of the host's newest hits on this guest (guest only).
    heard_hits: VecDeque<u16>,
    /// The host's game clock now, and when it was last sent.
    clock: Option<ClockView>,
    last_clock: Option<Instant>,
    /// The host's own name, and when every player's names last went.
    own_name: String,
    last_names: Option<Instant>,
    /// A host's cap of guests ([`Session::set_max_guests`]).
    max_guests: usize,
    /// A host's: which guests each guest hears ([`Session::set_interest`]); `None`, or a
    /// guest not in it: every one.
    interest: Option<HashMap<u8, Vec<u8>>>,
    /// The host's NPCs' lines, and the last sent (when, which); a guest's newest heard.
    lines: Vec<LineView>,
    last_lines: Option<(Instant, Vec<(u32, u32)>)>,
    lines_seq: u32,
    heard_lines: Option<u32>,
    /// The host's lists ([`Msg::Presence`]), and when the last pages went.
    lists: [Paged; LISTS],
    last_presence: Option<Instant>,
    /// What the host's NPCs wear ([`Msg::Wear`]), the next page to send and when the
    /// last went.
    wear: Vec<(u32, Vec<u32>)>,
    wear_page: usize,
    last_wear: Option<Instant>,
    /// This player's table view, and when it last went.
    table: Option<TableView>,
    last_table: Option<Instant>,
    table_seq: u32,
    /// Table messages heard, by sender: the newest view's seq and the actions' seqs.
    table_heard: Vec<(PlayerId, Option<u32>, VecDeque<u32>)>,
    anims: AnimWire,
    /// Shared progression sent and heard (the same bookkeeping as the animations').
    progress: AnimWire,
    events: Vec<Event>,
    /// A guest's reliable streams with the host (its lanes), and the host's number for them
    /// once heard.
    rel: Lanes,
    /// Each lane's limit (`crate::rel::Limits`; a server's from its settings).
    limits: Limits,
    /// Ticks whose receiving stopped short: the events not yet taken were past
    /// [`EVENTS_HELD`], or the tick's [`RECEIVE_BUDGET`] was spent.
    deferred_ticks: u64,
    host_epoch: Option<u16>,
    /// A guest's: its stream with the host was seen stopped ([`rel::STALL`]): its next
    /// Hello asks for a new one.
    restream: bool,
    /// The host's actor rounds sent, a guest's newest heard.
    actor_seq: u32,
    heard_actors: Option<u32>,
    /// A host's guard (module notes): the players let in (`None`: no log-in gate), the
    /// most players from one address, the joins refused for it, the last prune.
    admitted: Option<std::collections::HashSet<u8>>,
    /// A host's: guests whose state it does not take now ([`Session::hold`]).
    held: std::collections::HashSet<u8>,
    /// An online server's word on who is cloaked ([`Session::set_cloaked`]): `None` passes
    /// on what each player's own state says.
    cloaked: Option<std::collections::HashSet<u8>>,
    /// An online server's word on its players' states ([`Session::set_server_word`]).
    server_word: HashMap<u8, crate::rules::ServerWord>,
    /// The players whose bodies stay when their games go ([`Session::set_bodies`]).
    bodies: HashMap<u8, (u32, Duration)>,
    per_address: usize,
    refused_address: u64,
    last_prune: Option<Instant>,
    /// A host's last generation given to a new player ([`Peer::generation`]).
    generations: u32,
    /// An online server's sessions as its game last knew them (slot, generation;
    /// [`Session::set_sessions`]): what it addresses to one player goes only to the
    /// session it means. `None`: every player in a slot is the one meant.
    sessions: Option<HashMap<u8, (u32, PlayerId)>>,
    /// A guest's own player's public id, once the host's names say it (`Msg::Names::you`).
    me: Option<PlayerId>,
    /// [`GuardCounts::other_builds`].
    other_builds: u64,
    /// [`GuardCounts::wrong_way`], [`GuardCounts::last_wrong_way`].
    wrong_way: (u64, Option<&'static str>),
    last_other_build: Option<(SocketAddr, u16)>,
    /// Voice (online-server.md §26.145, [`Session::send_voice`], [`Session::set_voice`]).
    voice: VoiceWire,
    /// Falling bodies (online-server.md §26.305, [`Session::send_falls`]).
    falls: FallWire,
}

/// A session's falling bodies (online-server.md §26.305).
#[derive(Default)]
struct FallWire {
    /// A server's: each player's allowance of packets ([`FALLS_RATE`], [`FALLS_BURST`]) and
    /// when it was last topped up.
    budget: HashMap<u8, (f32, Instant)>,
    /// A guest's: the bodies heard, oldest first ([`FALLS_HELD`] at most).
    heard: VecDeque<FallsHeard>,
}

/// A session's voice (online-server.md §26.145): a guest's own packets' number and the
/// packets heard; a server's word on who hears whom and each speaker's allowance.
#[derive(Default)]
struct VoiceWire {
    seq: u16,
    /// A server's: each speaker's slot and the slots that hear it (`None`: voice is off,
    /// nothing is passed on).
    relay: Option<HashMap<u8, Vec<u8>>>,
    /// A server's: each speaker's allowance of packets ([`VOICE_RATE`], [`VOICE_BURST`]) and
    /// when it was last topped up.
    budget: HashMap<u8, (f32, Instant)>,
    /// Packets passed on and dropped so far (a server's), for its status.
    relayed: u64,
    dropped: u64,
    /// A guest's: the packets heard, oldest first ([`VOICE_HELD`] at most).
    heard: VecDeque<VoiceFrame>,
}

/// What a host's guard refused so far ([`Session::guard_counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuardCounts {
    /// The encrypted links' (handshakes).
    pub links: crate::secure::Counts,
    /// Joins refused: too many players from one address.
    pub per_address: u64,
    /// Links kept now.
    pub kept: usize,
    /// Packets of another build dropped unanswered: an older magic (the builds before online
    /// stage 9) or another protocol version; and the last one's address and version.
    pub other_builds: u64,
    pub last_other_build: Option<(SocketAddr, u16)>,
    /// A player's messages of a kind only the server sends, dropped ([`crate::rules`]): an
    /// honest game sends none; and the last one's kind.
    pub wrong_way: u64,
    pub last_wrong_way: Option<&'static str>,
}

impl Session {
    /// Host on `port` (all interfaces; 0 picks a free one).
    pub fn host(port: u16) -> std::io::Result<Self> {
        Self::with(UdpSocket::bind(("0.0.0.0", port))?, Role::Host)
    }

    /// Host on a simulated network's port (the tests: `wire::SimNet`).
    pub fn host_sim(port: SimPort) -> Self {
        Self::on(Transport::on(wire::Wire::Sim(port)), Role::Host)
    }

    /// Join the host at `host` from a simulated network's port (the tests).
    pub fn join_sim(port: SimPort, host: SocketAddr, name: &str, token: u64) -> Self {
        let now = port.net_now();
        Self::on(Transport::on(wire::Wire::Sim(port)), Self::guest_role(&[host], name, token, now))
    }

    /// Put noise on this side's packets both ways (netbot's `NVF_NETBOT_NOISE`; module
    /// `wire`).
    pub fn set_noise(&mut self, noise: Noise) {
        self.net.set_noise(noise);
    }

    /// A noisy side's counts: what went out, what came in.
    pub fn noise_counts(&self) -> Option<(PipeCounts, PipeCounts)> {
        self.net.noise_counts()
    }

    /// This game's long-lived key pair, a host's: its guests pin its public key. A new one
    /// each run without it.
    pub fn set_identity(&mut self, id: crate::secure::Identity) {
        self.net.set_identity(id);
    }

    /// The key the host at `addr` must have (a guest's, from the hosts it joined before).
    pub fn pin_host(&mut self, addr: SocketAddr, key: Vec<u8>) {
        self.net.pin(addr, key);
    }

    /// This game's long-lived public key.
    pub fn public_key(&self) -> Vec<u8> {
        self.net.public_key()
    }

    /// The address player `id` is heard from (the host's).
    pub fn peer_addr(&self, id: u8) -> Option<SocketAddr> {
        let p = self.peers.iter().find(|p| p.id == id)?;
        p.addr.or(p.was)
    }

    /// Join the host at the first of `candidates` that answers; `name` is shown to the
    /// others. `token` names this guest to the host across dropouts and restarts
    /// ([`new_token`] for a new one).
    pub fn join(candidates: &[SocketAddr], name: &str, token: u64) -> std::io::Result<Self> {
        let any = if candidates.iter().all(|c| c.is_ipv6()) && !candidates.is_empty() { "[::]:0" } else { "0.0.0.0:0" };
        let role = Self::guest_role(candidates, name, token, Instant::now());
        // A server on this PC: this PC's loopback, which asks nothing of the firewall.
        let any = if !candidates.is_empty() && candidates.iter().all(|c| c.ip().is_loopback()) { if candidates[0].is_ipv6() { "[::1]:0" } else { "127.0.0.1:0" } } else { any };
        Self::with(UdpSocket::bind(any)?, role)
    }

    fn guest_role(candidates: &[SocketAddr], name: &str, token: u64, now: Instant) -> Role {
        Role::Guest {
            candidates: candidates.to_vec(),
            host: None,
            token,
            name: truncate(name),
            id: None,
            last_heard: now,
            last_hello: None,
            host_lost: false,
            asked: false,
            gone: false,
        }
    }

    fn with(sock: UdpSocket, role: Role) -> std::io::Result<Self> {
        Ok(Self::on(Transport::new(sock)?, role))
    }

    fn on(net: Transport, role: Role) -> Self {
        Self { net, role, peers: Vec::new(), state: None, state_at: None, seq: 0, last_send: None, look: None, last_look: None, npcs: Vec::new(), last_npcs: None, npc_seq: 0, heard_npcs: None, hit_seq: 0, heard_hits: VecDeque::new(), clock: None, last_clock: None, own_name: String::new(), last_names: None, max_guests: DEFAULT_GUESTS, interest: None, lines: Vec::new(), last_lines: None, lines_seq: 0, heard_lines: None, lists: Default::default(), last_presence: None, table: None, last_table: None, table_seq: 0, table_heard: Vec::new(), anims: AnimWire::default(), progress: AnimWire::default(), wear: Vec::new(), last_wear: None, wear_page: 0, events: Vec::new(), rel: Lanes::new(), limits: Limits::default(), deferred_ticks: 0, host_epoch: None, restream: false, actor_seq: 0, heard_actors: None, admitted: None, held: Default::default(), cloaked: None, server_word: HashMap::new(), per_address: MAX_GUESTS, refused_address: 0, last_prune: None, generations: 0, sessions: None, me: None, other_builds: 0, last_other_build: None, wrong_way: (0, None), bodies: HashMap::new(), voice: VoiceWire::default(), falls: FallWire::default() }
    }

    /// The host's NPCs as it draws them now; [`Session::tick`] sends them at [`NPC_HZ`].
    pub fn set_npcs(&mut self, npcs: Vec<NpcState>) {
        self.npcs = npcs;
    }

    /// A guest's hit on an NPC, for the host to apply (at once, [`HIT_COPIES`] times; one
    /// longer than [`HIT_MAX`], or before the host answered, is not sent).
    pub fn send_hit(&mut self, hit: Vec<u8>) {
        let Role::Guest { host: Some(host), .. } = self.role else { return };
        if hit.len() > HIT_MAX {
            return;
        }
        self.hit_seq = self.hit_seq.wrapping_add(1);
        let msg = Msg::Hit { id: self.hit_seq, hit };
        for _ in 0..HIT_COPIES {
            self.sock_send(&msg, host);
        }
    }

    /// The host's game clock now; [`Session::tick`] sends it every [`CLOCK_EVERY`].
    pub fn set_clock(&mut self, clock: ClockView) {
        self.clock = Some(clock);
    }

    /// A host's cap of guests (1 to [`MAX_GUESTS`]); one more is told the game is full.
    pub fn set_max_guests(&mut self, n: usize) {
        self.max_guests = n.clamp(1, MAX_GUESTS);
    }

    /// A host's limits on handshakes (module notes, `crate::secure::Guard`).
    pub fn set_guard(&mut self, guard: crate::secure::Guard) {
        self.net.set_guard(guard);
    }

    /// A host's most players from one address (1 to [`MAX_GUESTS`]; module notes).
    pub fn set_per_address(&mut self, n: usize) {
        self.per_address = n.clamp(1, MAX_GUESTS);
    }

    /// A host takes a player in only once [`Session::admit`] lets it (module notes).
    pub fn set_log_in_gate(&mut self, on: bool) {
        self.admitted = on.then(Default::default);
    }

    /// The guests whose state is not passed on now (a host that does not take where they
    /// say they are).
    pub fn hold(&mut self, held: std::collections::HashSet<u8>) {
        self.held = held;
    }

    /// The players cloaked by an online server's word (a Stealth Boy's field on their
    /// stand-ins, online-server.md §26.37): the states passed on say [`more_flag::CLOAKED`]
    /// for these and for no one else, whatever their own games say.
    pub fn set_cloaked(&mut self, cloaked: std::collections::HashSet<u8>) {
        self.cloaked = Some(cloaked);
    }

    /// An online server's word on its players' states, by slot (online-server.md §26.165,
    /// [`crate::rules::ServerWord`]): put on each state a player sends before the others
    /// hear it; the game is told the state as the player sent it. A slot not named keeps
    /// its own.
    pub fn set_server_word(&mut self, word: HashMap<u8, crate::rules::ServerWord>) {
        self.server_word = word;
    }

    /// The players whose bodies stay in an online server's world when their games go
    /// (online-server.md §26.132): each slot's generation and how long its link may be
    /// quiet before it is dropped, in place of [`GRACE`] (`Duration::MAX`: not while the
    /// game says so, a fight's timeout). A goodbye from one of them does not drop it: it
    /// is lost from then on, heard no more and told nothing, and dropped when that time
    /// is over. One that said goodbye and is listed no more is dropped at once.
    pub fn set_bodies(&mut self, bodies: HashMap<u8, (u32, Duration)>) {
        self.bodies = bodies;
    }

    /// 20 ms of this player's voice (an Opus frame, `level` how loud it is) to the server
    /// (online-server.md §26.145), once: a lost one is not sent again, the listener's
    /// decoder fills it in. A frame longer than [`VOICE_MAX`] is not sent; nor anything
    /// from the server, which only passes the players' voices on.
    pub fn send_voice(&mut self, level: u8, frame: &[u8]) {
        let Role::Guest { host: Some(host), .. } = self.role else { return };
        if frame.is_empty() || frame.len() > VOICE_MAX {
            return;
        }
        self.voice.seq = self.voice.seq.wrapping_add(1);
        let msg = Msg::Voice { id: NOBODY, seq: self.voice.seq, level, frame: frame.to_vec() };
        self.sock_send(&msg, host);
    }

    /// An online server's word on voice (online-server.md §26.145): for each speaker's slot,
    /// the slots that hear it (its game's voice range; a muted player hears and is heard by
    /// nobody: it is left out). `None`: voice is off, and every voice packet is dropped.
    /// A packet is passed on at once, as it comes, to the admitted players listed.
    pub fn set_voice(&mut self, relay: Option<HashMap<u8, Vec<u8>>>) {
        self.voice.relay = relay;
    }

    /// The other players' voice packets heard since the last call (a guest's), oldest first.
    pub fn take_voice(&mut self) -> Vec<VoiceFrame> {
        self.voice.heard.drain(..).collect()
    }

    /// Voice packets a server passed on and dropped (off, unknown, muted, too many) so far.
    pub fn voice_counts(&self) -> (u64, u64) {
        (self.voice.relayed, self.voice.dropped)
    }

    /// A server's: speaker `id`'s packet from `from`, taken from its allowance (false: none
    /// left, dropped).
    fn voice_allowed(&mut self, id: u8, now: Instant) -> bool {
        allowed(&mut self.voice.budget, id, now, VOICE_RATE, VOICE_BURST)
    }

    /// An online server's falling bodies for guest `to` (online-server.md §26.305), once:
    /// the next go soon after, and where a body comes to rest goes on the reliable stream.
    pub fn send_falls(&mut self, to: u8, falls: &[Fall]) {
        if falls.is_empty() || !self.is_host() || !self.meant(to) {
            return;
        }
        let Some(addr) = self.peers.iter().find(|p| p.id == to).and_then(|p| p.addr) else { return };
        let ms = self.net.millis();
        let mut rest = falls;
        while !rest.is_empty() {
            let mut bytes = 0;
            let fit = rest
                .iter()
                .take(FALLS_MAX)
                .take_while(|f| {
                    bytes += f.wire_len();
                    bytes <= FALLS_BYTES
                })
                .count()
                .max(1);
            let (now, later) = rest.split_at(fit);
            self.sock_send(&Msg::Falls { id: NOBODY, ms, falls: now.to_vec() }, addr);
            rest = later;
        }
    }

    /// This player's own body, dead or knocked down, as it falls here (a guest's), once:
    /// the server passes it on to those who hear this player.
    pub fn send_own_fall(&mut self, fall: Fall) {
        let Role::Guest { host: Some(host), .. } = self.role else { return };
        let msg = Msg::Falls { id: NOBODY, ms: self.net.millis(), falls: vec![Fall { reference: 0, ..fall }] };
        self.sock_send(&msg, host);
    }

    /// The falling bodies heard since the last call (a guest's), oldest first.
    pub fn take_falls(&mut self) -> Vec<FallsHeard> {
        self.falls.heard.drain(..).collect()
    }

    /// How long peer `p` may be quiet before it is dropped ([`Session::set_bodies`]);
    /// none for one that said goodbye and whose body does not stay.
    fn quiet_limit(&self, p: &Peer) -> Option<Duration> {
        match self.bodies.get(&p.id).filter(|(g, _)| *g == p.generation) {
            Some((_, d)) => Some(*d),
            None if p.left => None,
            None => Some(GRACE),
        }
    }

    /// An online server's sessions as its game knows them now (`crate::sessions`): from
    /// now on what it sends to one player (a reliable item, progress for one, a hit, an
    /// answer to its steps, its actors, its name, its admission, a kick) goes only to the
    /// player of that slot whose generation the game names. A new player the link put in
    /// a slot before the game heard of it hears nothing meant for the last one.
    ///
    /// Each also names its player's public id (0 before its character is loaded): what
    /// the host tells the others of that player names it so (protocol 183, §26.57), and a
    /// player with none is named to nobody.
    pub fn set_sessions(&mut self, sessions: HashMap<u8, (u32, PlayerId)>) {
        for p in &mut self.peers {
            let pid = sessions.get(&p.id).filter(|(g, _)| *g == p.generation).map_or(0, |(_, pid)| *pid);
            if p.pid != pid {
                p.pid = pid;
                self.last_names = None;
            }
        }
        self.sessions = Some(sessions);
    }

    /// Whether what the game addresses to slot `id` goes (module notes, [`Session::set_sessions`]).
    fn meant(&self, id: u8) -> bool {
        self.sessions.as_ref().is_none_or(|m| self.peers.iter().find(|p| p.id == id).is_some_and(|p| m.get(&id).map(|v| v.0) == Some(p.generation)))
    }

    /// This game's player's public id as the others know it: a guest's once the server's
    /// names say it; the server's own messages go out as [`NOBODY`]'s.
    pub fn me(&self) -> Option<PlayerId> {
        match &self.role {
            Role::Host => Some(NOBODY),
            Role::Guest { .. } => self.me,
        }
    }

    /// The public id of the server's player in slot `id` ([`NOBODY`] before its character is
    /// loaded, and for slot 0, the server's own).
    pub fn public_of(&self, id: u8) -> PlayerId {
        if id == 0 {
            return NOBODY;
        }
        self.peers.iter().find(|p| p.id == id).map_or(NOBODY, |p| p.pid)
    }

    /// The key a peer is named by in this side's events: its slot on the host, its public id
    /// on a guest.
    fn key(host: bool, p: &Peer) -> PlayerId {
        if host {
            PlayerId::from(p.id)
        } else {
            p.pid
        }
    }

    /// Let player `id` in (module notes); a new player in its slot is not.
    pub fn admit(&mut self, id: u8) {
        if !self.meant(id) {
            return;
        }
        if let Some(a) = &mut self.admitted {
            a.insert(id);
        }
    }

    /// A host's: player `id` is called `name` (its account's), whatever its Hellos say.
    pub fn name_guest(&mut self, id: u8, name: &str) {
        if !self.meant(id) {
            return;
        }
        let name = truncate(name);
        if let Some(p) = self.peers.iter_mut().find(|p| p.id == id) {
            p.named = true;
            if p.name != name {
                p.name = name;
                self.last_names = None;
            }
        }
    }

    /// Whether player `id` is let in (always, without the log-in gate).
    pub fn admitted(&self, id: u8) -> bool {
        id == 0 || self.admitted.as_ref().is_none_or(|a| a.contains(&id))
    }

    /// What the guard refused so far.
    pub fn guard_counts(&self) -> GuardCounts {
        let (links, kept) = self.net.guard_counts();
        GuardCounts { links, per_address: self.refused_address, kept, other_builds: self.other_builds, last_other_build: self.last_other_build, wrong_way: self.wrong_way.0, last_wrong_way: self.wrong_way.1 }
    }

    /// A host's: which guests each guest hears (module notes): for each guest id, the
    /// others whose state, look and animations go to it. A guest not in the map hears
    /// every one.
    pub fn set_interest(&mut self, interest: HashMap<u8, Vec<u8>>) {
        self.interest = Some(interest);
    }

    /// Whether guest `to` hears guest `from` ([`Session::set_interest`]); nobody hears a
    /// guest not let in, nor it anyone (module notes).
    fn hears(&self, to: u8, from: u8) -> bool {
        if !self.admitted(from) || !self.admitted(to) {
            return false;
        }
        from == 0 || self.interest.as_ref().and_then(|m| m.get(&to)).is_none_or(|s| s.contains(&from))
    }

    /// The addresses of the guests that hear guest `from`, it aside.
    fn hearers(&self, from: u8) -> Vec<SocketAddr> {
        self.peers.iter().filter(|o| o.id != from && self.hears(o.id, from)).filter_map(|o| o.addr).collect()
    }

    /// The host's own name, for the guests ([`Msg::Names`]).
    pub fn set_name(&mut self, name: &str) {
        let name = truncate(name);
        if name != self.own_name {
            self.own_name = name;
            self.last_names = None;
        }
    }

    /// The lines the host's NPCs are saying now; [`Session::tick`] sends them every
    /// [`LINES_EVERY`], and at once when a line starts or ends. At most [`LINES_MAX`].
    pub fn set_lines(&mut self, mut lines: Vec<LineView>) {
        lines.truncate(LINES_MAX);
        self.lines = lines;
    }

    /// One of the host's lists now (`list`, [`Msg::Presence`]); [`Session::tick`] sends a
    /// page of each every [`PRESENCE_EVERY`], from the first page again when it changed.
    pub fn set_presence(&mut self, list: u8, refs: Vec<(u32, bool)>) {
        let Some(l) = self.lists.get_mut(list as usize) else { return };
        if refs != l.refs {
            l.refs = refs;
            l.serial = l.serial.wrapping_add(1);
            l.page = 0;
        }
    }

    /// What the host's NPCs wear and hold now ([`Msg::Wear`]): each one's reference and
    /// its worn armour and weapon. [`Session::tick`] sends a page every [`WEAR_EVERY`],
    /// round and round (a lost page comes again); an entry has at most [`WEAR_ITEMS`].
    pub fn set_wear(&mut self, mut npcs: Vec<(u32, Vec<u32>)>) {
        for (_, items) in &mut npcs {
            items.truncate(WEAR_ITEMS);
        }
        self.wear = npcs;
    }

    /// This player opened (`open`) or closed door `reference` (the host: or its world
    /// did): to the host, or from the host to every guest ([`HIT_COPIES`] times).
    pub fn send_door(&mut self, reference: u32, open: bool) {
        let msg = Msg::Door { reference, open };
        let to: Vec<SocketAddr> = match &self.role {
            Role::Host => self.peers.iter().filter_map(|p| p.addr).collect(),
            Role::Guest { host: Some(host), .. } => vec![*host],
            Role::Guest { .. } => Vec::new(),
        };
        for addr in to {
            for _ in 0..HIT_COPIES {
                self.sock_send(&msg, addr);
            }
        }
    }

    /// This guest lit campfire `reference`: to the host ([`HIT_COPIES`] times). A host
    /// sends nothing: its list says it ([`LIST_CAMPFIRE`]).
    pub fn send_campfire(&mut self, reference: u32) {
        let Role::Guest { host: Some(host), .. } = &self.role else { return };
        let (host, msg) = (*host, Msg::Campfire { reference });
        for _ in 0..HIT_COPIES {
            self.sock_send(&msg, host);
        }
    }

    /// This player unlocked `reference` (a terminal: hacked): to the host, or from the host
    /// to every guest ([`HIT_COPIES`] times).
    pub fn send_unlock(&mut self, reference: u32, terminal: bool) {
        let msg = Msg::Unlock { reference, terminal };
        let to: Vec<SocketAddr> = match &self.role {
            Role::Host => self.peers.iter().filter_map(|p| p.addr).collect(),
            Role::Guest { host: Some(host), .. } => vec![*host],
            Role::Guest { .. } => Vec::new(),
        };
        for addr in to {
            for _ in 0..HIT_COPIES {
                self.sock_send(&msg, addr);
            }
        }
    }

    /// What this player's table shows now (`None`: not at one). [`Session::tick`] sends it
    /// every [`TABLE_EVERY`], and at once when it changes; leaving says so
    /// ([`TABLE_LEFT`], [`HIT_COPIES`] times). One longer than [`TABLE_MAX`] is not sent.
    pub fn set_table(&mut self, view: Option<TableView>) {
        if view.as_ref().is_some_and(|v| v.blob.len() > TABLE_MAX || v.game == TABLE_LEFT || v.game & TABLE_ACTION != 0) {
            return;
        }
        if view == self.table {
            return;
        }
        let Some(view) = view else {
            if let Some(old) = self.table.take() {
                for _ in 0..HIT_COPIES {
                    self.send_table(old.table, TABLE_LEFT, Vec::new());
                }
            }
            return;
        };
        self.table = Some(view);
        self.last_table = None;
    }

    /// An action for a table's owner (its game's own encoding; `game` without
    /// [`TABLE_ACTION`]): to everyone through the host, [`HIT_COPIES`] times, taken once.
    pub fn send_table_action(&mut self, table: u32, game: u8, blob: Vec<u8>) {
        if blob.len() > TABLE_MAX {
            return;
        }
        let msg = self.table_msg(table, game | TABLE_ACTION, blob);
        for _ in 0..HIT_COPIES {
            self.to_all(msg.as_ref());
        }
    }

    fn send_table(&mut self, table: u32, game: u8, blob: Vec<u8>) {
        let msg = self.table_msg(table, game, blob);
        self.to_all(msg.as_ref());
    }

    fn table_msg(&mut self, table: u32, game: u8, blob: Vec<u8>) -> Option<Msg> {
        self.id()?;
        let id = self.me().unwrap_or(NOBODY);
        self.table_seq = self.table_seq.wrapping_add(1);
        Some(Msg::Table { id, table, game, seq: self.table_seq, blob })
    }

    /// To every guest (the host), or to the host (a guest).
    fn to_all(&self, msg: Option<&Msg>) {
        let Some(msg) = msg else { return };
        match &self.role {
            Role::Host => {
                for addr in self.peers.iter().filter_map(|p| p.addr) {
                    self.sock_send(msg, addr);
                }
            }
            Role::Guest { host: Some(host), .. } => self.sock_send(msg, *host),
            Role::Guest { .. } => {}
        }
    }

    /// Whether a table message from `id` is new: a view newer than the last, an action
    /// not yet taken.
    fn table_fresh(&mut self, id: PlayerId, game: u8, seq: u32) -> bool {
        let i = match self.table_heard.iter().position(|h| h.0 == id) {
            Some(i) => i,
            None => {
                self.table_heard.push((id, None, VecDeque::new()));
                self.table_heard.len() - 1
            }
        };
        let h = &mut self.table_heard[i];
        if game & TABLE_ACTION != 0 {
            if h.2.contains(&seq) {
                return false;
            }
            if h.2.len() == ACTIONS_KEPT {
                h.2.pop_front();
            }
            h.2.push_back(seq);
            return true;
        }
        if h.1.is_some_and(|l| !fresh(seq, l)) {
            return false;
        }
        h.1 = Some(seq);
        true
    }

    /// This player plays an animation for an item: to the host, which passes it on, or
    /// from the host to every guest ([`HIT_COPIES`] times). Text longer than
    /// [`ANIM_TEXT_MAX`] is not sent.
    pub fn send_anim(&mut self, cue: AnimCue) {
        if self.id().is_none() {
            return;
        }
        let id = self.me().unwrap_or(NOBODY);
        if cue.edid.len() > ANIM_TEXT_MAX || cue.clip.len() > ANIM_TEXT_MAX {
            return;
        }
        self.anims.seq = self.anims.seq.wrapping_add(1);
        let msg = Msg::Anim { id, seq: self.anims.seq, cue };
        let to: Vec<SocketAddr> = match &self.role {
            Role::Host => self.peers.iter().filter_map(|p| p.addr).collect(),
            Role::Guest { host: Some(host), .. } => vec![*host],
            Role::Guest { .. } => Vec::new(),
        };
        for addr in to {
            for _ in 0..HIT_COPIES {
                self.sock_send(&msg, addr);
            }
        }
    }

    /// Shared progression ([`Progress`]): to the host, which passes it on, or from the
    /// host to every guest ([`HIT_COPIES`] times). A guest's [`Progress::host_only`] one is
    /// not sent.
    pub fn send_progress(&mut self, what: Progress) {
        let Some(id) = self.id() else { return };
        if what.host_only() && id != 0 {
            return;
        }
        self.progress.seq = self.progress.seq.wrapping_add(1);
        let one = what.for_one().filter(|_| id == 0);
        if one.is_some_and(|o| !self.meant(o)) {
            return;
        }
        let msg = Msg::Progress { id: self.me().unwrap_or(NOBODY), seq: self.progress.seq, what };
        let to: Vec<SocketAddr> = match &self.role {
            Role::Host => self.peers.iter().filter(|p| one.is_none_or(|o| p.id == o)).filter_map(|p| p.addr).collect(),
            Role::Guest { host: Some(host), .. } => vec![*host],
            Role::Guest { .. } => Vec::new(),
        };
        for addr in to {
            for _ in 0..HIT_COPIES {
                self.sock_send(&msg, addr);
            }
        }
    }

    /// An NPC's hit on guest `id`, for that guest to take (as [`Session::send_hit`]; host
    /// only).
    pub fn send_hit_to(&mut self, id: u8, hit: Vec<u8>) {
        if !self.is_host() || hit.len() > HIT_MAX || !self.meant(id) {
            return;
        }
        let Some(addr) = self.peers.iter().find(|p| p.id == id).and_then(|p| p.addr) else { return };
        self.hit_seq = self.hit_seq.wrapping_add(1);
        let msg = Msg::Hit { id: self.hit_seq, hit };
        for _ in 0..HIT_COPIES {
            self.sock_send(&msg, addr);
        }
    }

    pub fn is_host(&self) -> bool {
        matches!(self.role, Role::Host)
    }

    /// This game's peer id: 0 for the host, the host's answer for a guest.
    pub fn id(&self) -> Option<u8> {
        match &self.role {
            Role::Host => Some(0),
            Role::Guest { id, .. } => *id,
        }
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.net.local_addr()
    }

    /// This game's newest player state; [`Session::tick`] sends it at [`SEND_HZ`], as one
    /// that stands still ([`more_flag::STILL`]) once none newer came for [`STATE_OLD`].
    pub fn set_state(&mut self, state: PlayerState) {
        self.state = Some(state);
        self.state_at = None;
    }

    /// This game's player's look, sent every [`LOOK_EVERY`] (and at once when it changes);
    /// one longer than [`LOOK_MAX`] is not sent.
    pub fn set_look(&mut self, look: Vec<u8>) {
        if look.len() > LOOK_MAX {
            return;
        }
        if self.look.as_ref() != Some(&look) {
            self.last_look = None;
        }
        self.look = Some(look);
    }

    /// Queue `item` on the reliable stream: a host's to guest `to` (None: every guest), a
    /// guest's to the host (`to` is ignored).
    ///
    /// The item goes on its lane (`crate::repl::lane_of`). A lane past its limit (online-
    /// server.md §26.52) takes nothing more: on the host, the state lane is started again
    /// as a new generation the first time (the layer above sends the whole state again:
    /// the fresh state in place of what waited), and a player whose lane runs over again
    /// within [`OVER_AGAIN`], or whose operations' or bulk lane runs over, is to be sent
    /// away ([`Overflow::Closing`]: the game kicks it with the reason, or the link does
    /// after [`DOOMED_FOR`]). On a guest the item is dropped. Each is an
    /// [`Event::Overflow`].
    pub fn send_reliable(&mut self, to: Option<u8>, item: Vec<u8>) {
        if to.is_some_and(|t| !self.meant(t)) {
            return;
        }
        let host = self.is_host();
        let lane = crate::repl::lane_of(&item, host);
        let (limits, now) = (self.limits, self.net.now());
        if !host {
            if let Pushed::Over(l) = self.rel.push(lane, item, &limits) {
                let r = self.rel.get(l);
                self.events.push(Event::Overflow { id: 0, lane: l, items: r.pending(), bytes: r.pending_bytes(), action: Overflow::Dropped });
            }
            return;
        }
        let mut welcome = Vec::new();
        let bodies = &self.bodies;
        for p in self.peers.iter_mut().filter(|p| to.is_none_or(|t| t == p.id)) {
            // One that said goodbye reads nothing more ([`Session::set_bodies`]).
            if p.doomed.is_some() || p.left {
                continue;
            }
            let Pushed::Over(l) = p.rel.push(lane, item.clone(), &limits) else { continue };
            let r = p.rel.get(l);
            let (items, bytes) = (r.pending(), r.pending_bytes());
            let again = p.over_at.is_some_and(|t| now.saturating_duration_since(t) < OVER_AGAIN);
            p.over_at = Some(now);
            // A quiet player whose body stays is not sent away for what waits for it (it
            // would take its body out of the world early): its stream starts again.
            let stays = p.lost && bodies.get(&p.id).is_some_and(|(g, _)| *g == p.generation);
            let action = if l == Lane::State && !again || stays {
                p.epoch = next_epoch(p.epoch);
                p.rel = Lanes::new();
                p.spoken = false;
                p.high = [false; 3];
                if let Some(addr) = p.addr {
                    welcome.push((Msg::Welcome { id: p.id, epoch: p.epoch }, addr));
                }
                Overflow::Restarted
            } else {
                p.doomed = Some(now);
                Overflow::Closing
            };
            self.events.push(Event::Overflow { id: p.id, lane: l, items, bytes, action });
            if action == Overflow::Restarted {
                self.events.push(Event::RelReset { id: p.id });
            }
        }
        for (msg, addr) in welcome {
            self.sock_send(&msg, addr);
        }
    }

    /// Each lane's limit (`crate::rel::Limits`; a server's settings).
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Whether `lane` to player `to` (a guest: to the host) takes `items` more now.
    pub fn room(&self, to: u8, lane: Lane, items: usize) -> bool {
        let l = self.limits.of(lane);
        let r = if self.is_host() {
            match self.peers.iter().find(|p| p.id == to) {
                Some(p) if p.doomed.is_none() => p.rel.get(lane),
                _ => return false,
            }
        } else {
            self.rel.get(lane)
        };
        r.pending() + items <= l.items && r.pending_bytes() + items * crate::rel::ITEM_MAX <= l.bytes
    }

    /// Each player's lanes now (the host: each guest's; a guest: its own to the host).
    pub fn queues(&self, now: Instant) -> Vec<Queues> {
        let one = |id: u8, l: &Lanes, doomed: bool| Queues {
            id,
            lanes: [Lane::State, Lane::Ops, Lane::Bulk].map(|lane| {
                let r = l.get(lane);
                LaneLoad { items: r.pending(), bytes: r.pending_bytes(), oldest_ms: r.oldest(now).map_or(0, |d| d.as_millis().min(u128::from(u32::MAX)) as u32) }
            }),
            doomed,
        };
        match &self.role {
            Role::Host => self.peers.iter().map(|p| one(p.id, &p.rel, p.doomed.is_some())).collect(),
            Role::Guest { .. } => vec![one(0, &self.rel, false)],
        }
    }

    /// How long a guest's reliable items have waited with none of them acknowledged (`None`:
    /// nothing waits, or the host is lost and nothing goes). A host that is heard but takes
    /// nothing (its game's frame stands still, only the way there is cut) shows here.
    pub fn unanswered(&self, now: Instant) -> Option<Duration> {
        self.rel.stalled_for(now)
    }

    /// Ticks whose receiving stopped short so far (module notes: [`EVENTS_HELD`],
    /// [`RECEIVE_BUDGET`]).
    pub fn deferred_ticks(&self) -> u64 {
        self.deferred_ticks
    }

    /// Lanes past three quarters of their limit become [`Event::QueueHigh`] once, until
    /// they are under half again; players to be sent away past [`DOOMED_FOR`] are.
    fn watch_queues(&mut self, now: Instant) {
        let limits = self.limits;
        let mut gone = Vec::new();
        for p in self.peers.iter_mut() {
            if p.doomed.is_some_and(|t| now.saturating_duration_since(t) >= DOOMED_FOR) {
                gone.push(p.id);
                continue;
            }
            for lane in [Lane::State, Lane::Ops, Lane::Bulk] {
                let (r, l) = (p.rel.get(lane), limits.of(lane));
                let fill = (r.pending() as f32 / l.items as f32).max(r.pending_bytes() as f32 / l.bytes as f32);
                let high = &mut p.high[lane as usize];
                if !*high && fill >= 0.75 {
                    *high = true;
                    self.events.push(Event::QueueHigh { id: p.id, lane, items: r.pending(), bytes: r.pending_bytes() });
                } else if *high && fill < 0.5 {
                    *high = false;
                }
            }
        }
        for id in gone {
            self.send_away(id);
        }
    }

    /// The host's moving actors for guest `to`, sent now.
    /// A guest's movement steps from number `first` on, to the host (§18.2).
    pub fn send_inputs(&mut self, first: u32, frames: &[InputFrame]) {
        let Role::Guest { host: Some(host), id: Some(_), .. } = self.role else { return };
        let skip = frames.len().saturating_sub(INPUTS_MAX);
        self.sock_send(&Msg::Inputs { first: first.wrapping_add(skip as u32), frames: frames[skip..].to_vec() }, host);
    }

    /// The host sends player `id` away (an online server's `kick`, online-server.md §26):
    /// it hears the host's goodbye and leaves, the others hear it gone. Whether it was here.
    pub fn kick(&mut self, id: u8) -> bool {
        self.meant(id) && self.send_away(id)
    }

    fn send_away(&mut self, id: u8) -> bool {
        if !self.is_host() || id == 0 {
            return false;
        }
        let Some(i) = self.peers.iter().position(|p| p.id == id) else { return false };
        if let Some(addr) = self.peers[i].addr {
            for _ in 0..BYE_COPIES {
                self.sock_send(&Msg::Bye { id: 0 }, addr);
            }
        }
        let p = self.peers.remove(i);
        self.relay_bye(p.pid);
        self.events.push(Event::Left(PlayerId::from(id)));
        true
    }

    /// The session of the player in slot `id` now (host only): its slot and generation.
    pub fn session(&self, id: u8) -> Option<crate::sessions::SessionId> {
        if !self.is_host() {
            return None;
        }
        self.peers.iter().find(|p| p.id == id).map(|p| crate::sessions::SessionId::new(id, p.generation))
    }

    /// Whether `session` is the player in its slot now (a dropout keeps it so; a new
    /// player in the slot is another).
    pub fn is_session(&self, session: crate::sessions::SessionId) -> bool {
        self.session(session.slot()) == Some(session)
    }

    /// [`Session::kick`], only if `session` is still the player in its slot.
    pub fn kick_session(&mut self, session: crate::sessions::SessionId) -> bool {
        self.is_session(session) && self.send_away(session.slot())
    }

    /// The host's answer to guest `to`'s steps (§18.2).
    pub fn send_move_ack(&mut self, to: u8, ack: MoveAck) {
        if !self.meant(to) {
            return;
        }
        let Some(addr) = self.peers.iter().find(|p| p.id == to).and_then(|p| p.addr) else { return };
        self.sock_send(&Msg::MoveAck(ack), addr);
    }

    pub fn send_actors(&mut self, to: u8, poses: &[ActorPose]) {
        if !self.meant(to) {
            return;
        }
        let Some(addr) = self.peers.iter().find(|p| p.id == to).and_then(|p| p.addr) else { return };
        self.actor_seq = self.actor_seq.wrapping_add(1);
        for chunk in poses.chunks(crate::repl::ACTORS_PER_PACKET) {
            self.sock_send(&Msg::Actors { seq: self.actor_seq, ms: self.net.millis(), poses: chunk.to_vec() }, addr);
        }
    }

    /// Bytes sent to and heard from each player (the host: 0) so far, with the items
    /// waiting on its reliable stream and those sent again.
    pub fn traffic(&self) -> Vec<Traffic> {
        let of = |a: Option<SocketAddr>| a.map_or((0, 0), |a| self.net.traffic(a));
        match &self.role {
            Role::Host => self
                .peers
                .iter()
                .map(|p| {
                    let (out, inb) = of(p.addr);
                    Traffic { id: p.id, sent: out, heard: inb, pending: p.rel.pending(), resent: p.rel.resent() }
                })
                .collect(),
            Role::Guest { host, .. } => {
                let (out, inb) = of(*host);
                vec![Traffic { id: 0, sent: out, heard: inb, pending: self.rel.pending(), resent: self.rel.resent() }]
            }
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Read every waiting packet, send this game's state when it is due, say Hello while
    /// a guest has no answer, and mark quiet peers lost or gone.
    pub fn tick(&mut self, now: Instant) {
        self.net.set_now(now);
        self.receive(now);
        self.check_peers(now);
        self.show_bodies(now);
        if self.is_host() {
            self.watch_queues(now);
        }
        // The host forgets links no player is heard on (module notes), once a second.
        if self.is_host() && self.last_prune.is_none_or(|t| now - t >= Duration::from_secs(1)) {
            self.last_prune = Some(now);
            let addrs: Vec<SocketAddr> = self.peers.iter().filter_map(|p| p.addr).collect();
            self.net.prune(|a| addrs.contains(&a), now);
            self.net.prune_traffic(|a| addrs.contains(&a), now);
        }
        if let Role::Guest { candidates, host, token, name, id, last_heard, last_hello, host_lost, asked, gone } = &mut self.role {
            if *gone {
                return;
            }
            let silent = now - *last_heard;
            if id.is_some() && !*host_lost && silent >= LOST_AFTER {
                *host_lost = true;
                self.events.push(Event::HostLost);
            }
            if silent >= GRACE {
                *gone = true;
                self.events.push(Event::HostGone);
                return;
            }
            // Hello until welcomed, and again while the host is lost or asks who this is:
            // the host may have dropped this address, or restarted and forgotten everyone.
            // A stream with the host that stopped while the host is heard (online-server.md
            // §26.50): a Hello asks for a new one.
            if *host_lost {
                self.rel.fresh();
            } else if id.is_some() && !self.restream && self.rel.stalled_for(now).is_some_and(|w| w >= crate::rel::STALL) {
                self.restream = true;
                *asked = true;
                self.events.push(Event::Stalled { id: 0 });
            }
            if (id.is_none() || *host_lost || *asked) && last_hello.is_none_or(|t| now - t >= HELLO_EVERY) {
                *asked = false;
                // The stream it follows, so a Hello again (the host lost a while, the
                // answer lost on the way) keeps it; another when it wants a new one.
                // 0 only from a game that follows none yet (one that just started).
                let epoch = self.host_epoch.map_or(0, |e| if self.restream { other_epoch(e) } else { e });
                let hello = Msg::Hello { token: *token, epoch, name: name.clone() };
                // Until one answers, every address the name gave; then that one. Sealed once
                // the link with it is ready; until then the handshake is asked (again).
                let to: Vec<SocketAddr> = host.iter().chain(candidates.iter().filter(|_| host.is_none())).copied().collect();
                *last_hello = Some(now);
                for to in to {
                    if self.net.ready(to) {
                        self.sock_send(&hello, to);
                    } else {
                        self.net.ask_handshake(to, VERSION);
                    }
                }
            }
        }
        let due = self.last_send.is_none_or(|t| now - t >= Duration::from_secs(1) / SEND_HZ);
        if let (true, Some(_)) = (due, self.id()) {
            let id = self.me().unwrap_or(NOBODY);
            let msg = match self.state {
                Some(mut state) => {
                    if now - *self.state_at.get_or_insert(now) >= STATE_OLD {
                        state.more |= more_flag::STILL;
                    }
                    self.seq = self.seq.wrapping_add(1);
                    Msg::State { id, seq: self.seq, state }
                }
                None => Msg::Ping,
            };
            match &self.role {
                Role::Host => {
                    for addr in self.peers.iter().filter_map(|p| p.addr) {
                        self.sock_send(&msg, addr);
                    }
                }
                Role::Guest { host: Some(host), .. } => self.sock_send(&msg, *host),
                Role::Guest { .. } => {}
            }
            self.last_send = Some(now);
        }
        let npcs_due = self.last_npcs.is_none_or(|t| now - t >= Duration::from_secs(1) / NPC_HZ);
        if npcs_due && self.is_host() && !self.npcs.is_empty() {
            self.npc_seq = self.npc_seq.wrapping_add(1);
            for chunk in self.npcs.chunks(NPCS_PER_PACKET) {
                let msg = Msg::Npcs { seq: self.npc_seq, npcs: chunk.to_vec() };
                for addr in self.peers.iter().filter_map(|p| p.addr) {
                    self.sock_send(&msg, addr);
                }
            }
            self.last_npcs = Some(now);
        }
        if let (true, Some(c)) = (self.is_host(), self.clock) {
            if self.last_clock.is_none_or(|t| now - t >= CLOCK_EVERY) {
                let msg = Msg::Clock(c);
                for addr in self.peers.iter().filter_map(|p| p.addr) {
                    self.sock_send(&msg, addr);
                }
                self.last_clock = Some(now);
            }
        }
        if self.is_host() && !self.peers.is_empty() && self.last_names.is_none_or(|t| now - t >= NAMES_EVERY) {
            // By public id: a player whose character is not loaded yet is on nobody's list.
            let names: Vec<(PlayerId, String)> = std::iter::once((NOBODY, self.own_name.clone())).chain(self.peers.iter().filter(|p| p.pid != NOBODY && self.admitted(p.id)).map(|p| (p.pid, p.name.clone()))).collect();
            for page in names.chunks(NAMES_PAGE) {
                for p in self.peers.iter().filter(|p| p.addr.is_some()) {
                    let msg = Msg::Names { you: p.pid, names: page.to_vec() };
                    self.sock_send(&msg, p.addr.unwrap_or(SocketAddr::from(([0, 0, 0, 0], 0))));
                }
            }
            self.last_names = Some(now);
        }
        if self.is_host() && !self.peers.is_empty() && self.last_presence.is_none_or(|t| now - t >= PRESENCE_EVERY) {
            for list in 0..LISTS {
                let l = &self.lists[list];
                let pages = l.refs.len().div_ceil(PRESENCE_PAGE).max(1);
                let page = l.page % pages;
                let refs = l.refs.iter().skip(page * PRESENCE_PAGE).take(PRESENCE_PAGE).copied().collect();
                let msg = Msg::Presence { list: list as u8, serial: l.serial, page: page as u16, pages: pages as u16, refs };
                for addr in self.peers.iter().filter_map(|p| p.addr) {
                    self.sock_send(&msg, addr);
                }
                self.lists[list].page = (page + 1) % pages;
            }
            self.last_presence = Some(now);
        }
        if self.is_host() && !self.peers.is_empty() && !self.wear.is_empty() && self.last_wear.is_none_or(|t| now - t >= WEAR_EVERY) {
            let pages = self.wear.len().div_ceil(WEAR_PAGE);
            let page = self.wear_page % pages;
            let npcs = self.wear.iter().skip(page * WEAR_PAGE).take(WEAR_PAGE).cloned().collect();
            let msg = Msg::Wear { npcs };
            for addr in self.peers.iter().filter_map(|p| p.addr) {
                self.sock_send(&msg, addr);
            }
            self.wear_page = (page + 1) % pages;
            self.last_wear = Some(now);
        }
        if self.is_host() {
            let said: Vec<(u32, u32)> = self.lines.iter().map(|l| (l.speaker, l.info)).collect();
            let due = match &self.last_lines {
                None => !said.is_empty(),
                Some((t, sent)) => *sent != said || (!said.is_empty() && now - *t >= LINES_EVERY),
            };
            if due {
                self.lines_seq = self.lines_seq.wrapping_add(1);
                let msg = Msg::Lines { seq: self.lines_seq, lines: self.lines.clone() };
                for addr in self.peers.iter().filter_map(|p| p.addr) {
                    self.sock_send(&msg, addr);
                }
                self.last_lines = Some((now, said));
            }
        }
        if let Some(v) = self.table.clone() {
            if self.last_table.is_none_or(|t| now - t >= TABLE_EVERY) && self.id().is_some() {
                self.send_table(v.table, v.game, v.blob);
                self.last_table = Some(now);
            }
        }
        // The reliable streams: what is due, and acknowledgements.
        if self.is_host() {
            let mut out = Vec::new();
            for p in self.peers.iter_mut() {
                // A stream to a player who is heard but takes nothing of it (online-server.md
                // §26.50: live pings, no changes): a new generation, told at once, and the
                // layer above sends its whole state again. Away, the wait does not count.
                if p.lost {
                    p.rel.fresh();
                } else if p.doomed.is_none() && p.rel.stalled_for(now).is_some_and(|w| w >= crate::rel::STALL) && p.stalled_at.is_some_and(|t| now.saturating_duration_since(t) < OVER_AGAIN) {
                    // Seen stopped again within a minute (online-server.md §26.52: a client on
                    // a link too slow for the area's state stopped every 6 s, and each time
                    // the whole area went to it again): sent away.
                    p.doomed = Some(now);
                    p.rel.fresh();
                    let r = p.rel.get(Lane::State);
                    self.events.push(Event::Stalled { id: p.id });
                    self.events.push(Event::Overflow { id: p.id, lane: Lane::State, items: r.pending(), bytes: r.pending_bytes(), action: Overflow::Closing });
                } else if p.doomed.is_none() && p.rel.stalled_for(now).is_some_and(|w| w >= crate::rel::STALL) {
                    p.stalled_at = Some(now);
                    p.epoch = next_epoch(p.epoch);
                    p.rel = Lanes::new();
                    p.spoken = false;
                    self.events.push(Event::Stalled { id: p.id });
                    self.events.push(Event::RelReset { id: p.id });
                    if let Some(addr) = p.addr {
                        out.push((Msg::Welcome { id: p.id, epoch: p.epoch }, addr));
                    }
                }
                if let Some(addr) = p.addr.filter(|_| !p.lost) {
                    for (lane, frame) in p.rel.frames(now, REL_PACKETS) {
                        out.push((Msg::Rel { epoch: p.epoch, lane: lane as u8, frame }, addr));
                    }
                }
            }
            for (msg, addr) in out {
                self.sock_send(&msg, addr);
            }
        } else if let (Some(epoch), Role::Guest { host: Some(host), id: Some(_), host_lost: false, .. }) = (self.host_epoch, &self.role) {
            // Not to a host it does not hear, as the host's go to no lost guest: all that
            // waited went again every `RESEND`, 350 KB/s by the end of a 2-minute drop
            // (online-server.md §26.317). Its Hello and its states go on, and what waited
            // goes at once when the host is heard.
            let host = *host;
            for (lane, frame) in self.rel.frames(now, REL_PACKETS) {
                self.sock_send(&Msg::Rel { epoch, lane: lane as u8, frame }, host);
            }
        }
        let look_due = self.last_look.is_none_or(|t| now - t >= LOOK_EVERY);
        if let (true, Some(look), Some(_)) = (look_due, self.look.clone(), self.id()) {
            let msg = Msg::Look { id: self.me().unwrap_or(NOBODY), look };
            match &self.role {
                Role::Host => {
                    for addr in self.peers.iter().filter_map(|p| p.addr) {
                        self.sock_send(&msg, addr);
                    }
                }
                Role::Guest { host: Some(host), .. } => self.sock_send(&msg, *host),
                Role::Guest { .. } => {}
            }
            self.last_look = Some(now);
        }
    }

    /// A message to `to`, sealed for it (`transport`); nothing goes before the link is
    /// ready.
    fn sock_send(&self, msg: &Msg, to: SocketAddr) {
        let bytes = encode(msg);
        if LockStats::on() {
            count_sent(msg, bytes.len());
        }
        self.net.send(&bytes, to, VERSION);
    }

    /// What waits on the wire, within the tick's budget (module notes, online-server.md
    /// §26.52): at most [`RECEIVE_BUDGET`] packets, and nothing while the events not yet
    /// taken are past [`EVENTS_HELD`] (a game whose frame stalls). What is left waits on
    /// the wire; what the wire then drops, a reliable lane sends again.
    fn receive(&mut self, now: Instant) {
        let mut buf = [0u8; 1500];
        let mut n_left = RECEIVE_BUDGET;
        while n_left > 0 && self.events.len() < EVENTS_HELD {
            let Some((n, from)) = self.net.receive(&mut buf) else { return };
            self.handle(&buf[..n], from, now);
            n_left -= 1;
        }
        self.deferred_ticks += 1;
    }

    fn handle(&mut self, bytes: &[u8], from: SocketAddr, now: Instant) {
        // Another build's packet (the magic of the builds before online stage 9, or this
        // magic with another version): it cannot read this build's answer, nor this build
        // its packets, so it is dropped unanswered, and counted for the server's log.
        if bytes.len() >= 6 && (bytes[..4] == OLD_MAGIC || (bytes[..4] == MAGIC && bytes[4..6] != VERSION.to_le_bytes())) {
            self.other_builds += 1;
            self.last_other_build = Some((from, u16::from_le_bytes([bytes[4], bytes[5]])));
            return;
        }
        if !crate::secure::is_layer(bytes) {
            return;
        }
        let host = self.is_host();
        let opened = self.net.open(from, VERSION, bytes, host, now);
        use crate::secure::Opened;
        match opened {
            Opened::Plain(inner) => self.handle_plain(&inner, from, now),
            Opened::Reply(r) => self.net.send_sealed(r, from),
            Opened::Ready(key) => {
                // Hello at once, sealed.
                if let Role::Guest { last_hello, asked, .. } = &mut self.role {
                    *last_hello = None;
                    *asked = true;
                }
                self.events.push(Event::HostKey { addr: from, key });
            }
            Opened::KeyChanged { pinned, heard } => self.events.push(Event::HostKeyChanged { addr: from, pinned, heard }),
            Opened::Reset => {
                if let Role::Guest { last_hello, asked, .. } = &mut self.role {
                    *last_hello = None;
                    *asked = true;
                }
            }
            // The host answering from another of its addresses: asked on its own.
            Opened::Unasked => {
                if let Role::Guest { candidates, host: None, .. } = &mut self.role {
                    if !candidates.contains(&from) {
                        candidates.push(from);
                    }
                    self.net.ask_handshake(from, VERSION);
                }
            }
            Opened::Nothing => {}
        }
    }

    /// A plain packet (opened from a sealed one) from `from`.
    fn handle_plain(&mut self, bytes: &[u8], from: SocketAddr, now: Instant) {
        if let Some(msg) = decode(bytes) {
            if self.is_host() {
                self.host_handle(msg, from, now);
            } else {
                self.guest_handle(msg, from, now);
            }
        }
    }

    /// The host: guest `i` of the peers is gone for good (its goodbye, or its game started
    /// again without one).
    fn says_bye(&mut self, i: usize, now: Instant) {
        // Its body stays in the world ([`Session::set_bodies`]): lost from now on, with no
        // address to hear it from or to send to, and the others are not told it left.
        if self.bodies.get(&self.peers[i].id).is_some_and(|(g, _)| *g == self.peers[i].generation) {
            let p = &mut self.peers[i];
            p.left = true;
            p.was = p.addr.take();
            p.last_heard = now;
            p.rel = Lanes::new();
            if !std::mem::replace(&mut p.lost, true) {
                self.events.push(Event::Lost(PlayerId::from(p.id)));
            }
            return;
        }
        let p = self.peers.remove(i);
        self.relay_bye(p.pid);
        self.events.push(Event::Left(PlayerId::from(p.id)));
    }

    fn host_handle(&mut self, msg: Msg, from: SocketAddr, now: Instant) {
        match msg {
            Msg::Hello { token, epoch: theirs, name } => {
                // The game of a guest that had spoken, started again (module notes): the
                // old one never said goodbye, so it is said for it, and this is a new guest.
                // From the old address it is that same game's, late on the way.
                if let Some(i) = self.peers.iter().position(|p| p.token == token && !p.left).filter(|_| theirs == 0) {
                    if self.peers[i].talked && self.peers[i].addr != Some(from) {
                        self.says_bye(i, now);
                    }
                }
                // A known token is a guest coming back, from wherever it now is.
                if let Some(p) = self.peers.iter_mut().find(|p| p.token == token && !p.left) {
                    p.addr = Some(from);
                    p.last_heard = now;
                    // It still follows the stream this side has for it (a Hello doubled, an
                    // answer lost, a dropout both sides rode out): the same Welcome again,
                    // nothing started again (online-server.md §26.50).
                    // So does a Hello sent before this stream's Welcome reached it (the
                    // guest has said nothing on the stream yet): starting another then
                    // threw away what the guest sent on the first (a log-in after the
                    // server started again, seen live).
                    if theirs != 0 && theirs == p.epoch || !p.spoken {
                        if !p.named {
                            p.name = truncate(&name);
                        }
                        let id = p.id;
                        let epoch = p.epoch;
                        if std::mem::take(&mut p.lost) {
                            self.events.push(Event::Back(PlayerId::from(id)));
                        }
                        self.sock_send(&Msg::Welcome { id, epoch }, from);
                        return;
                    }
                    // A game started again counts its states from the start.
                    p.last_seq = None;
                    if !p.named {
                        p.name = truncate(&name);
                    }
                    self.last_names = None;
                    let id = p.id;
                    // A Hello starts the reliable stream again (the guest may have started
                    // again, or lost what was on the way).
                    p.epoch = next_epoch(p.epoch);
                    p.rel = Lanes::new();
                    p.spoken = false;
                    let epoch = p.epoch;
                    self.events.push(Event::RelReset { id });
                    if std::mem::take(&mut p.lost) {
                        self.events.push(Event::Back(PlayerId::from(id)));
                    }
                    self.progress.forget(PlayerId::from(id));
                    self.anims.forget(PlayerId::from(id));
                    self.sock_send(&Msg::Welcome { id, epoch }, from);
                    return;
                }
                let free = (1..=MAX_GUESTS as u8).find(|i| self.peers.iter().all(|p| p.id != *i));
                let Some(id) = free.filter(|_| self.peers.len() < self.max_guests) else {
                    self.sock_send(&Msg::Full, from);
                    return;
                };
                // One address's players (module notes).
                let limited = self.net.guard().loopback || !from.ip().is_loopback();
                if limited && self.peers.iter().filter(|p| p.addr.is_some_and(|a| a.ip() == from.ip())).count() >= self.per_address {
                    self.refused_address += 1;
                    self.sock_send(&Msg::Full, from);
                    return;
                }
                // A new player in this slot is not let in yet.
                if let Some(a) = &mut self.admitted {
                    a.remove(&id);
                }
                // A stream number unlike a guest's last one in this slot, and unlike the
                // one a host game before this one gave it (a guest coming back to a host
                // started again kept that one: queue item 201).
                let epoch = ((token as u16) ^ (new_token() as u16)) | 1;
                // A new guest in a slot an earlier one had counts from 1 too.
                self.progress.forget(PlayerId::from(id));
                self.anims.forget(PlayerId::from(id));
                self.generations = self.generations.wrapping_add(1).max(1);
                let generation = self.generations;
                // A host without its game's sessions (a test, a plain link) names its
                // players to each other by their slots; an online server's by the public
                // ids its game gives ([`Session::set_sessions`]).
                let pid = if self.sessions.is_none() { PlayerId::from(id) } else { 0 };
                self.peers.push(Peer { addr: Some(from), token, name: truncate(&name), epoch, generation, pid, ..Peer::new(id, now) });
                self.last_names = None;
                self.sock_send(&Msg::Welcome { id, epoch }, from);
                self.events.push(Event::Joined { id: PlayerId::from(id), name, generation });
                self.events.push(Event::RelReset { id });
            }
            Msg::State { seq, state, .. } => {
                // The sender is the guest its address belongs to, whatever id it claims.
                let Some(p) = self.peers.iter_mut().find(|p| p.addr == Some(from)) else {
                    self.sock_send(&Msg::Who, from);
                    return;
                };
                p.last_heard = now;
                let id = p.id;
                if std::mem::take(&mut p.lost) {
                    self.events.push(Event::Back(PlayerId::from(id)));
                }
                if p.last_seq.is_some_and(|s| !fresh(seq, s)) {
                    return;
                }
                p.last_seq = Some(seq);
                let mut state = state;
                if let Some(c) = &self.cloaked {
                    state.more = if c.contains(&id) { state.more | more_flag::CLOAKED } else { state.more & !more_flag::CLOAKED };
                }
                // The game hears it as sent (its checks compare it with the stand-in); the
                // others with the server's word on it.
                let sent = state;
                if let Some(w) = self.server_word.get(&id) {
                    w.apply(&mut state);
                }
                p.state = Some(state);
                p.relayed = p.relayed.wrapping_add(1);
                // Named to the others by its public id, once it has one.
                let pid = p.pid;
                let relay = Msg::State { id: pid, seq: p.relayed, state };
                for addr in if self.held.contains(&id) || pid == NOBODY { Vec::new() } else { self.hearers(id) } {
                    self.sock_send(&relay, addr);
                }
                self.events.push(Event::State { id: PlayerId::from(id), state: sent });
            }
            Msg::Ping => {
                let Some(p) = self.peers.iter_mut().find(|p| p.addr == Some(from)) else {
                    self.sock_send(&Msg::Who, from);
                    return;
                };
                p.last_heard = now;
                let id = p.id;
                if std::mem::take(&mut p.lost) {
                    self.events.push(Event::Back(PlayerId::from(id)));
                }
            }
            Msg::Look { look, .. } => {
                let Some(p) = self.peers.iter_mut().find(|p| p.addr == Some(from)) else { return };
                let (id, pid) = (p.id, p.pid);
                if p.take_look(look.clone()) {
                    self.events.push(Event::Look { id: PlayerId::from(id), look: look.clone() });
                }
                // Each time (it comes again every LOOK_EVERY): a guest who joined since, or
                // came near since, has it.
                if pid != NOBODY {
                    let relay = Msg::Look { id: pid, look };
                    for addr in self.hearers(id) {
                        self.sock_send(&relay, addr);
                    }
                }
            }
            Msg::Bye { .. } => {
                if let Some(i) = self.peers.iter().position(|p| p.addr == Some(from)) {
                    self.says_bye(i, now);
                }
            }
            Msg::Hit { id: hit_id, hit } => {
                let Some(p) = self.peers.iter_mut().find(|p| p.addr == Some(from)) else { return };
                if p.hits.contains(&hit_id) {
                    return;
                }
                if p.hits.len() == HITS_KEPT {
                    p.hits.pop_front();
                }
                p.hits.push_back(hit_id);
                self.events.push(Event::Hit { id: p.id, hit });
            }
            // For the host's game, which checks it and sends on what it takes
            // (online-server.md §26.20): not passed on to the other guests here.
            Msg::Unlock { reference, terminal } => {
                let Some(id) = self.sender(from) else { return };
                self.events.push(Event::Unlocked { id, reference, terminal });
            }
            Msg::Campfire { reference } => {
                let Some(id) = self.peers.iter().find(|p| p.addr == Some(from)).map(|p| p.id) else { return };
                self.events.push(Event::Campfire { id, reference });
            }
            Msg::Door { reference, open } => {
                let Some(id) = self.sender(from) else { return };
                self.events.push(Event::Door { id, reference, open });
            }
            Msg::Table { table, game, seq, blob, .. } => {
                // The sender is the guest its address belongs to, whatever id it claims.
                let Some(id) = self.sender(from) else { return };
                if !self.table_fresh(PlayerId::from(id), game, seq) {
                    return;
                }
                let pid = self.public_of(id);
                if pid != NOBODY {
                    let relay = Msg::Table { id: pid, table, game, seq, blob: blob.clone() };
                    for addr in self.peers.iter().filter(|p| p.id != id).filter_map(|p| p.addr) {
                        self.sock_send(&relay, addr);
                    }
                }
                self.events.push(Event::Table { id: PlayerId::from(id), table, game, blob });
            }
            Msg::Anim { seq, cue, .. } => {
                // From a let-in guest (whatever id it claims); shown here and passed on to
                // the others by its public id.
                let Some(id) = self.sender(from) else { return };
                if !self.anims.first(PlayerId::from(id), seq) {
                    return;
                }
                let pid = self.public_of(id);
                let msg = Msg::Anim { id: pid, seq, cue: cue.clone() };
                for addr in if pid == NOBODY { Vec::new() } else { self.hearers(id) } {
                    for _ in 0..HIT_COPIES {
                        self.sock_send(&msg, addr);
                    }
                }
                self.events.push(Event::Anim { id: PlayerId::from(id), cue });
            }
            Msg::Progress { seq, what, .. } => {
                // From a known guest (whatever id it claims), never a host's kind; taken here
                // and passed on to the others by its public id.
                // One not passed on (a character's parts, its requests) is for the game's
                // gate even from a player not let in yet: it makes its character so.
                let Some(id) = self.peers.iter().find(|p| p.addr == Some(from)).map(|p| p.id) else { return };
                if what.host_only() {
                    self.wrong_way(crate::rules::progress(&what).name);
                    return;
                }
                if (what.passed_on() && !self.admitted(id)) || !self.progress.first(PlayerId::from(id), seq) {
                    return;
                }
                let pid = self.public_of(id);
                let msg = Msg::Progress { id: pid, seq, what: what.clone() };
                let to: Vec<SocketAddr> = if what.passed_on() && pid != NOBODY { self.peers.iter().filter(|p| p.id != id).filter_map(|p| p.addr).collect() } else { Vec::new() };
                for addr in to {
                    for _ in 0..HIT_COPIES {
                        self.sock_send(&msg, addr);
                    }
                }
                self.events.push(Event::Progress { id: PlayerId::from(id), what });
            }
            Msg::Rel { epoch, lane, frame } => {
                let Some(lane) = Lane::from_u8(lane) else { return };
                let Some(p) = self.peers.iter_mut().find(|p| p.addr == Some(from)) else { return };
                // A frame of an older stream.
                if epoch != p.epoch {
                    return;
                }
                p.spoken = true;
                p.talked = true;
                p.last_heard = now;
                let id = p.id;
                for item in p.rel.get_mut(lane).receive(frame) {
                    self.events.push(Event::Reliable { id, item });
                }
            }
            Msg::Inputs { first, frames } => {
                let Some(p) = self.peers.iter().find(|p| p.addr == Some(from)) else { return };
                self.events.push(Event::Inputs { id: p.id, first, frames });
            }
            Msg::Voice { seq, level, frame, .. } => {
                // From a let-in player (whatever id it claims), passed on at once by its
                // public id to those the game lists (online-server.md §26.145).
                let Some(id) = self.sender(from) else { return };
                let pid = self.public_of(id);
                let listeners = self.voice.relay.as_ref().and_then(|r| r.get(&id)).cloned();
                let Some(listeners) = listeners.filter(|_| pid != NOBODY) else {
                    self.voice.dropped += 1;
                    return;
                };
                if !self.voice_allowed(id, now) {
                    self.voice.dropped += 1;
                    return;
                }
                let to: Vec<SocketAddr> = self.peers.iter().filter(|p| p.id != id && listeners.contains(&p.id) && self.admitted(p.id) && self.meant(p.id)).filter_map(|p| p.addr).collect();
                if to.is_empty() {
                    return;
                }
                let msg = Msg::Voice { id: pid, seq, level, frame };
                for addr in to {
                    self.sock_send(&msg, addr);
                    self.voice.relayed += 1;
                }
            }
            Msg::Falls { ms, falls, .. } => {
                // A let-in player's own body (whatever id it claims), while its state says it
                // is dead or knocked down and near where it says it is: passed on at once by
                // its public id (online-server.md §26.305).
                let Some(id) = self.sender(from) else { return };
                let pid = self.public_of(id);
                let state = self.peers.iter().find(|p| p.id == id).and_then(|p| p.state).filter(|s| s.has(flag::DOWN) || s.has(flag::LYING));
                let (Some(s), [fall]) = (state, falls.as_slice()) else { return };
                let near = |at: &[f32; 3]| at.iter().zip(s.feet).all(|(a, f)| (a - f).abs() <= FALL_REACH);
                if pid == NOBODY || fall.reference != 0 || !fall.bones.iter().flatten().all(|b| near(&b.at)) || !allowed(&mut self.falls.budget, id, now, FALLS_RATE, FALLS_BURST) {
                    return;
                }
                let msg = Msg::Falls { id: pid, ms, falls };
                for addr in self.hearers(id) {
                    self.sock_send(&msg, addr);
                }
            }
            // The server's own kinds (`crate::rules`): a player's is counted, from a known
            // one (a stray packet of no player's says nothing of a client).
            Msg::Welcome { .. } | Msg::Full | Msg::Who | Msg::Npcs { .. } | Msg::Clock(_) | Msg::Lines { .. } | Msg::Presence { .. } | Msg::Wear { .. } | Msg::Names { .. } | Msg::Actors { .. } | Msg::MoveAck(_) | Msg::Restarting => {
                if self.peers.iter().any(|p| p.addr == Some(from)) {
                    self.wrong_way(msg_name(&msg));
                }
            }
        }
    }

    /// A player's message of a kind only the server sends, dropped: counted for the guard's
    /// log ([`GuardCounts::wrong_way`]).
    fn wrong_way(&mut self, kind: &'static str) {
        self.wrong_way = (self.wrong_way.0 + 1, Some(kind));
    }

    /// A guest on a new stream of the host's: what it heard from the host so far counts
    /// from the start again. The reliable stream both ways (the host's end is new too), the host's epoch,
    /// the newest rounds of actors, NPCs and lines, and the copies of hits, animations,
    /// progression and table actions taken (the copies go out at once, so none of an
    /// older stream is still on the way after the silence a Hello follows).
    ///
    /// `epoch` is the host's stream named by a Welcome or a frame: `Some(true)` when it is
    /// new here (followed from now), `Some(false)` when it is the one followed, `None` when
    /// it is one of the last few, late on the way (dropped).
    fn follow(&mut self, epoch: u16) -> Option<bool> {
        match self.host_epoch {
            Some(e) if e == epoch => return Some(false),
            Some(e) if (1..=EPOCHS_LATE).contains(&e.wrapping_sub(epoch)) => return None,
            _ => {}
        }
        // The first stream keeps what was queued before it was heard (nothing of it went
        // yet).
        if self.host_epoch.is_some() {
            self.rel = Lanes::new();
        }
        self.host_epoch = Some(epoch);
        self.restream = false;
        self.events.push(Event::RelReset { id: 0 });
        self.heard_actors = None;
        self.heard_npcs = None;
        self.heard_lines = None;
        self.heard_hits.clear();
        self.anims.heard.clear();
        self.progress.heard.clear();
        self.table_heard.clear();
        Some(true)
    }

    fn guest_handle(&mut self, msg: Msg, from: SocketAddr, now: Instant) {
        let Role::Guest { host, id, last_heard, last_hello, host_lost, asked, gone, .. } = &mut self.role else { return };
        // Before an answer, whoever answers the Hello is the host; then only it.
        let known = match host {
            Some(h) => *h == from,
            None => true,
        };
        if !known || *gone {
            return;
        }
        if host.is_none() {
            *host = Some(from);
        }
        *last_heard = now;
        // The host goes away to start again (online-server.md §26.51): lost from now, its
        // GRACE counted from this word, Hello said until it answers (`tick`); every copy
        // after the first finds it lost already.
        if matches!(msg, Msg::Restarting) {
            if !std::mem::replace(host_lost, true) {
                self.events.push(Event::HostRestarting);
            }
            return;
        }
        if std::mem::take(host_lost) {
            self.events.push(Event::HostBack);
        }
        match msg {
            Msg::Welcome { id: given, epoch } => {
                // A host names a new stream for a guest it knows by the next numbers (a Hello
                // that asked, a stream it saw stopped); a number far from the one followed is
                // one it made for a player new to it: a host started again, or one that let
                // this guest go. That is a new welcome even in the same slot (online-server.md
                // §26.50: a server started again gave the netbots their slots back, nothing
                // said "welcomed", and none logged in again).
                let anew = self.host_epoch.is_some_and(|e| !near_epoch(e, epoch));
                if *id != Some(given) || anew {
                    // First welcome, or the host restarted and gave a new id: everyone it
                    // knew is announced again by their states.
                    *id = Some(given);
                    // Its own public id comes with the names again.
                    self.me = None;
                    for p in self.peers.drain(..) {
                        self.events.push(Event::Left(p.pid));
                    }
                    self.events.push(Event::Welcomed(given));
                }
                // A Welcome names the host's stream for this guest: a new one (a Hello that
                // asked for one, a host started again, a stream the host saw stopped) is
                // followed at once, and what was heard on the old one counts from the start
                // again (queue item 201: after the owner's host game was closed and started
                // again, the guest kept its old reliable stream and its newest actor round,
                // took nothing from the new host for 33 minutes, and drew its own game's
                // NPCs). The one it follows already, or one older than it (a doubled or late
                // answer), changes nothing (online-server.md §26.50: before, every Welcome
                // started the stream again here while the host's went on, and nothing more
                // of it was taken).
                // A new stream asked and this one named again (the host heard nothing of this
                // side on it yet): followed as it is, its wait counted afresh.
                if self.follow(epoch) == Some(false) && std::mem::take(&mut self.restream) {
                    self.rel.fresh();
                }
            }
            Msg::Full => self.events.push(Event::Refused),
            Msg::Who => {
                *asked = true;
                *last_hello = None;
            }
            Msg::State { id: peer, seq, state } => {
                if Some(peer) == self.me {
                    return;
                }
                let p = match self.peers.iter().position(|p| p.pid == peer) {
                    Some(i) => &mut self.peers[i],
                    None => {
                        self.peers.push(Peer { pid: peer, ..Peer::new(0, now) });
                        self.events.push(Event::Joined { id: peer, name: String::new(), generation: 0 });
                        self.peers.last_mut().unwrap()
                    }
                };
                p.last_heard = now;
                if std::mem::take(&mut p.lost) {
                    self.events.push(Event::Back(peer));
                }
                if p.last_seq.is_some_and(|s| !fresh(seq, s)) {
                    return;
                }
                p.last_seq = Some(seq);
                self.events.push(Event::State { id: peer, state });
            }
            Msg::Look { id: peer, look } => {
                if Some(peer) == self.me {
                    return;
                }
                let p = match self.peers.iter().position(|p| p.pid == peer) {
                    Some(i) => &mut self.peers[i],
                    None => {
                        self.peers.push(Peer { pid: peer, ..Peer::new(0, now) });
                        self.events.push(Event::Joined { id: peer, name: String::new(), generation: 0 });
                        self.peers.last_mut().unwrap()
                    }
                };
                if p.take_look(look.clone()) {
                    self.events.push(Event::Look { id: peer, look });
                }
            }
            // Every copy of the host's goodbye after the first finds it gone already.
            Msg::Bye { id: 0 } if *gone => {}
            Msg::Bye { id: 0 } => {
                *gone = true;
                for p in self.peers.drain(..) {
                    self.events.push(Event::Left(p.pid));
                }
                self.events.push(Event::HostGone);
            }
            Msg::Bye { id: peer } => {
                if let Some(i) = self.peers.iter().position(|p| p.pid == peer) {
                    self.peers.remove(i);
                    self.events.push(Event::Left(peer));
                }
            }
            Msg::Npcs { seq, npcs } => {
                // A round's packets share its number; an older round is dropped.
                if self.heard_npcs.is_some_and(|l| seq != l && !fresh(seq, l)) {
                    return;
                }
                self.heard_npcs = Some(seq);
                self.events.push(Event::Npcs(npcs));
            }
            // A hit on this guest, from the host (player 0).
            Msg::Hit { id: hit_id, hit } => {
                if self.heard_hits.contains(&hit_id) {
                    return;
                }
                if self.heard_hits.len() == HITS_KEPT {
                    self.heard_hits.pop_front();
                }
                self.heard_hits.push_back(hit_id);
                self.events.push(Event::Hit { id: 0, hit });
            }
            Msg::Rel { epoch, lane, frame } => {
                let Some(lane) = Lane::from_u8(lane) else { return };
                // A frame before this guest is welcomed, or of a stream far from the one it
                // follows (a host started again whose Welcome is still on the way), waits
                // for the Welcome, its sender sends it again: so `Event::Welcomed` comes
                // before anything of the stream (online-server.md §26.52: on a link that
                // reorders, a server's plugin list came before the Welcome, the game took
                // the Welcome as a new server's and waited for a list that never came again;
                // four netbots of five never logged in).
                if id.is_none() || self.host_epoch.is_some_and(|e| !near_epoch(e, epoch)) {
                    return;
                }
                // A new stream (the host heard this guest's Hello): what was on the old
                // one is gone; a frame of one of the last few streams, late on the way, is
                // dropped. Any other number is a new stream (a host game started again
                // numbers its own, `host_handle`), so a Welcome lost on the way does not
                // leave this guest on the old one.
                if self.follow(epoch).is_none() {
                    return;
                }
                for item in self.rel.get_mut(lane).receive(frame) {
                    self.events.push(Event::Reliable { id: 0, item });
                }
            }
            Msg::Actors { seq, ms, poses } => {
                // An older round is dropped; one far behind the last is a host started
                // again (as the NPC rounds and states take it, `fresh`).
                if self.heard_actors.is_some_and(|h| !fresh(seq, h) && seq != h) {
                    return;
                }
                self.heard_actors = Some(seq);
                self.events.push(Event::Actors { ms, here_ms: self.net.millis(), poses });
            }
            Msg::Unlock { reference, terminal } => self.events.push(Event::Unlocked { id: 0, reference, terminal }),
            Msg::Clock(c) => self.events.push(Event::Clock(c)),
            Msg::Presence { list, serial, page, pages, refs } => self.events.push(Event::Presence { list, serial, page, pages, refs }),
            Msg::Wear { npcs } => self.events.push(Event::Wear(npcs)),
            Msg::Door { reference, open } => self.events.push(Event::Door { id: 0, reference, open }),
            Msg::Names { you, names } => {
                // This guest's own public id: known once its character is loaded.
                if you != 0 && self.me != Some(you) {
                    // Its own player, if it was taken for another before.
                    if let Some(i) = self.peers.iter().position(|p| p.pid == you) {
                        self.peers.remove(i);
                        self.events.push(Event::Left(you));
                    }
                    self.me = Some(you);
                }
                for (peer, name) in names {
                    if Some(peer) == self.me || name.is_empty() {
                        continue;
                    }
                    let p = match self.peers.iter().position(|p| p.pid == peer) {
                        Some(i) => &mut self.peers[i],
                        None => {
                            self.peers.push(Peer { pid: peer, ..Peer::new(0, now) });
                            self.events.push(Event::Joined { id: peer, name: String::new(), generation: 0 });
                            self.peers.last_mut().unwrap()
                        }
                    };
                    // On the host's roster: present, heard or not (module notes).
                    p.last_heard = now;
                    if p.name != name {
                        p.name = name.clone();
                        self.events.push(Event::Named { id: peer, name });
                    }
                }
            }
            Msg::Lines { seq, lines } => {
                if self.heard_lines.is_some_and(|l| !fresh(seq, l)) {
                    return;
                }
                self.heard_lines = Some(seq);
                self.events.push(Event::Lines(lines));
            }
            Msg::Table { id: peer, table, game, seq, blob } => {
                if Some(peer) == self.me || !self.table_fresh(peer, game, seq) {
                    return;
                }
                self.events.push(Event::Table { id: peer, table, game, blob });
            }
            Msg::Anim { id: player, seq, cue } => {
                if Some(player) != self.me && self.anims.first(player, seq) {
                    self.events.push(Event::Anim { id: player, cue });
                }
            }
            Msg::Voice { id: player, seq, level, frame } => {
                if Some(player) != self.me && player != NOBODY {
                    if self.voice.heard.len() >= VOICE_HELD {
                        self.voice.heard.pop_front();
                    }
                    self.voice.heard.push_back(VoiceFrame { id: player, seq, level, frame });
                }
            }
            Msg::Falls { id: player, ms, falls } => {
                if Some(player) != self.me {
                    if self.falls.heard.len() >= FALLS_HELD {
                        self.falls.heard.pop_front();
                    }
                    self.falls.heard.push_back(FallsHeard { id: player, ms, falls });
                }
            }
            Msg::Progress { id: player, seq, what } => {
                if Some(player) != self.me && (player == NOBODY || !what.host_only()) && self.progress.first(player, seq) {
                    self.events.push(Event::Progress { id: player, what });
                }
            }
            // A guest's request, for the host only.
            Msg::MoveAck(ack) => self.events.push(Event::MoveAck(ack)),
            Msg::Hello { .. } | Msg::Ping | Msg::Campfire { .. } | Msg::Inputs { .. } | Msg::Restarting => {}
        }
    }

    /// The others are told player `id` (its public id) left; one with none was named to
    /// nobody.
    fn relay_bye(&self, id: PlayerId) {
        if self.is_host() && id != NOBODY {
            for addr in self.peers.iter().filter_map(|p| p.addr) {
                self.sock_send(&Msg::Bye { id }, addr);
            }
        }
    }

    /// The id of the guest at `from`, if it is let in (module notes): what it would pass on
    /// to the others is taken only then.
    fn sender(&self, from: SocketAddr) -> Option<u8> {
        self.peers.iter().find(|p| p.addr == Some(from)).map(|p| p.id).filter(|id| self.admitted(*id))
    }

    /// Quiet peers become lost, and lost ones past [`GRACE`] are dropped.
    fn check_peers(&mut self, now: Instant) {
        let host = self.is_host();
        let mut gone = Vec::new();
        for i in 0..self.peers.len() {
            // A server's player whose body stays is dropped by its own time
            // ([`Session::set_bodies`]).
            let limit = if host { self.quiet_limit(&self.peers[i]) } else { Some(GRACE) };
            let p = &mut self.peers[i];
            let silent = now - p.last_heard;
            if limit.is_none_or(|l| silent >= l) {
                gone.push((Self::key(host, p), p.pid));
            } else if !p.lost && silent >= LOST_AFTER {
                p.lost = true;
                self.events.push(Event::Lost(Self::key(host, p)));
            }
        }
        for (key, pid) in gone {
            self.peers.retain(|p| Self::key(host, p) != key);
            self.relay_bye(pid);
            self.events.push(Event::Left(key));
        }
    }

    /// A quiet player whose body stays ([`Session::set_bodies`]) says nothing more, and the
    /// others take a player they do not hear for one out of hearing and draw it no more: its
    /// last state goes to those near it again and again ([`BODY_EVERY`]), and its look as
    /// its own game would send it, so the body stands there for them (online-server.md
    /// §26.134).
    fn show_bodies(&mut self, now: Instant) {
        if !self.is_host() || self.bodies.is_empty() {
            return;
        }
        let mut out = Vec::new();
        for p in &mut self.peers {
            let stays = p.lost && p.pid != NOBODY && self.bodies.get(&p.id).is_some_and(|(g, _)| *g == p.generation);
            if !stays || self.held.contains(&p.id) || p.shown.is_some_and(|t| now.saturating_duration_since(t) < BODY_EVERY) {
                continue;
            }
            let Some(state) = p.state else { continue };
            p.shown = Some(now);
            p.relayed = p.relayed.wrapping_add(1);
            out.push((p.id, Msg::State { id: p.pid, seq: p.relayed, state }));
            if p.look_shown.is_none_or(|t| now.saturating_duration_since(t) >= LOOK_EVERY) {
                if let Some(look) = p.look.clone() {
                    p.look_shown = Some(now);
                    out.push((p.id, Msg::Look { id: p.pid, look }));
                }
            }
        }
        for (id, msg) in out {
            for addr in self.hearers(id) {
                self.sock_send(&msg, addr);
            }
        }
    }

    /// The host's word that it starts again ([`Link::restarting`]), sent as a goodbye is.
    fn restart_notice(&self) {
        if !self.is_host() {
            return;
        }
        for i in 0..BYE_COPIES {
            if i > 0 {
                std::thread::sleep(BYE_GAP);
            }
            for addr in self.peers.iter().filter_map(|p| p.addr) {
                self.sock_send(&Msg::Restarting, addr);
            }
        }
    }

    /// Say goodbye, so the others drop this player at once rather than after [`GRACE`]:
    /// [`BYE_COPIES`] times, [`BYE_GAP`] apart, as a hit is sent more than once, so one
    /// lost packet does not leave the others waiting (queue item 90: a host that ends
    /// the lobby must reach every guest).
    fn bye(&self) {
        for i in 0..BYE_COPIES {
            if i > 0 {
                std::thread::sleep(BYE_GAP);
            }
            match &self.role {
                Role::Host => {
                    for addr in self.peers.iter().filter_map(|p| p.addr) {
                        self.sock_send(&Msg::Bye { id: 0 }, addr);
                    }
                }
                Role::Guest { host: Some(host), id: Some(_), gone: false, .. } => {
                    self.sock_send(&Msg::Bye { id: self.me.unwrap_or(0) }, *host);
                }
                Role::Guest { .. } => return,
            }
        }
    }
}

/// The host's next number for a guest's stream (never 0: a Hello's "none").
fn next_epoch(e: u16) -> u16 {
    e.wrapping_add(1).max(1)
}

/// The number a guest following stream `e` asks for a new one with: no stream it could be
/// following now, and not 0 (a game that follows none yet, [`Msg::Hello`]).
fn other_epoch(e: u16) -> u16 {
    match e.wrapping_sub(1) {
        0 => u16::MAX,
        n => n,
    }
}

/// A [`Session`] on its own thread, so the link keeps beating while the game's frame
/// stalls (a cell loading, a save). Dropping it says Bye and stops the thread.
pub struct Link {
    session: Arc<Mutex<Session>>,
    /// How long the game's calls waited for the session and the network thread held it
    /// (`NVF_NET_LOCK_STATS`, online-server.md §26.80).
    stats: Arc<LockStats>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Stop without a Bye ([`Link::abandon`]).
    quiet: bool,
}

/// The session lock's times, in nanoseconds (`NVF_NET_LOCK_STATS=1`: a line every 10 s
/// from the network thread, online-server.md §26.80).
#[derive(Default)]
struct LockStats {
    waits: AtomicU64,
    wait_ns: AtomicU64,
    wait_max_ns: AtomicU64,
    calls_ns: AtomicU64,
    ticks: AtomicU64,
    tick_ns: AtomicU64,
    tick_max_ns: AtomicU64,
    /// Waited and held by the calling line of [`Link`] (its methods are `#[track_caller]`
    /// only through `with`, so this is the method's line).
    by_line: Mutex<HashMap<u32, (u64, u64, u64)>>,
}

/// A message's kind, for the log.
fn msg_name(msg: &Msg) -> &'static str {
    match msg {
        Msg::Hello { .. } => "hello",
        Msg::Welcome { .. } => "welcome",
        Msg::Full => "full",
        Msg::Who => "who",
        Msg::State { .. } => "state",
        Msg::Ping => "ping",
        Msg::Bye { .. } => "bye",
        Msg::Restarting => "restarting",
        Msg::Names { .. } => "names",
        Msg::Look { .. } => "look",
        Msg::Npcs { .. } => "NPCs",
        Msg::Hit { .. } => "hit",
        Msg::Unlock { .. } => "unlock",
        Msg::Clock(_) => "clock",
        Msg::Lines { .. } => "lines",
        Msg::Presence { .. } => "presence",
        Msg::Wear { .. } => "NPCs' wear",
        Msg::Door { .. } => "door",
        Msg::Campfire { .. } => "campfire",
        Msg::Table { .. } => "table",
        Msg::Anim { .. } => "animation",
        Msg::Progress { .. } => "progress",
        Msg::Rel { .. } => "reliable",
        Msg::Actors { .. } => "actors",
        Msg::Inputs { .. } => "inputs",
        Msg::MoveAck(_) => "move ack",
        Msg::Voice { .. } => "voice",
        Msg::Falls { .. } => "falls",
    }
}

/// One packet of player `id`'s taken from its allowance (`rate` a second, `burst` at once);
/// false: none left, dropped.
fn allowed(budget: &mut HashMap<u8, (f32, Instant)>, id: u8, now: Instant, rate: f32, burst: f32) -> bool {
    let (left, at) = budget.entry(id).or_insert((burst, now));
    *left = (*left + now.saturating_duration_since(*at).as_secs_f32() * rate).min(burst);
    *at = now;
    if *left < 1.0 {
        return false;
    }
    *left -= 1.0;
    true
}

/// What went out by kind of message (`NVF_NET_LOCK_STATS`): packets and bytes, a reliable
/// frame by its lane.
static SENT_BY_KIND: Mutex<Option<HashMap<String, (u64, u64)>>> = Mutex::new(None);

fn count_sent(msg: &Msg, len: usize) {
    let kind = match msg {
        Msg::Rel { lane, .. } => format!("Rel/{lane}"),
        Msg::Table { game, blob, .. } => format!("Table/{}/{}", game & !TABLE_ACTION, blob.first().copied().unwrap_or(0)),
        _ => {
            let d = format!("{msg:?}");
            d.split([' ', '{', '(']).next().unwrap_or("?").to_string()
        }
    };
    let mut m = SENT_BY_KIND.lock().unwrap_or_else(|e| e.into_inner());
    let e = m.get_or_insert_with(HashMap::new).entry(kind).or_default();
    *e = (e.0 + 1, e.1 + len as u64);
}

impl LockStats {
    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("NVF_NET_LOCK_STATS").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0"))
    }

    fn line(&self, secs: f64) -> String {
        let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
        let (waits, wait, wait_max, calls) = (take(&self.waits), take(&self.wait_ns), take(&self.wait_max_ns), take(&self.calls_ns));
        let (ticks, tick, tick_max) = (take(&self.ticks), take(&self.tick_ns), take(&self.tick_max_ns));
        let ms = |ns: u64| ns as f64 / 1e6;
        let mut lines: Vec<(u32, (u64, u64, u64))> = std::mem::take(&mut *self.by_line.lock().unwrap_or_else(|e| e.into_inner())).into_iter().collect();
        lines.sort_by_key(|(_, (_, w, h))| std::cmp::Reverse(w + h));
        let top: Vec<String> = lines.iter().take(8).map(|(l, (n, w, h))| format!("line {l}: {n} calls, waited {:.1}, held {:.1}", ms(*w), ms(*h))).collect();
        let mut kinds: Vec<(String, (u64, u64))> = SENT_BY_KIND.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default().into_iter().collect();
        kinds.sort_by_key(|(_, (_, b))| std::cmp::Reverse(*b));
        let kinds: Vec<String> = kinds.iter().take(12).map(|(k, (n, b))| format!("{k} {n} pkts {:.0} KB/s", *b as f64 / 1024.0 / secs)).collect();
        format!(
            "net lock: {secs:.0} s: game calls {waits}, waited {:.1} ms (most {:.2} ms), held {:.1} ms; network ticks {ticks}, held {:.1} ms (most {:.2} ms); by line: {}\nnet sent by kind: {}",
            ms(wait),
            ms(wait_max),
            ms(calls),
            ms(tick),
            ms(tick_max),
            top.join("; "),
            kinds.join(", ")
        )
    }
}

impl Link {
    pub fn new(session: Session) -> Self {
        let session = Arc::new(Mutex::new(session));
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(LockStats::default());
        // A plain socket's packets are sent by the network thread outside the lock; a
        // noisy or simulated wire's at once, as before.
        let sock = {
            let s = session.lock().unwrap_or_else(|e| e.into_inner());
            let sock = s.net.udp_clone();
            if sock.is_some() {
                s.net.defer_sends(true);
            }
            sock
        };
        let thread = {
            let (session, stop, stats) = (session.clone(), stop.clone(), stats.clone());
            std::thread::Builder::new()
                .name("online-net".into())
                .spawn(move || {
                    let on = LockStats::on();
                    let mut told = Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        let mut out = Vec::new();
                        if let Ok(mut s) = session.lock() {
                            let at = Instant::now();
                            s.tick(at);
                            out = s.net.take_outbox();
                            if on {
                                let ns = at.elapsed().as_nanos() as u64;
                                stats.ticks.fetch_add(1, Ordering::Relaxed);
                                stats.tick_ns.fetch_add(ns, Ordering::Relaxed);
                                stats.tick_max_ns.fetch_max(ns, Ordering::Relaxed);
                            }
                        }
                        // The frame's and the tick's packets go out with the session free:
                        // a send is a system call, and 150 players make tens of thousands a
                        // second (online-server.md §26.80).
                        if let Some(sock) = sock.as_ref() {
                            for (bytes, to) in out {
                                let _ = sock.send_to(&bytes, to);
                            }
                        }
                        if on && told.elapsed() >= Duration::from_secs(10) {
                            eprintln!("{}", stats.line(told.elapsed().as_secs_f64()));
                            told = Instant::now();
                        }
                        std::thread::sleep(TICK);
                    }
                })
                .expect("spawn the online network thread")
        };
        Self { session, stats, stop, thread: Some(thread), quiet: false }
    }

    #[track_caller]
    fn with<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        if !LockStats::on() {
            let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
            return f(&mut s);
        }
        let at = Instant::now();
        let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let got = Instant::now();
        let r = f(&mut s);
        drop(s);
        let (wait, held) = ((got - at).as_nanos() as u64, got.elapsed().as_nanos() as u64);
        self.stats.waits.fetch_add(1, Ordering::Relaxed);
        self.stats.wait_ns.fetch_add(wait, Ordering::Relaxed);
        self.stats.wait_max_ns.fetch_max(wait, Ordering::Relaxed);
        self.stats.calls_ns.fetch_add(held, Ordering::Relaxed);
        let line = std::panic::Location::caller().line();
        let mut by = self.stats.by_line.lock().unwrap_or_else(|e| e.into_inner());
        let e = by.entry(line).or_default();
        *e = (e.0 + 1, e.1 + wait, e.2 + held);
        r
    }

    pub fn is_host(&self) -> bool {
        self.with(|s| s.is_host())
    }

    pub fn id(&self) -> Option<u8> {
        self.with(|s| s.id())
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.with(|s| s.local_addr())
    }

    pub fn set_state(&self, state: PlayerState) {
        self.with(|s| s.set_state(state));
    }

    pub fn set_look(&self, look: Vec<u8>) {
        self.with(|s| s.set_look(look));
    }

    pub fn set_npcs(&self, npcs: Vec<NpcState>) {
        self.with(|s| s.set_npcs(npcs));
    }

    pub fn send_hit(&self, hit: Vec<u8>) {
        self.with(|s| s.send_hit(hit));
    }

    pub fn send_hit_to(&self, id: u8, hit: Vec<u8>) {
        self.with(|s| s.send_hit_to(id, hit));
    }

    /// [`Session::me`].
    pub fn me(&self) -> Option<PlayerId> {
        self.with(|s| s.me())
    }

    /// [`Session::public_of`].
    pub fn public_of(&self, id: u8) -> PlayerId {
        self.with(|s| s.public_of(id))
    }

    pub fn set_clock(&self, clock: ClockView) {
        self.with(|s| s.set_clock(clock));
    }

    pub fn set_name(&self, name: &str) {
        self.with(|s| s.set_name(name));
    }

    /// [`Session::set_max_guests`].
    pub fn set_max_guests(&self, n: usize) {
        self.with(|s| s.set_max_guests(n));
    }

    /// [`Session::set_guard`].
    pub fn set_guard(&self, guard: crate::secure::Guard) {
        self.with(|s| s.set_guard(guard));
    }

    /// [`Session::set_per_address`].
    pub fn set_per_address(&self, n: usize) {
        self.with(|s| s.set_per_address(n));
    }

    /// [`Session::set_log_in_gate`].
    pub fn set_log_in_gate(&self, on: bool) {
        self.with(|s| s.set_log_in_gate(on));
    }

    /// [`Session::hold`].
    pub fn hold(&self, held: std::collections::HashSet<u8>) {
        self.with(|s| s.hold(held));
    }

    /// [`Session::set_server_word`].
    pub fn set_server_word(&self, word: HashMap<u8, crate::rules::ServerWord>) {
        self.with(|s| s.set_server_word(word));
    }

    /// [`Session::set_cloaked`].
    pub fn set_cloaked(&self, cloaked: std::collections::HashSet<u8>) {
        self.with(|s| s.set_cloaked(cloaked));
    }

    /// [`Session::set_bodies`].
    pub fn set_bodies(&self, bodies: HashMap<u8, (u32, Duration)>) {
        self.with(|s| s.set_bodies(bodies));
    }

    /// [`Session::admit`].
    pub fn admit(&self, id: u8) {
        self.with(|s| s.admit(id));
    }

    /// [`Session::name_guest`].
    pub fn name_guest(&self, id: u8, name: &str) {
        self.with(|s| s.name_guest(id, name));
    }

    /// [`Session::guard_counts`].
    pub fn guard_counts(&self) -> GuardCounts {
        self.with(|s| s.guard_counts())
    }

    /// [`Session::set_interest`].
    pub fn set_interest(&self, interest: HashMap<u8, Vec<u8>>) {
        self.with(|s| s.set_interest(interest));
    }

    pub fn set_lines(&self, lines: Vec<LineView>) {
        self.with(|s| s.set_lines(lines));
    }

    pub fn set_presence(&self, list: u8, refs: Vec<(u32, bool)>) {
        self.with(|s| s.set_presence(list, refs));
    }

    /// [`Session::set_wear`].
    pub fn set_wear(&self, npcs: Vec<(u32, Vec<u32>)>) {
        self.with(|s| s.set_wear(npcs));
    }

    pub fn send_door(&self, reference: u32, open: bool) {
        self.with(|s| s.send_door(reference, open));
    }

    pub fn send_unlock(&self, reference: u32, terminal: bool) {
        self.with(|s| s.send_unlock(reference, terminal));
    }

    pub fn send_campfire(&self, reference: u32) {
        self.with(|s| s.send_campfire(reference));
    }

    pub fn set_table(&self, view: Option<TableView>) {
        self.with(|s| s.set_table(view));
    }

    pub fn send_table_action(&self, table: u32, game: u8, blob: Vec<u8>) {
        self.with(|s| s.send_table_action(table, game, blob));
    }

    pub fn send_anim(&self, cue: AnimCue) {
        self.with(|s| s.send_anim(cue));
    }

    /// [`Session::send_voice`].
    pub fn send_voice(&self, level: u8, frame: &[u8]) {
        self.with(|s| s.send_voice(level, frame));
    }

    /// [`Session::set_voice`].
    pub fn set_voice(&self, relay: Option<HashMap<u8, Vec<u8>>>) {
        self.with(|s| s.set_voice(relay));
    }

    /// [`Session::take_voice`].
    pub fn take_voice(&self) -> Vec<VoiceFrame> {
        self.with(|s| s.take_voice())
    }

    /// [`Session::voice_counts`].
    pub fn voice_counts(&self) -> (u64, u64) {
        self.with(|s| s.voice_counts())
    }

    /// [`Session::send_falls`].
    pub fn send_falls(&self, to: u8, falls: &[Fall]) {
        self.with(|s| s.send_falls(to, falls));
    }

    /// [`Session::send_own_fall`].
    pub fn send_own_fall(&self, fall: Fall) {
        self.with(|s| s.send_own_fall(fall));
    }

    /// [`Session::take_falls`].
    pub fn take_falls(&self) -> Vec<FallsHeard> {
        self.with(|s| s.take_falls())
    }

    pub fn send_reliable(&self, to: Option<u8>, item: Vec<u8>) {
        self.with(|s| s.send_reliable(to, item))
    }

    /// [`Session::peer_addr`].
    pub fn peer_addr(&self, id: u8) -> Option<SocketAddr> {
        self.with(|s| s.peer_addr(id))
    }

    /// [`Session::send_inputs`].
    pub fn send_inputs(&self, first: u32, frames: &[InputFrame]) {
        self.with(|s| s.send_inputs(first, frames))
    }

    /// [`Session::send_move_ack`].
    pub fn send_move_ack(&self, to: u8, ack: MoveAck) {
        self.with(|s| s.send_move_ack(to, ack))
    }

    pub fn send_actors(&self, to: u8, poses: &[ActorPose]) {
        self.with(|s| s.send_actors(to, poses))
    }

    pub fn traffic(&self) -> Vec<Traffic> {
        self.with(|s| s.traffic())
    }

    /// [`Session::queues`], now.
    pub fn queues(&self) -> Vec<Queues> {
        self.with(|s| s.queues(Instant::now()))
    }

    /// [`Session::unanswered`], now.
    pub fn unanswered(&self) -> Option<Duration> {
        self.with(|s| s.unanswered(Instant::now()))
    }

    /// [`Session::set_limits`].
    pub fn set_limits(&self, limits: Limits) {
        self.with(|s| s.set_limits(limits))
    }

    /// [`Session::limits`].
    pub fn limits(&self) -> Limits {
        self.with(|s| s.limits())
    }

    /// [`Session::room`].
    pub fn room(&self, to: u8, lane: Lane, items: usize) -> bool {
        self.with(|s| s.room(to, lane, items))
    }

    /// [`Session::deferred_ticks`].
    pub fn deferred_ticks(&self) -> u64 {
        self.with(|s| s.deferred_ticks())
    }

    /// [`Session::kick`].
    pub fn kick(&self, id: u8) -> bool {
        self.with(|s| s.kick(id))
    }

    /// [`Session::kick_session`]: sends away only that session, never a newer player the
    /// link has already put in its slot.
    pub fn kick_session(&self, session: crate::sessions::SessionId) -> bool {
        self.with(|s| s.kick_session(session))
    }

    /// [`Session::set_sessions`].
    pub fn set_sessions(&self, sessions: HashMap<u8, (u32, PlayerId)>) {
        self.with(|s| s.set_sessions(sessions))
    }

    /// [`Session::session`].
    pub fn session(&self, id: u8) -> Option<crate::sessions::SessionId> {
        self.with(|s| s.session(id))
    }

    /// Run `f` on the link only while `session` is the player in its slot, under one
    /// lock: what it sends cannot reach a newer player the link put there meanwhile
    /// (`crate::sessions`). `None` when it is not.
    pub fn for_session<R>(&self, session: crate::sessions::SessionId, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
        self.with(|s| s.is_session(session).then(|| f(s)))
    }

    /// [`Session::send_reliable`] to `session` alone, if it is still the player in its
    /// slot. Whether it went.
    pub fn send_to(&self, session: crate::sessions::SessionId, item: Vec<u8>) -> bool {
        self.for_session(session, |s| s.send_reliable(Some(session.slot()), item)).is_some()
    }

    /// [`Session::admit`] for `session`, if it is still the player in its slot.
    pub fn admit_session(&self, session: crate::sessions::SessionId) -> bool {
        self.for_session(session, |s| s.admit(session.slot())).is_some()
    }

    pub fn send_progress(&self, what: Progress) {
        self.with(|s| s.send_progress(what));
    }

    pub fn events(&self) -> Vec<Event> {
        self.with(|s| s.take_events())
    }

    /// The host's address once one of the candidates answered (guests only).
    pub fn host_addr(&self) -> Option<SocketAddr> {
        self.with(|s| match &s.role {
            Role::Guest { host, .. } => *host,
            Role::Host => None,
        })
    }

    /// Stop without saying Bye: the game starts again (joined from the main menu) and comes
    /// back with the same token before the host even marks it lost. The host keeps its slot
    /// if this run said nothing yet, else takes the new run for a new guest (module notes).
    pub fn abandon(mut self) {
        self.quiet = true;
    }

    /// The host goes away to start again (an online server's `restart`, online-server.md
    /// §26.51): its guests are told so ([`Msg::Restarting`], [`BYE_COPIES`] times, as a
    /// goodbye), and wait for it and join it again instead of leaving. No goodbye.
    pub fn restarting(mut self) {
        self.quiet = true;
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.with(|s| {
            s.net.defer_sends(false);
            s.restart_notice()
        });
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // What the thread had not sent yet goes now, and the goodbye at once.
        self.with(|s| s.net.defer_sends(false));
        if !self.quiet {
            self.with(|s| s.bye());
        }
    }
}

/// `a` is newer than `b`, allowing for the counter wrapping.
fn newer(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) < u32::MAX / 2
}

/// A state to take after `last`: newer, or so much older that its game started again
/// (a load restarts it, and its count with it) rather than a packet late on the way.
fn fresh(seq: u32, last: u32) -> bool {
    newer(seq, last) || last.wrapping_sub(seq) > RESTARTED
}

/// A session token no other guest will have: std's per-process random hash keys, mixed
/// with the time.
pub fn new_token() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.write_u32(std::process::id());
    h.finish()
}

fn truncate(name: &str) -> String {
    let mut end = name.len().min(NAME_MAX);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}
