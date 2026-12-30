//! The game's messages over the link (`super`): what each player's game and the server
//! tell each other (states, NPCs, progress, tables, lines, the clock) and the events
//! a game takes from the link. The transport (socket, encryption, reliable stream,
//! peers) is `super`; how each goes into bytes is `super::codec`.

use super::*;

/// One physics step of a player's own movement, as its controller was asked
/// (online-server.md §18.2, a server's `--predict`): the server runs the same steps.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InputFrame {
    /// Horizontal velocity asked (x, y), units/s.
    pub velocity: [f32; 2],
    /// Vertical velocity asked while swimming, units/s.
    pub vertical: f32,
    pub jump: bool,
    /// The horizontal view direction (x, y), when known.
    pub view: Option<[f32; 2]>,
}

/// Steps in one [`Msg::Inputs`]: the newest and those before them again, so a lost
/// packet loses none (three a send at 60 steps a second and 20 sends).
pub const INPUTS_MAX: usize = 12;

/// What a link did with a lane that ran over its limit ([`Event::Overflow`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    /// The state lane was started again as a new generation: the whole state is sent
    /// afresh in place of what waited ([`Event::RelReset`] follows).
    Restarted,
    /// The player is to be sent away: the game kicks it with the reason (its character is
    /// kept), or the link does after `DOOMED_FOR`.
    Closing,
    /// The item was not sent (a guest's own lanes).
    Dropped,
}

impl Overflow {
    pub fn name(self) -> &'static str {
        match self {
            Overflow::Restarted => "state sent afresh",
            Overflow::Closing => "sent away",
            Overflow::Dropped => "dropped",
        }
    }
}

/// One lane's load now ([`Queues`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneLoad {
    pub items: usize,
    pub bytes: usize,
    /// How long the oldest item not yet acknowledged has waited, in ms.
    pub oldest_ms: u32,
}

/// One player's lanes ([`super::Session::queues`]): state, operations, bulk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queues {
    pub id: u8,
    pub lanes: [LaneLoad; 3],
    /// It is to be sent away for running over.
    pub doomed: bool,
}


/// The server's answer to a player's steps (§18.2): where its run of them put the player,
/// up to step `seq`, in `place`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveAck {
    pub seq: u32,
    /// The place the server ran the steps in (a player that has since gone through a door
    /// takes no answer from the place it left).
    pub place: Place,
    pub feet: [f32; 3],
    pub vertical_speed: f32,
    pub grounded: bool,
    pub swimming: bool,
}
/// The UDP port an online server serves on unless told another.
pub const DEFAULT_PORT: u16 = 47_960;
/// The most guests a host can take: player ids are one byte, 0 the host's
/// (online-server.md P4: the target is 150 players).
pub const MAX_GUESTS: usize = 250;
/// The guests a host takes unless told another number ([`Session::set_max_guests`]).
pub const DEFAULT_GUESTS: usize = 150;
/// Names in one [`Msg::Names`] packet (each at most [`NAME_MAX`] bytes and two more).
pub const NAMES_PAGE: usize = 24;
pub const SEND_HZ: u32 = 20;
/// A peer that sends nothing for this long is lost (shown frozen, still in its slot).
pub const LOST_AFTER: Duration = Duration::from_secs(4);
/// A lost peer that has not come back after this long is dropped, and a guest stops trying.
pub const GRACE: Duration = Duration::from_secs(120);
/// How often a guest sends Hello while it has no answer.
pub(super) const HELLO_EVERY: Duration = Duration::from_millis(500);
/// The network thread's tick.
pub(super) const TICK: Duration = Duration::from_millis(10);
pub(super) const NAME_MAX: usize = 32;
/// The most reliable packets one stream sends per network tick (10 ms): about 110 KB/s
/// while a join's snapshot goes, far less after.
pub(super) const REL_PACKETS: usize = 4;

/// Where a player is: an interior cell, or a worldspace (exterior), by FormID in the
/// game's load order. Both games must run the same load order for the IDs to agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Interior(u32),
    Exterior(u32),
}

/// Worn items sent with a state, at most.
/// The most a look takes (the game's own encoding, [`Session::set_look`]), and how often it
/// is sent again (it changes rarely; a lost one is made up for by the next).
pub const LOOK_MAX: usize = 1200;
pub const LOOK_EVERY: Duration = Duration::from_secs(2);
/// How often the host shows a quiet player's body that stays to the others
/// ([`Session::set_bodies`]): well within the two seconds after which a game takes a
/// player it does not hear for gone.
pub const BODY_EVERY: Duration = Duration::from_millis(500);
/// States this far behind the last are from a game started again (10 s of them).
pub(super) const RESTARTED: u32 = 200;
/// A reliable frame of a stream this few behind the guest's is one late on the way (each
/// Hello the host hears starts one more); any other number is a new stream [design].
pub(super) const EPOCHS_LATE: u16 = 8;
pub const MAX_WORN: usize = 10;

