//! What the server and the scripts trade: the read-only view of the world the scripts read
//! ([`View`]), the events they hear ([`Event`]), the hooks that ask them for one value
//! ([`Hook`]), the actions they ask the server to make ([`Action`]), and the quest rules and
//! windows they describe ([`QuestRule`], [`Window`]). No game types: forms are Editor IDs or
//! numbers, players are sessions (the server's `SessionId` as a number) and characters.

use std::collections::BTreeMap;

/// A player as the scripts see it this frame (the server fills it; nothing a script does
/// changes it before the next frame).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerView {
    /// The session's number (`nvf_net::sessions::SessionId` as the server numbers it): a
    /// handle names its player by it, so a new player in the same slot is never the old one.
    pub session: u64,
    /// The slot (the player's number in the server's commands).
    pub slot: u8,
    /// The character's id (`CharacterId` as text) and the name shown.
    pub character: String,
    pub name: String,
    /// The account logged in to.
    pub account: String,
    pub admin: bool,
    /// Its character is loaded and it plays (`player_ready` was heard).
    pub ready: bool,
    pub level: u32,
    pub xp: f64,
    pub health: f32,
    pub health_max: f32,
    pub dead: bool,
    /// Where it stands: its place's Editor ID (an interior cell, or the worldspace outside)
    /// and name, the cell's id, and its feet.
    pub cell: String,
    pub cell_name: String,
    pub cell_id: u32,
    pub interior: bool,
    pub pos: [f32; 3],
    /// The space its feet are measured in: the worldspace's id outside, the cell's inside.
    pub space: u32,
    /// That space's Editor ID: what a spot's `cell` names it by.
    pub place: String,
    /// Its skills and attributes by name in lower case (`p:av`), while it talks with an
    /// actor; else empty.
    pub values: BTreeMap<String, f32>,
    /// What it carries: Editor ID (or the form id as hex when it has none) and count.
    pub items: Vec<(String, i32)>,
    /// Its party's number (0: in none), whether it leads it, and the sessions of the
    /// party's members (itself among them).
    pub party: u32,
    pub party_leader: bool,
    pub party_members: Vec<u64>,
    /// The players' faction it is of, by name (empty: of none).
    pub faction: String,
}

/// The world as the scripts read it this frame ([`crate::Host::set_view`]).
/// One of the server's events as a script sees it (online-server.md §26.133).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventView {
    pub name: String,
    pub open: bool,
    /// `never`, `running`, `passed` or `finished`.
    pub status: &'static str,
    /// How many times it has run to its end.
    pub count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct View {
    /// The players logged in, by slot.
    pub players: Vec<PlayerView>,
    /// The server's events (events.toml).
    pub events: Vec<EventView>,
    /// The game's clock: hour (0 to 24) and days passed.
    pub game_hour: f32,
    pub game_days: f64,
    /// The server's most players.
    pub max_players: usize,
    /// The spawns the packages tagged (`nvf.world.spawn`'s tag; [`crate::Host::spawns`]):
    /// by package and tag, how many of them live.
    pub tagged: BTreeMap<(String, String), u32>,
    /// The placed references the packages watch (`nvf.world.where`, `p:distance`;
    /// [`crate::Host::watched`]), by the name asked in lower case: `None` for a name that is
    /// no placed reference. A name not in it has not been looked up yet.
    pub refs: BTreeMap<String, Option<RefView>>,
    /// The straight way between two watched references (`nvf.world.way`), by both names in
    /// lower case: game units, `None` when no way leads there.
    pub ways: BTreeMap<(String, String), Option<f32>>,
}

/// A placed reference as a script sees it ([`View::refs`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefView {
    /// Its name shown (its base's).
    pub name: String,
    /// Where it stands now, as [`PlayerView`] says a player's place.
    pub cell: String,
    pub cell_name: String,
    pub interior: bool,
    pub space: u32,
    pub pos: [f32; 3],
    /// It is in the world: enabled, not taken away, and not dead.
    pub there: bool,
}

impl View {
    pub fn player(&self, session: u64) -> Option<&PlayerView> {
        self.players.iter().find(|p| p.session == session)
    }
}

/// Who an event is about: a player's session, with its names as they were when the event
/// was made (a player that left is still named).
#[derive(Clone, Debug, PartialEq)]
pub struct Who {
    pub session: u64,
    pub character: String,
    pub name: String,
}