/// An NPC of the host's world as the host draws it (module notes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NpcState {
    /// The placed reference: the same in every game, as they run the same load order.
    pub reference: u32,
    /// Feet position, game units, Z up.
    pub feet: [f32; 3],
    /// Facing, radians (compass: 0 north, π/2 east).
    pub heading: f32,
    /// Its aim up or down while it fights, radians.
    pub pitch: f32,
    /// [`npc_flag`] bits.
    pub flags: u8,
    /// The weapon it aims (WEAP FormID), 0 for none.
    pub weapon: u32,
    /// Attacks begun (wrapping), counted as [`PlayerState::attacks`] are.
    pub attacks: u8,
    /// The furniture reference it is using or walking up to (a chair, a bed, a cross), 0
    /// for none; [`npc_flag::SEATED`] once it is on it.
    pub furniture: u32,
    /// Its base form as the host's world has it (an NPC, a creature or a leveled list of
    /// them): what a guest makes it of when the host's game created it (a dynamic
    /// reference the guest's world does not have).
    pub base: u32,
    /// The level its leveled lists are read at in the host's game, and whether every
    /// entry at or under it is eligible (`fnv_sim::zones::LevelAt`); level 0: none told.
    pub level: u16,
    pub all_levels: bool,
    /// How many times its leveled picks were rolled again (a resurrection: the seed,
    /// `fnv_sim::leveled::roll_seed`), up to 127. With [`Self::level`], so a guest draws
    /// the leveled pick the host draws.
    pub rolls: u8,
    /// Hostile to the players in the host's game: fighting one or ready to attack one
    /// (`Game::would_attack`, the host's scripts' StartCombat and faction changes
    /// included), for a guest's compass (Boulder City, laptop 2026-11-09). Sent in the
    /// top bit of [`Self::level`] (levels stay under 32768).
    pub hostile: bool,
    /// Where it is in the host's world: its interior cell, or the worldspace of the
    /// exterior it stands in (0: not told). A guest draws it only there [until protocol
    /// 129 a guest put every NPC the host drew in its own place: the NCR Embassy's MPs,
    /// drawn and killed inside on the host, hung in the air over the Strip at the
    /// interior's coordinates on a guest outside, playtest 119 item 151].
    pub space: u32,
    /// Its health in percent of its full value in the host's world ([`HEALTH_UNKNOWN`]:
    /// not told), for the bar over its head on the guests' screens (a guest's copy takes no
    /// damage of its own).
    pub health: u8,
}

impl NpcState {
    pub fn has(&self, f: u8) -> bool {
        self.flags & f != 0
    }
}

/// [`NpcState::flags`] bits.
pub mod npc_flag {
    pub const MOVING: u8 = 1;
    /// The weapon is out.
    pub const DRAWN: u8 = 2;
    pub const SNEAKING: u8 = 4;
    pub const DEAD: u8 = 8;
    /// Fighting: aiming at someone.
    pub const AIMING: u8 = 16;
    pub const SIGHTS: u8 = 32;
    /// On its furniture ([`NpcState::furniture`]), not walking up to it.
    pub const SEATED: u8 = 64;
    /// Knocked down or out and lying (`fnv_game::unconscious`): the others' copies lie
    /// until it clears, then get up (queue item 104).
    pub const KNOCKED: u8 = 128;
}

/// NPC states in one packet (46 bytes each: under 1200 bytes in all).
pub const NPCS_PER_PACKET: usize = 25;
/// How often the host sends its NPCs.
pub const NPC_HZ: u32 = 10;
/// How often the host sends the lines its NPCs are saying (and at once when they change).
pub const LINES_EVERY: Duration = Duration::from_millis(250);
/// Lines sent at most.
pub const LINES_MAX: usize = 24;
/// How often the host sends a page of its world's presence ([`Msg::Presence`]).
pub const PRESENCE_EVERY: Duration = Duration::from_millis(200);
/// References one presence page carries at most (5 bytes each: 1000 bytes).
pub const PRESENCE_PAGE: usize = 200;
/// The host's lists ([`Msg::Presence`]): each placed reference whose own enabled flag
/// differs from its plugin's ...
pub const LIST_ENABLED: u8 = 0;
/// ... and each whose open flag (a door) differs from its plugin's.
pub const LIST_OPEN: u8 = 1;
/// ... and each campfire of Burning Campfire Redone burning in the host's game, with
/// whether its silent fires still burn beside the one with the sound
/// (`fnv_game::campfire`).
pub const LIST_CAMPFIRE: u8 = 2;
/// How many lists there are.
pub const LISTS: usize = 3;
/// How often the host sends a page of what its NPCs wear ([`Msg::Wear`]).
pub const WEAR_EVERY: Duration = Duration::from_millis(250);
/// NPCs one wear page carries at most.
pub const WEAR_PAGE: usize = 32;
/// Items one NPC's entry carries at most (its worn armour and its weapon).
pub const WEAR_ITEMS: usize = 16;
/// How often the host sends its game clock.
pub const CLOCK_EVERY: Duration = Duration::from_secs(2);
/// How often the host sends every player's name ([`Msg::Names`]), and at once after a
/// guest joins.
pub const NAMES_EVERY: Duration = Duration::from_secs(2);
/// The most a hit takes (the game's own encoding, [`Session::send_hit`]).
pub const HIT_MAX: usize = 96;
/// The most one voice packet carries (an Opus frame of 20 ms; online-server.md §26.145):
/// a bigger one is not sent, and the server drops it.
pub const VOICE_MAX: usize = 400;
/// Voice packets a player may send a second, on average ([`super::Session::send_voice`]: one
/// every 20 ms is 50); the server drops those past it [design].
pub const VOICE_RATE: f32 = 60.0;
/// How many voice packets a player may send at once above [`VOICE_RATE`] [design].
pub const VOICE_BURST: f32 = 20.0;
/// Voice packets heard and not yet taken by the game, at most (the oldest go first).
pub const VOICE_HELD: usize = 512;

/// A 20 ms piece of another player's voice, as heard (online-server.md §26.145): `id` its
/// public id, `seq` its number (one a frame, wrapping), `level` how loud it is (0 to 255,
/// for its mouth), `frame` its Opus bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceFrame {
    pub id: PlayerId,
    pub seq: u16,
    pub level: u8,
    pub frame: Vec<u8>,
}

/// Falling bodies one packet carries at most ([`super::Session::send_falls`]).
pub const FALLS_MAX: usize = 32;
/// Bytes of falling bodies put in one packet (with its header under the 1200 of the
/// others); a body bigger than that goes alone.
pub const FALLS_BYTES: usize = 1120;
/// Packets of its own body a player may send a second, on average, and at once above that
/// ([`super::Session::send_own_fall`]); the server drops those past it [design].
pub const FALLS_RATE: f32 = 25.0;
pub const FALLS_BURST: f32 = 10.0;
/// How far (game units) a bone of a player's own body may be from the feet it last told: a
/// farther one is not passed on [design: a body thrown by a blast is some hundreds off].
pub const FALL_REACH: f32 = 3000.0;
/// Packets of falling bodies heard and not yet taken by the game, at most.
pub const FALLS_HELD: usize = 256;

/// Falling bodies as heard (online-server.md §26.305): the server's (`id` 0) or player
/// `id`'s own; `ms` the sender's clock.
#[derive(Clone, Debug, PartialEq)]
pub struct FallsHeard {
    pub id: PlayerId,
    pub ms: u32,
    pub falls: Vec<Fall>,
}

/// Each hit is sent this many times (the host takes it once, by its id).
pub(super) const HIT_COPIES: usize = 3;
/// A goodbye is sent this many times ([`Session::bye`]) [design: as [`HIT_COPIES`]].
pub const BYE_COPIES: usize = HIT_COPIES;
/// Between the copies of a goodbye [design: apart enough that one burst of loss does not
/// take them all, short enough that quitting does not wait].
pub(super) const BYE_GAP: Duration = Duration::from_millis(15);
/// Hit ids a host remembers per guest, to take each hit once.
pub(super) const HITS_KEPT: usize = 64;
/// The most a table's blob takes ([`Session::set_table`]): one packet, with room to spare.
pub const TABLE_MAX: usize = 1100;
/// How often a table view is sent again while it stays the same (a lost one is made up
/// for by the next; a changed one goes at once).
pub const TABLE_EVERY: Duration = Duration::from_millis(250);
/// The `game` bit of a table action ([`Session::send_table_action`]): sent
/// [`HIT_COPIES`] times, each taken once. Without it the message is a view: the newest
/// wins.
pub const TABLE_ACTION: u8 = 0x80;
/// The `game` of a view that says the player left the table.
pub const TABLE_LEFT: u8 = 0;
/// Table actions remembered per player, to take each once.
pub(super) const ACTIONS_KEPT: usize = 32;

/// [`PlayerState::flags`] bits.
pub mod flag {
    /// The weapon is out (drawn, not holstered).
    pub const DRAWN: u8 = 1;
    /// Aiming (the Block/aim button held).
    pub const AIMING: u8 = 2;
    pub const SNEAKING: u8 = 4;
    /// Off the ground (jumping, falling).
    pub const AIR: u8 = 8;
    /// Looking down the sights or a scope.
    pub const SIGHTS: u8 = 16;
    /// Dead: the world's actors leave this player alone.
    pub const DOWN: u8 = 32;
    /// The flashlight is on.
    pub const LIGHT: u8 = 64;
    /// Knocked down, the body still lies before getting up (the others' copies of it
    /// start their get-up when this clears).
    pub const LYING: u8 = 128;
}

/// [`PlayerState::attack_kind`]: what the newest attack was.
pub mod attack {
    pub const SHOT: u8 = 0;
    pub const SWING: u8 = 1;
    /// Power attacks: standing, then moving forward, back, left, right.
    pub const POWER: u8 = 2;
    pub const POWER_FORWARD: u8 = 3;
    pub const POWER_BACK: u8 = 4;
    pub const POWER_LEFT: u8 = 5;
    pub const POWER_RIGHT: u8 = 6;
}