/// Something that happened on the server, for the scripts that listen for it (`nvf.on`).
/// The names are the event names scripts use ([`Event::name`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The server's world is up (once a run), it ends (`restart`: it starts again).
    ServerStart,
    ServerStop { restart: bool },
    /// A player logged in; its character is loaded and it plays; it left (or was sent away).
    PlayerJoin { who: Who },
    PlayerReady { who: Who },
    PlayerLeave { who: Who, why: String },
    /// A chat line passed on (after `chat_filter`): channel "all" or "near".
    Chat { who: Who, channel: String, text: String },
    /// A command a script made (`nvf.command`), from a player's chat or the console
    /// (`who` none). `package`: the package that made it.
    Command { who: Option<Who>, package: String, name: String, args: Vec<String>, line: String },
    /// An NPC or a creature died: who killed it (a player, if one did), what it was.
    Kill { killer: Option<Who>, victim: Victim },
    /// A player died; a player is back.
    Death { who: Who, killer: Option<String> },
    Respawn { who: Who },
    /// A player came into a cell (from another; "" at its first).
    CellEnter { who: Who, cell: String, from: String },
    /// A player's level went up; it earned XP.
    LevelUp { who: Who, level: u32 },
    Xp { who: Who, amount: f64 },
    /// An operation on a player's items was made: its kind (drop, pickup, barter, ...)
    /// and its lines (Editor ID, count: below 0 out of the player).
    ItemOp { who: Who, kind: String, lines: Vec<(String, i64)> },
    /// A server event (events.toml) opened or shut.
    EventOpen { name: String },
    EventClose { name: String },
    /// The world's respawn brought a reference back (its Editor ID or id as hex).
    ObjectRespawn { reference: String },
    /// A quest of a rule (`nvf.quests.rule`) started for a player, or was refused it.
    QuestStart { who: Option<Who>, quest: String },
    QuestRefused { who: Option<Who>, quest: String, why: String },
    /// A player pressed a button of a script's window (`p:window`), or closed it
    /// (`button` "" ). `package` owns the window.
    Ui { who: Who, package: String, window: String, button: String, selected: Option<u32>, input: Option<String> },
    /// A player came into a party (`party`: its number); it left one (or the party ended).
    PartyJoin { who: Who, party: u32 },
    PartyLeave { who: Who, party: u32 },
    /// The server made (or refused) an action a script asked for ([`Action`]).
    ActionDone { package: String, id: u64, ok: bool, why: String },
    /// A player used a terminal the package named (`nvf.world.terminal`), within reach:
    /// the reference as the script named it.
    Activate { who: Who, package: String, reference: String },
    /// A kept timer of `package` came due (`p:timer`, `nvf.timer`): its player (none: the
    /// server's own), its name and its data (JSON, `null` for none).
    Timer { package: String, who: Option<Who>, name: String, data: String },
    /// A player chose a topic some package hears (`nvf.dialogue.on`): the topic's Editor ID
    /// and the actor spoken with.
    Dialogue { who: Who, topic: String, speaker: Victim },
}

/// What died in a [`Event::Kill`].
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Victim {
    /// Its reference's and its base's ids, the base's Editor ID and the name shown.
    pub reference: u32,
    pub base: u32,
    pub edid: String,
    pub name: String,
}

impl Event {
    /// The name scripts listen by (`nvf.on(name, fn)`).
    pub fn name(&self) -> &'static str {
        match self {
            Event::ServerStart => "server_start",
            Event::ServerStop { restart: false } => "server_stop",
            Event::ServerStop { restart: true } => "server_restart",
            Event::PlayerJoin { .. } => "player_join",
            Event::PlayerReady { .. } => "player_ready",
            Event::PlayerLeave { .. } => "player_leave",
            Event::Chat { .. } => "chat",
            Event::Command { .. } => "command",
            Event::Kill { .. } => "kill",
            Event::Death { .. } => "death",
            Event::Respawn { .. } => "respawn",
            Event::CellEnter { .. } => "cell_enter",
            Event::LevelUp { .. } => "level_up",
            Event::Xp { .. } => "xp",
            Event::ItemOp { .. } => "item_op",
            Event::EventOpen { .. } => "event_open",
            Event::EventClose { .. } => "event_close",
            Event::ObjectRespawn { .. } => "object_respawn",
            Event::QuestStart { .. } => "quest_start",
            Event::QuestRefused { .. } => "quest_refused",
            Event::PartyJoin { .. } => "party_join",
            Event::PartyLeave { .. } => "party_leave",
            Event::Ui { .. } => "ui",
            Event::ActionDone { .. } => "action_done",
            Event::Activate { .. } => "activate",
            Event::Timer { .. } => "timer",
            Event::Dialogue { .. } => "dialogue",
        }
    }

    /// The one package an event is for, when it is not for every listener.
    pub fn package(&self) -> Option<&str> {
        match self {
            Event::Command { package, .. } | Event::Ui { package, .. } | Event::ActionDone { package, .. } | Event::Activate { package, .. } | Event::Timer { package, .. } => Some(package),
            _ => None,
        }
    }
}