/// One player's state, as its own game sees it.
///
/// Attacks and reloads are counters, not events: a lost packet loses nothing, the next
/// state's counter is still higher, and the other side plays one more of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerState {
    pub place: Place,
    /// Feet position, game units, Z up.
    pub feet: [f32; 3],
    /// Facing, radians (compass: 0 north, π/2 east).
    pub yaw: f32,
    /// Looking up or down, radians (negative down).
    pub pitch: f32,
    /// [`flag`] bits.
    pub flags: u8,
    /// The weapon in hand (WEAP FormID), 0 for none (fists).
    pub weapon: u32,
    /// Attacks begun so far (shots, swings), and what the newest was ([`attack`]).
    pub attacks: u16,
    pub attack_kind: u8,
    /// Reloads begun so far.
    pub reloads: u16,
    /// Worn armour and clothing (ARMO FormIDs), the first `worn_len`.
    pub worn: [u32; MAX_WORN],
    pub worn_len: u8,
    /// The Pip-Boy: 0 down, 1 the glance, 2 the full Pip-Boy (`nvf_play::pipboy::glance::Check`).
    pub pipboy: u8,
    /// The furniture reference holding the player (a chair, a couch, a bed), 0 for none:
    /// the others draw the player getting on, sitting or lying there, and getting off.
    pub furniture: u32,
    /// [`more_flag`] bits: the states [`PlayerState::flags`] has no room for.
    pub more: u8,
    /// The emote the player plays (queue item 137), for the others to draw on its puppet.
    pub emote: EmoteState,
    /// Its health in percent of its full value, for the bar over its head on the others'
    /// screens; [`HEALTH_UNKNOWN`] when its game does not say.
    pub health: u8,
    /// The mod flags of the weapon in hand (1, 2, 4 for slots 1-3; 0 for none), for the
    /// others to draw its modded model (online-server.md §26.41).
    pub weapon_mods: u8,
    /// The ammunition the weapon in hand loads (AMMO FormID), 0 for none or not known: an
    /// online server judges the player's shots by it (online-server.md §26.77).
    pub ammo: u32,
}

/// [`PlayerState::health`] not known.
pub const HEALTH_UNKNOWN: u8 = 255;

/// An emote as it goes to the others: which (`id` 0 for none, else the emote's number
/// plus one, `nvf_play::emotes`), which of its clips (`variant`), its phase ([`emote`]),
/// which of its loop's clips (`step`) and how far into the clip it is (`t`, seconds), so
/// one who joins or comes near late sees it where it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EmoteState {
    pub id: u8,
    pub variant: u8,
    pub phase: u8,
    pub step: u8,
    pub t: f32,
}

/// [`EmoteState::phase`] values.
pub mod emote {
    pub const ENTER: u8 = 0;
    pub const STAY: u8 = 1;
    pub const EXIT: u8 = 2;
    /// A one-shot emote's only clip.
    pub const ONCE: u8 = 3;
}

/// [`PlayerState::more`] bits.
pub mod more_flag {
    /// In deep water: the others draw the player swimming.
    pub const SWIMMING: u8 = 1;
    /// In combat (the battle music's test): the others cannot fast travel to this player.
    pub const COMBAT: u8 = 2;
    /// Somewhere no one may fast travel to this player: in a conversation or a scene that
    /// holds the controls, or with fast travel turned off by a script (queue item 134).
    pub const NO_TRAVEL: u8 = 4;
    /// This state is an online server's (`nvforever --server`, docs/design/online-server.md
    /// §20): no player, only the place its world was started at (its start place). The
    /// others draw nothing for it, list it on no map and are brought nowhere by it.
    pub const SERVER: u8 = 8;
    /// The server predicts its players' movement (its `--predict`, online-server.md
    /// §18.2): a player sends its steps (`Msg::Inputs`) and takes the server's answers.
    pub const PREDICT: u8 = 16;
    /// Cloaked (a Stealth Boy's field: Chameleon 1 or more): the others draw the player
    /// see-through, refracting, and show no name or bar over it. On an online server it
    /// is the server's word, from the player's stand-in (online-server.md §26.37).
    pub const CLOAKED: u8 = 32;
    /// The player's game does not move it now: a menu or a conversation stops its world, or
    /// it has given no new state for a while (a loading screen, a stall) and this one is its
    /// last again. An online server does not take such a player for one that hangs in the
    /// air (online-server.md §26.262).
    pub const STILL: u8 = 64;
}

impl PlayerState {

    /// A state with nothing in hand and nothing worn.
    pub fn at(place: Place, feet: [f32; 3], yaw: f32) -> Self {
        Self { place, feet, yaw, pitch: 0.0, flags: 0, weapon: 0, attacks: 0, attack_kind: 0, reloads: 0, worn: [0; MAX_WORN], worn_len: 0, pipboy: 0, furniture: 0, more: 0, emote: EmoteState { id: 0, variant: 0, phase: 0, step: 0, t: 0.0 }, health: HEALTH_UNKNOWN, weapon_mods: 0, ammo: 0 }
    }

    pub fn has(&self, f: u8) -> bool {
        self.flags & f != 0
    }

    pub fn worn(&self) -> &[u32] {
        &self.worn[..(self.worn_len as usize).min(MAX_WORN)]
    }
}

/// An animation a player plays for an item, for the others to show on its puppet
/// (`consume_anims.rs` in the game). `clip` and `edid` are at most [`ANIM_TEXT_MAX`]
/// bytes each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimCue {
    /// [`AnimCue::CONSUME`], [`AnimCue::INTERACT`] or [`AnimCue::CRAFT`].
    pub kind: u8,
    /// How it looks without a third-person clip (`fnv_actor::b42::Style` code).
    pub style: u8,
    /// Worn in power armour.
    pub power_armor: bool,
    /// The item (or recipe), by FormID in the load order every game runs.
    pub item: u32,
    /// Its EditorID: the folder the clips are in.
    pub edid: String,
    /// The clip the player played (its archive path).
    pub clip: String,
}

impl AnimCue {
    pub const CONSUME: u8 = 0;
    pub const INTERACT: u8 = 1;
    pub const CRAFT: u8 = 2;
    /// A clip of the game's own, played on the puppet as named (`clip`): a darts throw.
    pub const GAME: u8 = 3;
}

pub const ANIM_TEXT_MAX: usize = 160;

/// Shared progression (online progression, [`Session::send_progress`]). Each is sent
/// [`HIT_COPIES`] times and taken once.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// Kill credit for player `to` (shared-progression plan §4.2): `xp` of the kill of
    /// `target`, its `karma`, and whether `to` was the killer (kill count, challenges).
    /// Only the host's are taken.
    /// `infamy`: the guest's own seen-murder infamy by reputation (whole points).
    KillCredit { to: u8, target: u32, target_base: u32, npc: bool, xp: u32, karma: i32, killer: bool, infamy: Vec<(u32, i32)> },
    /// A guest's own hit, for its hit and damage challenges (`weapon`/`part` 0 and
    /// `u32::MAX` for none), and its damage number (online-server.md §26.70). `player`:
    /// the public id of the player it hit (an online server's hit on another player,
    /// which counts to no challenge), 0 for an NPC. Only the host's are taken.
    HitCredit { to: u8, target: u32, weapon: u32, part: u32, dealt: u32, critical: bool, crippled: bool, player: PlayerId },
    /// An online server's event reward for player `to` alone (`fnv_game::online_fns`,
    /// RewardParticipants): `xp`, `caps`, and `count` of `item` (0 for none), for `quest`.
    /// Only the host's are taken.
    OnlineReward { to: u8, quest: u32, xp: u32, caps: u32, item: u32, count: u32 },
    /// A client of an online server asks it to run a talk with `npc` for its player
    /// (`fnv_game::remote_talk`). A guest's; the host takes it.
    TalkStart { npc: u32 },
    /// The client picks entry `index` of its server conversation's list.
    TalkChoose { index: u8 },
    /// The client leaves its server conversation.
    TalkLeave,
    /// The client cuts short what the actor is saying in it: response `response` of the
    /// conversation's line number `lines`, so one that comes late cuts nothing else.
    TalkSkip { lines: u32, response: u8 },
    /// The server's view of player `to`'s conversation (`fnv_game::dialogue::
    /// Conversation` as JSON, in parts: `crate::parts`); `total` 0: it ended. Only the
    /// host's are taken.
    TalkView { to: u8, serial: u32, index: u16, total: u16, bytes: Vec<u8> },
    /// What a script the server ran for player `to` gave it or took
    /// (`fnv_game::online_fns::PlayerChange`): `xp` (before its perks), `karma`, and
    /// `count` of `item` (below 0 taken; `item` 0 for none). Only the host's are taken.
    PlayerChange { to: u8, xp: i32, karma: i32, item: u32, count: i32 },
    /// A character kept by an online server, in parts (docs/design/online-server.md §5.3,
    /// P7): part `index` of `total` of `serial`, the character's bytes compressed. From a
    /// guest (`to` 0): its character to keep. From the host: player `to`'s character
    /// kept, or `total` 0: none is kept. Only the host takes a guest's; the host passes
    /// none on.
    CharacterPart { to: u8, serial: u32, index: u16, total: u16, bytes: Vec<u8> },
    /// The server's whole copy of player `to`'s character, in parts as
    /// [`Progress::CharacterPart`]'s (docs/design/online-server.md §25, server authority:
    /// the server is the character's keeper; stage 1 sends it). Only the host's are taken.
    CharSync { to: u8, serial: u32, index: u16, total: u16, bytes: Vec<u8> },
    /// What the server holds of player `to`'s character, for some of it (stage 1): the
    /// count of each item listed as the server has it now (absolute, so one taken twice
    /// or after the player's own game moved it does no harm; at most
    /// [`CHAR_DELTA_ITEMS`]), its health and its XP as they are now when they changed.
    /// Only the host's are taken.
    CharDelta { to: u8, items: Vec<(u32, i32)>, health: Option<f32>, xp: Option<i32> },
    /// A client's own uses of its items since its last (online-server.md §25, stage 1),
    /// numbered by `serial` (counting up from 1 each run): each `(kind, form, value)`,
    /// [`intent`]'s kinds; at most [`INTENTS_MAX`]. The server checks each against the
    /// player's stand-in and takes it there.
    Intents { serial: u32, list: Vec<(u8, u32, i32)> },
    /// A client's inventory as a checksum ([`inventory_sum`]) after its intents up to
    /// `serial`: the server, which keeps the truth, answers one that parts from its own
    /// with a [`Progress::CharSync`].
    InvCheck { serial: u32, sum: u32 },
    /// A client's player gained `count` of `form` from activating `reference` (a plant's
    /// harvest, an activator's script), numbered as [`Progress::Intents`]: the server
    /// checks the reference and gives it on the stand-in, or answers with its count.
    Gain { serial: u32, reference: u32, form: u32, count: i32 },
    /// A client's player lost `amount` health to something only its own game sees (a
    /// fall, drowning, a trap, fire: [`hurt`]'s causes), online-server.md §25 stage 2:
    /// the server, which keeps the player's health, takes it off the stand-in (a loss
    /// only, within a bound).
    Hurt { cause: u8, amount: f32 },
    /// A client's level-up as its menu took it (`fnv_game::online::rules::LevelUpChoice` as
    /// JSON, at most [`LEVEL_UP_MAX`] bytes), numbered as [`Progress::Intents`] (stage 3):
    /// the server takes it by the game's rules or answers with its character.
    LevelUp { serial: u32, bytes: Vec<u8> },
    /// A client gave an attribute point (`code`, Strength to Luck) that a perk opened
    /// (Intense Training), numbered as [`Progress::Intents`].
    Special { serial: u32, code: u16 },
}