/// The names `nvf.on` takes (an unknown one is an error at its call, so a typo shows at
/// load).
pub const EVENTS: &[&str] = &[
    "load", "unload", "server_start", "server_stop", "server_restart", "player_join", "player_ready", "player_leave", "chat", "kill", "death", "respawn", "cell_enter", "level_up", "xp", "item_op", "event_open", "event_close", "object_respawn", "quest_start", "quest_refused", "party_join", "party_leave", "action_done", "activate", "timer",
];

/// A question the server asks the scripts in the middle of its own work, for one value
/// ([`crate::Host::hook`]). Every package that hooks it is asked in turn, each given the
/// value the one before gave; one that fails or runs over [`crate::Limits::hook`] is passed
/// over (the value stays as it was).
#[derive(Clone, Debug, PartialEq)]
pub enum Hook {
    /// A player's chat line: `Text(Some)` to pass on (changed or not), `Text(None)` to drop.
    ChatFilter { who: Who, channel: String, text: String },
    /// A log-in: `Allow(Err(why))` to refuse it.
    CanLogin { account: String, address: String },
    /// May `attacker` hurt `victim` (players)?
    CanDamage { attacker: Who, victim: Who },
    /// The damage one player does another: the number.
    Damage { attacker: Who, victim: Who, amount: f64 },
    /// XP a player earns (`why`: "kill", "quest", "reward"): the number.
    XpReward { who: Who, amount: f64, why: String },
    /// A player's prices at a merchant (its reference as hex), asked when the barter
    /// opens: `price` is what one unit of an item's value costs the player (`buying`) or
    /// fetches (selling); the number. Selling never pays more than buying costs.
    BarterPrice { who: Who, merchant: String, price: f64, buying: bool },
    /// May a player take `item` out of `container` (a reference's Editor ID or hex id)?
    CanTake { who: Who, container: String, item: String },
}

impl Hook {
    pub fn name(&self) -> &'static str {
        match self {
            Hook::ChatFilter { .. } => "chat_filter",
            Hook::CanLogin { .. } => "can_login",
            Hook::CanDamage { .. } => "can_damage",
            Hook::Damage { .. } => "damage",
            Hook::XpReward { .. } => "xp_reward",
            Hook::BarterPrice { .. } => "barter_price",
            Hook::CanTake { .. } => "can_take",
        }
    }
}

/// The hooks' names (`nvf.hook`).
pub const HOOKS: &[&str] = &["chat_filter", "can_login", "can_damage", "damage", "xp_reward", "barter_price", "can_take"];

/// A hook's answer ([`crate::Host::hook`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// `chat_filter`: the line to pass on, or none to drop it.
    Text(Option<String>),
    /// `can_login`, `can_damage`, `can_take`: allowed, or why not.
    Allow(Result<(), String>),
    /// `damage`, `xp_reward`, `barter_price`: the number.
    Number(f64),
}

/// Where a teleport goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Beside a reference (its Editor ID or hex id: a marker, a door, an NPC).
    Reference(String),
    /// Beside another player.
    Player(u64),
    /// A place of a cell (its Editor ID): feet and heading (degrees), for a spot no
    /// reference marks. `lean`: a thing's own turn about the world's x and y, as a
    /// reference has it; only a spawn goes by it.
    Spot { cell: String, pos: [f32; 3], yaw: f32, lean: [f32; 2] },
}

/// What a spawned actor is like (`nvf.world.manner`): all of it is set, what is `None` as
/// its record has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manner {
    pub level: Option<u16>,
    /// Its full health, whatever the server's `npc-health` is.
    pub health: Option<f32>,
    /// Nobody gets what it has: not from its body, its pockets or its hand.
    pub keeps: bool,
    /// The spots it goes between, one after another and round again, `wait` seconds at
    /// each; none: it stays where it was put.
    pub route: Vec<Target>,
    pub wait: f32,
}