/// The longest [`Progress::LevelUp`] (bytes).
pub const LEVEL_UP_MAX: usize = 1024;

/// The causes of a [`Progress::Hurt`].
pub mod hurt {
    /// Its own world's, not told apart: a fall, drowning, a trap, fire, a hazard.
    pub const WORLD: u8 = 0;
}

/// The kinds of a [`Progress::Intents`] entry.
pub mod intent {
    /// The player used (ate, drank, injected, read) `value` of the item.
    pub const USE: u8 = 0;
    /// The player spent `value` of it otherwise: ammunition fired, a grenade or mine thrown.
    pub const SPENT: u8 = 1;
    /// The player put the item on. `value`: 0, or the unit's condition times
    /// [`super::CONDITION_SCALE`] and one, for the server to wear that unit of several
    /// (online-server.md §26.201).
    pub const EQUIP: u8 = 2;
    /// The player took the item off (`value` 0).
    pub const UNEQUIP: u8 = 3;
    /// The worn item's condition fell to `value` / [`super::CONDITION_SCALE`] (only a
    /// fall is taken).
    pub const WEAR: u8 = 4;
    /// The weapon in hand's mods (`value`: its mod flags, slot 1 = 1, 2 = 2, 3 = 4) changed:
    /// a mod put on (its item gone) or taken off (its item back) (online-server.md §26.37).
    pub const MODS: u8 = 5;
    /// `value` of the item's uses that follow (or came with) this were made from a quick
    /// slot (a hotkey or the weapon wheel), which costs Action Points on an online server
    /// (online-server.md §26.141). Takes nothing itself; the [`USE`] it goes with does.
    pub const QUICK: u8 = 6;
    /// What the [`REPAIR`] that follows is made with (online-server.md §26.199): a like
    /// item's parts (`form` the item used up, `value` its condition times
    /// [`super::CONDITION_SCALE`]).
    pub const REPAIR_PART: u8 = 7;
    /// ... a repair kit (`form` the kit, `value` 0).
    pub const REPAIR_KIT: u8 = 8;
    /// ... a vendor's work (`form` the vendor's reference, `value` 0): the caps are the
    /// server's to reckon and take.
    pub const REPAIR_VENDOR: u8 = 9;
    /// The player repaired a unit of the item (`value`: the unit's condition before,
    /// times [`super::CONDITION_SCALE`]) with what the intent before it named. The server
    /// makes the repair on the stand-in by its own rules (its character's skill, the
    /// parts or caps taken there); the player's game made its own already.
    pub const REPAIR: u8 = 10;
    /// Who gave the [`CARE`] that follows (online-server.md §26.246): `form` the doctor's
    /// reference, `value` the bits of the dialogue line (INFO) that bought it.
    pub const CARE_BY: u8 = 11;
    /// A doctor saw to the player in its own game: `form` the doctor quest and `value` its
    /// stage that did, or 0 and 0 when the line's own script did. The server gives the
    /// same care to the stand-in, once the line's caps are paid ([`SPENT`]).
    pub const CARE: u8 = 12;
}

/// A [`intent::WEAR`]'s condition as a whole number: condition 0.0..=1.0 times this.
pub const CONDITION_SCALE: f32 = 10_000.0;

/// The most entries one [`Progress::Intents`] carries (more go in the next).
pub const INTENTS_MAX: usize = 32;

/// An inventory's checksum, as client and server reckon it ([`Progress::InvCheck`]): the
/// FNV-1a hash of each item's form and count (counts above 0), in form order. The same
/// counts give the same sum, in any order.
pub fn inventory_sum(counts: impl IntoIterator<Item = (u32, i32)>) -> u32 {
    let mut all: Vec<(u32, i32)> = counts.into_iter().filter(|&(_, n)| n > 0).collect();
    all.sort_unstable();
    let mut merged: Vec<(u32, i32)> = Vec::with_capacity(all.len());
    for (f, n) in all {
        match merged.last_mut() {
            Some((g, m)) if *g == f => *m += n,
            _ => merged.push((f, n)),
        }
    }
    let mut h: u32 = 0x811C_9DC5;
    for (f, n) in merged {
        for b in f.to_le_bytes().into_iter().chain(n.to_le_bytes()) {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
    }
    h
}

/// The most item changes one [`Progress::CharDelta`] carries (more go in the next).
pub const CHAR_DELTA_ITEMS: usize = 64;

impl Progress {
    /// Only the host may send it (a guest's is dropped): its row of [`crate::rules::progress`].
    pub fn host_only(&self) -> bool {
        !crate::rules::progress(self).from.from_client()
    }

    /// The one player a host's message is for, when it is for one alone: it is sent to
    /// that player only (protocol 143; the others dropped it before). `to` is the link's
    /// address of the player (its slot), which the link sends to only while the session the
    /// game named holds it (`Session::set_sessions`); kill and hit credit too since 183
    /// (§26.57: before, every guest heard them, and a new player in the slot of one who had
    /// just left took the credit).
    pub fn for_one(&self) -> Option<u8> {
        match self {
            Progress::TalkView { to, .. }
            | Progress::CharacterPart { to, .. }
            | Progress::CharSync { to, .. }
            | Progress::CharDelta { to, .. }
            | Progress::PlayerChange { to, .. }
            | Progress::OnlineReward { to, .. }
            | Progress::KillCredit { to, .. }
            | Progress::HitCredit { to, .. } => Some(*to),
            _ => None,
        }
    }

    /// Whether the host passes a guest's on to the other guests: its row of
    /// [`crate::rules::progress`] (none is today: an online server's requests and
    /// characters are the server's alone).
    pub fn passed_on(&self) -> bool {
        crate::rules::progress(self).relay == crate::rules::Relay::Others
    }
}

/// What a player's table shows now ([`Session::set_table`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableView {
    pub table: u32,
    /// The game (the game side's numbering; never [`TABLE_LEFT`] or with [`TABLE_ACTION`]).
    pub game: u8,
    pub blob: Vec<u8>,
}

/// The host's game clock, as its time globals hold it (GameYear, GameMonth, GameDay,
/// GameHour, GameDaysPassed): the guests set theirs to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClockView {
    pub year: f32,
    pub month: f32,
    pub day: f32,
    pub hour: f32,
    pub days_passed: f32,
    /// The host's TimeScale global (game seconds a real second); 0 from a host older
    /// than protocol 147. An online server's clients take it (online-server.md §11).
    pub scale: f32,
}

/// A line one of the host's NPCs is saying, as the host's game has it (`fnv_game`'s
/// `Speech`): the guests say it too. References are the load order's, which every game
/// runs; the host's player is [`LineView::HOST`], a guest's actor in the host's world is
/// [`LineView::guest`] of its id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineView {
    pub speaker: u32,
    /// The listener, 0 for none.
    pub target: u32,
    pub topic: u32,
    pub info: u32,
    /// Seconds (game time) left until it ends, as the host sent it.
    pub remaining: f32,
    /// [`LineView::SAY_TO`] and the others.
    pub flags: u8,
    /// A line of a conversation between two actors: its number in it, 0 for none.
    pub conversation: u16,
}

impl LineView {
    pub const SAY_TO: u8 = 1;
    pub const GREETING: u8 = 2;
    pub const HELLO: u8 = 4;
    pub const FORCE_SUBTITLES: u8 = 8;
    pub const TWO_D: u8 = 16;
    /// The host's player as a speaker or listener.
    pub const HOST: u32 = 0xFE00_C000;

    /// Player `id` as a speaker or listener (the host is id 0: [`LineView::HOST`]).
    pub fn guest(id: u8) -> u32 {
        Self::HOST + id as u32
    }

    pub fn has(&self, f: u8) -> bool {
        self.flags & f != 0
    }
}

/// A player as the other players know it: its character's public id (the database's,
/// `nvf_store::CharacterRow::id`, online-server.md §26.57), the same over reconnects and
/// server restarts and never another character's; never [`NOBODY`]. The link's slot is
/// the host's address of a player only: on the host the events name the sender by its slot
/// ([`Event`]), on a guest by its public id.
pub type PlayerId = u32;

/// No player: what the server's own messages carry (its state, which holds only its flags
/// and start place; its progress; the names list's line of its own) and a player's public
/// id until its character is loaded. The server has no player (online-server.md §20; once
/// the host's player of the peer model, removed in §26.60); a character's id is never 0
/// (nvf-store numbers them from 1).
pub const NOBODY: PlayerId = 0;