/// Where a player comes back after a death while a script's rule holds it
/// ([`Action::RespawnRule`]): one of `at` in turn, `wait` seconds after it died; `keep`:
/// what it carried stays with it (no body is left).
#[derive(Clone, Debug, PartialEq)]
pub struct RespawnRule {
    pub at: Vec<Target>,
    pub wait: f32,
    pub keep: bool,
}

/// What a script asks the server to do ([`crate::Host::take_actions`]); the server makes it
/// the way a player's or the operator's own would be made (operations, sessions, the
/// chat), and answers with [`crate::Host::done`] (the script hears `action_done`).
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Words in one player's chat (from "Server"), on its screen (a notice).
    Tell { session: u64, text: String },
    Notify { session: u64, text: String },
    /// A chat line every player reads, from `from`; a notice on every screen.
    Broadcast { from: String, text: String },
    NotifyAll { text: String },
    /// End a player's session.
    Kick { session: u64, why: String },
    /// Items into or out of a player's inventory, as one operation (its kind
    /// `script:<package>`, kept in the database). `why`: the journal's detail.
    Give { session: u64, item: String, count: i32, why: String },
    Take { session: u64, item: String, count: i32, why: String },
    /// A player's game puts an item on (a weapon, armour) once it holds it.
    Equip { session: u64, item: String },
    /// Move a player.
    Teleport { session: u64, to: Target },
    /// The player's next deaths go by this rule (`None`: the server's own again).
    RespawnRule { session: u64, rule: Option<RespawnRule> },
    /// Health back (`None`: all of it); the player dies; an actor value set.
    Heal { session: u64, amount: Option<f32> },
    Kill { session: u64 },
    SetAv { session: u64, av: String, value: f32 },
    /// A form placed beside a player or a reference, or at a spot. With a `tag` the server tells the
    /// host which references it made ([`crate::Host::spawned`]), so the package can count
    /// those alive and take them away.
    Spawn { form: String, count: u32, at: Target, tag: Option<String> },
    /// Every reference spawned under the package's `tag` goes from the world, alive or dead.
    Despawn { tag: String },
    /// What every actor spawned under the package's `tag` is like from now on.
    Manner { tag: String, manner: Manner },
    /// The containers spawned under the package's `tag` are filled by the loot file's `preset`
    /// from now on: again `minutes` of real time after something was taken out (0: never),
    /// and now when `fresh`.
    Stock { tag: String, preset: String, minutes: u32, fresh: bool },
    /// Everything of a cell (its Editor ID) with a respawn clock running is back as
    /// authored now: emptied containers, taken items, the dead placed there.
    ResetCell { cell: String },
    /// Every placed container whose Editor ID begins with `containers` is emptied and given
    /// a roll of the loot file's `preset` now. With `cell` (a cell's or a worldspace's Editor
    /// ID) those in it alone, and an empty `containers` is every one there.
    Fill { containers: String, preset: String, cell: Option<String> },
    /// XP and caps for a player, as an event's reward is given (the `xp_reward` hook asked).
    Reward { session: u64, xp: u32, caps: u32 },
    /// One rank more of a perk, on the player's character.
    Perk { session: u64, perk: String },
    /// A reference locked (at `level`, 0 to 100) or unlocked.
    Lock { reference: String, level: u32 },
    Unlock { reference: String },
    /// A reference brought back as authored now (the world's respawn).
    Respawn { reference: String },
    /// A server event opened or shut.
    EventOpen { name: String },
    EventClose { name: String },
    /// A console line on the server's game (`on`: with that player as `player`).
    Run { line: String, on: Option<u64> },
    /// A quest started, a stage set, a player made a participant (`fnv_game::online_fns`).
    QuestStart { quest: String },
    QuestStage { quest: String, stage: u32 },
    QuestParticipant { quest: String, session: u64 },
    /// A script's window on a player's screen, or shut.
    Window { session: u64, window: Window },
    CloseWindow { session: u64, id: String },
    /// The player's quests for its Pip-Boy's list, the whole of them (`p:journal`, §26.218).
    Journal { session: u64, quests: Vec<JournalQuest> },
    /// Words to the admins on the server (their chat) and the console.
    AdminNotice { text: String },
}

impl Action {
    /// The permission a package needs to ask for it ([`PERMISSIONS`]); none for those every
    /// package may ask.
    pub fn permission(&self) -> Option<&'static str> {
        Some(match self {
            Action::Tell { .. } | Action::Notify { .. } | Action::Window { .. } | Action::CloseWindow { .. } | Action::Journal { .. } | Action::AdminNotice { .. } => return None,
            Action::Broadcast { .. } | Action::NotifyAll { .. } => "chat",
            Action::Kick { .. } | Action::Teleport { .. } | Action::RespawnRule { .. } | Action::Heal { .. } | Action::Kill { .. } | Action::SetAv { .. } | Action::Perk { .. } => "players.write",
            Action::Give { .. } | Action::Take { .. } | Action::Equip { .. } | Action::Reward { .. } => "items",
            Action::Spawn { .. } | Action::Despawn { .. } | Action::Manner { .. } | Action::Stock { .. } | Action::ResetCell { .. } | Action::Fill { .. } | Action::Lock { .. } | Action::Unlock { .. } | Action::Respawn { .. } | Action::EventOpen { .. } | Action::EventClose { .. } => "world.write",
            Action::Run { .. } => "world.console",
            Action::QuestStart { .. } | Action::QuestStage { .. } | Action::QuestParticipant { .. } => "quests",
        })
    }
}

/// The permissions a package's `package.toml` may give it.
pub const PERMISSIONS: &[&str] = &["chat", "players.write", "items", "world.write", "world.console", "quests", "hooks"];

/// A rule the server holds a quest to (`nvf.quests.rule`): the quest by Editor ID, checked
/// when a player would start it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct QuestRule {
    pub quest: String,
    /// Seconds (real time) before the same player (`per_player`) or anyone may start it
    /// again.
    pub cooldown: Option<f64>,
    pub per_player: bool,
    /// The fewest players on the server for it to start.
    pub min_players: u32,
    /// The notice a refused player reads ("{time}" is the time left).
    pub message: Option<String>,
    /// The package that made it.
    pub package: String,
}

/// A window a script shows a player (`p:window{...}`): the client draws it with its own
/// widgets; a button pressed comes back as a `ui` event. No code runs on the client.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Window {
    /// The script's own name for it (one window of a name at a time on a screen).
    pub id: String,
    pub title: String,
    pub text: String,
    /// Lines to choose one of (the chosen one's number comes back, from 1).
    pub list: Vec<String>,
    /// The buttons: id, label.
    pub buttons: Vec<(String, String)>,
    /// A text box (its hint), when the window asks for words.
    pub input: Option<String>,
}

/// A quest as the player's Pip-Boy lists it ([`Action::Journal`]).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JournalQuest {
    /// The script's own name for it.
    pub id: String,
    pub name: String,
    pub text: String,
    /// `running`, `completed` or `failed`.
    pub state: JournalState,
    /// Its objectives: the words, done or not.
    pub objectives: Vec<(String, bool)>,
    /// The places of those still to do (an objective's `at`).
    pub marks: Vec<JournalAt>,
}

/// Where an objective of a [`JournalQuest`] is.
#[derive(Clone, Debug, PartialEq)]
pub enum JournalAt {
    Place(Target),
    /// The NPC of this Editor ID, where the plugins put it.
    Npc(String),
    /// A spawn of the package's (its reference), and where it stands otherwise.
    Spawned(u32, Target),
}

/// Where a [`JournalQuest`] stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum JournalState {
    #[default]
    Running,
    Completed,
    Failed,
}

/// A package's state for `lua list` and the status line.
#[derive(Clone, Debug, PartialEq)]
pub struct PackageStatus {
    pub name: String,
    pub on: bool,
    /// Why it is off (an error at load, cut too often).
    pub off: Option<String>,
    /// Milliseconds spent in the last second, and in all.
    pub ms_last: f64,
    pub ms_total: f64,
    pub calls: u64,
    pub errors: u64,
    pub cuts: u64,
    pub memory_kb: usize,
    pub permissions: Vec<String>,
    pub commands: Vec<String>,
}

/// A row of a package's key-value store (`nvf.store`), as the database keeps it: the value
/// as JSON, or none when deleted.
pub type StoreRow = (String, String, Option<String>);

/// The values a package's store holds, by key (JSON text).
pub type Store = BTreeMap<String, String>;