/// What the link heard. A player's events name it by [`PlayerId`] where one player is told
/// of another: on a guest its public id, on the host its slot (as a `PlayerId`; the host's
/// game turns it into its session at once, nvforever `online::server::sessions`). The ones
/// only ever from the host (0) or about a guest's own link name its slot.
///
/// What [`Link::events`] reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A guest's movement steps (the host's, §18.2).
    Inputs { id: u8, first: u32, frames: Vec<InputFrame> },
    /// The host's answer to this guest's steps (a guest's, §18.2).
    MoveAck(MoveAck),
    /// This guest was let in as peer `id` (guests only; again after the host restarted).
    Welcomed(u8),
    /// The host had no free slot (guests only).
    Refused,
    /// A peer joined (`name` is empty when only its state has been seen). On the host,
    /// `generation` numbers this player among every one the link has taken (a player in a
    /// slot another had is another generation; one back from a dropout keeps its own,
    /// `crate::sessions::SessionId`); 0 on a guest.
    Joined { id: PlayerId, name: String, generation: u32 },
    State { id: PlayerId, state: PlayerState },
    /// A peer went quiet; it keeps its slot for [`GRACE`].
    Lost(PlayerId),
    /// A lost peer is back.
    Back(PlayerId),
    /// A peer left, or was lost for longer than [`GRACE`].
    Left(PlayerId),
    /// The host went quiet (guests only); trying to reconnect.
    HostLost,
    /// The host answered again (guests only).
    HostBack,
    /// The host left, or did not answer for [`GRACE`] (guests only).
    HostGone,
    /// The host said it starts again (guests only): lost as [`Event::HostLost`], waited for
    /// up to [`GRACE`] and joined again ([`Event::HostBack`], [`Event::Welcomed`]).
    HostRestarting,
    /// The link with the host is encrypted: its long-lived key (guests only), to pin.
    HostKey { addr: SocketAddr, key: Vec<u8> },
    /// The host at `addr` answered with another key than the one pinned: nothing of it is
    /// taken (guests only).
    HostKeyChanged { addr: SocketAddr, pinned: Vec<u8>, heard: Vec<u8> },
    /// A peer's look, when first heard or changed.
    Look { id: PlayerId, look: Vec<u8> },
    /// A player's name, when first heard or changed (guests only; [`Msg::Names`]).
    Named { id: PlayerId, name: String },
    /// Some of the host's NPCs, as it draws them (guests only).
    Npcs(Vec<NpcState>),
    /// Guest `id` hit an NPC (host only; each hit once).
    Hit { id: u8, hit: Vec<u8> },
    /// Player `id` unlocked a door, container or terminal (`terminal`). It may come more
    /// than once.
    Unlocked { id: u8, reference: u32, terminal: bool },
    /// The host's game clock, each time it comes (guests only).
    Clock(ClockView),
    /// The lines the host's NPCs are saying now, each time they come (guests only).
    Lines(Vec<LineView>),
    /// A page of one of the host's lists, each time it comes (guests only;
    /// [`Msg::Presence`]).
    Presence { list: u8, serial: u32, page: u16, pages: u16, refs: Vec<(u32, bool)> },
    /// What some of the host's NPCs wear and hold ([`Msg::Wear`]).
    Wear(Vec<(u32, Vec<u32>)>),
    /// Player `id` (0: the host's world) opened (`open`) or closed a door. It may come
    /// more than once.
    Door { id: u8, reference: u32, open: bool },
    /// Guest `id` lit campfire `reference` (host only). It may come more than once.
    Campfire { id: u8, reference: u32 },
    /// Player `id` at a table: a view (newest only; `game` [`TABLE_LEFT`]: it left), or
    /// an action (`game` with [`TABLE_ACTION`], each once).
    Table { id: PlayerId, table: u32, game: u8, blob: Vec<u8> },
    /// Player `id` plays an animation for an item (each once).
    Anim { id: PlayerId, cue: AnimCue },
    /// Shared progression from player `id` (each once; [`Progress::host_only`] ones only
    /// from the host).
    Progress { id: PlayerId, what: Progress },
    /// An item of the reliable stream from player `id` (the host: 0), once and in order.
    Reliable { id: u8, item: Vec<u8> },
    /// The reliable stream with player `id` started again (a guest's Hello on the host;
    /// a new stream from the host on a guest, id 0): what was sent on it before may be
    /// lost, so the layer above sends its whole state again.
    RelReset { id: u8 },
    /// The reliable stream with player `id` (a guest's: 0, the host) was seen stopped: items
    /// waited [`crate::rel::STALL`] for an acknowledgement while the other side was heard
    /// (online-server.md §26.50). The host starts a new one ([`Event::RelReset`] follows);
    /// a guest asks for one with its next Hello.
    Stalled { id: u8 },
    /// A lane to player `id` (a guest: its own to the host, id 0) ran over its limit
    /// with `items` and `bytes` waiting; what the link did ([`Overflow`], online-server.md
    /// §26.52).
    Overflow { id: u8, lane: crate::rel::Lane, items: usize, bytes: usize, action: Overflow },
    /// A lane to player `id` is past three quarters of its limit (told once until it is
    /// under half again).
    QueueHigh { id: u8, lane: crate::rel::Lane, items: usize, bytes: usize },
    /// Some of the host's moving actors (guests only), with the host's clock when they
    /// went (milliseconds) and this game's when they came.
    Actors { ms: u32, here_ms: u32, poses: Vec<ActorPose> },
}

impl Event {
    /// The player whose event this is on the host (its slot): one it sent, or its joining,
    /// dropout, return and leaving; `None` for what only a guest hears from the host.
    pub fn sender(&self) -> Option<u8> {
        match self {
            Event::Joined { id, .. } | Event::Lost(id) | Event::Back(id) | Event::Left(id) => u8::try_from(*id).ok(),
            Event::RelReset { id } | Event::Stalled { id } | Event::Overflow { id, .. } | Event::QueueHigh { id, .. } => Some(*id),
            Event::State { id, .. } | Event::Named { id, .. } | Event::Look { id, .. } | Event::Table { id, .. } | Event::Anim { id, .. } | Event::Progress { id, .. } => u8::try_from(*id).ok(),
            Event::Inputs { id, .. } | Event::Reliable { id, .. } | Event::Hit { id, .. } | Event::Unlocked { id, .. } | Event::Door { id, .. } | Event::Campfire { id, .. } => Some(*id),
            Event::Welcomed(_)
            | Event::Refused
            | Event::HostLost
            | Event::HostBack
            | Event::HostGone
            | Event::HostRestarting
            | Event::HostKey { .. }
            | Event::HostKeyChanged { .. }
            | Event::Npcs(_)
            | Event::Clock(_)
            | Event::Lines(_)
            | Event::Presence { .. }
            | Event::Wear(_)
            | Event::Actors { .. }
            | Event::MoveAck(_) => None,
        }
    }
}
